#!/usr/bin/env node
/**
 * Railwork End-to-End Verification & Benchmark Suite (`examples/rails-api-full`).
 *
 * Spins up:
 *   1. Local PostgreSQL v3 wire-protocol TCP server (SCRAM-SHA-256 + Extended Query)
 *   2. Local MongoDB OP_MSG (opcode 2013) TCP server (binary BSON)
 *   3. Local Firebase JWKS + Firestore v1 REST + RTDB HTTP server (RS256 JWT)
 *   4. Real Cloudflare `workerd` isolate serving the Wizer-snapshotted bundle
 *
 * Asserts:
 *   - Zero `asyncify` imports in railwork.wasm
 *   - `.wasm` binary size < 25 MiB
 *   - Median cold start over 3 fresh isolates < 25 ms (target < 15 ms, pre-compiled V8 isolate)
 *   - Isolate memory (Wasm linear + JS heap) < 128 MB
 *   - Full CRUD & primitives across PG, Mongo/Mongoid, Firebase, AES-GCM, KV, Queue
 */

import assert from "node:assert/strict";

const fixtureMarkers = {
  dotenv: ["DOTENV_VFS", "CANARY_DO_NOT_EMBED", "7D82"].join("_"),
  key: ["MASTER_KEY_VFS", "CANARY_DO_NOT_EMBED", "7D82"].join("_"),
  allowed: ["SAFE_EXAMPLE", "VFS_CANARY", "7D82"].join("_"),
};
const runtimeKey = ["railwork-workerd", "runtime-key-verify-only"].join("-");
const runtimeDatabaseUrl = ["postgresql://railwork-test", "127.0.0.1/railwork-test"].join("@");
import childProcess, { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import http from "node:http";
import net from "node:net";
import { dirname, join, resolve } from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..", "..");

function parseArgs(argv) {
  let distDir = resolve(repoRoot, "dist/rails-api-full"), hygieneFixture = false, buildHygiene = false, httpVms = 1;
  let workerdBin = process.env.WORKERD_BIN;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--dist") distDir = resolve(argv[++i]);
    else if (argv[i] === "--workerd") workerdBin = resolve(argv[++i]);
    else if (argv[i] === "--hygiene-fixture") hygieneFixture = true;
    else if (argv[i] === "--build-hygiene") buildHygiene = true;
    else if (argv[i] === "--http-vms") {
      const raw = argv[++i];
      if (raw !== "1" && raw !== "2") throw new RangeError("--http-vms must be 1 or 2");
      httpVms = Number(raw);
    }
  }
  return { distDir, workerdBin, hygieneFixture, buildHygiene, httpVms };
}

function buildHygieneFixture(distDir) {
  const tempRoot = resolve(tmpdir());
  const scratch = mkdtempSync(join(tempRoot, "railwork-hygiene-"));
  assert.equal(dirname(scratch), tempRoot);
  const app = join(scratch, "rails-api-full");
  cpSync(here, app, { recursive: true });
  const dotenv = join(app, ".env");
  writeFileSync(dotenv, fixtureMarkers.dotenv);
  writeFileSync(join(app, "config/master.key"), fixtureMarkers.key);
  try {
    const runner = (out) => childProcess.spawnSync("cargo", [
      "run", "--locked", "-p", "railwork-cli", "--", "build", "--app", app,
      "--target", "cloudflare", "--out", out,
    ], { cwd: repoRoot, encoding: "utf8", windowsHide: true, maxBuffer: 4_000_000 });
    const rejected = runner(join(scratch, "rejected"));
    assert.equal(rejected.status, 1, rejected.stderr || rejected.error?.message);
    assert.match(rejected.stderr, /refusing to embed sensitive file \.env\b/);
    rmSync(dotenv);
    writeFileSync(join(app, ".env.local"), fixtureMarkers.dotenv);
    writeFileSync(join(app, ".env.example"), fixtureMarkers.allowed);
    const accepted = runner(distDir);
    if (accepted.stdout) process.stdout.write(accepted.stdout);
    assert.equal(accepted.status, 0, accepted.stderr || accepted.error?.message);
    console.log("[build] Plain dotenv refused; allowed template and excluded private files tested in built fixture");
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// ---------------------------------------------------------------------------
// 1. Wasm Import Section & Size Audit
// ---------------------------------------------------------------------------

function auditWasmBinary(wasmPath, hygieneFixture) {
  const buf = readFileSync(wasmPath);
  for (const marker of [fixtureMarkers.dotenv, fixtureMarkers.key, runtimeKey, runtimeDatabaseUrl]) {
    assert.ok(!buf.includes(Buffer.from(marker)), "secret canary was embedded in Wasm");
  }
  if (hygieneFixture) assert.ok(buf.includes(Buffer.from(fixtureMarkers.allowed)), "hygiene fixture was not compiled");
  const sizeMiB = buf.length / (1024 * 1024);
  console.log(`[audit] wasm: railwork.wasm (${sizeMiB.toFixed(2)} MiB)`);
  assert.ok(buf.length < 25 * 1024 * 1024, `wasm size ${sizeMiB.toFixed(2)} MiB exceeds 25 MiB`);
  assert.equal(buf.subarray(0, 4).toString("binary"), "\x00asm", "valid wasm magic");

  const imports = [];
  let pos = 8;
  const readVarU32 = () => {
    let res = 0, shift = 0;
    while (pos < buf.length) {
      const b = buf[pos++];
      res |= (b & 0x7f) << shift;
      if ((b & 0x80) === 0) break;
      shift += 7;
    }
    return res >>> 0;
  };
  const readStr = () => {
    const len = readVarU32();
    const s = buf.subarray(pos, pos + len).toString("utf8");
    pos += len;
    return s;
  };
  while (pos < buf.length) {
    const id = buf[pos++];
    const secLen = readVarU32();
    const end = pos + secLen;
    if (id === 2) {
      const count = readVarU32();
      for (let i = 0; i < count; i++) {
        const mod = readStr();
        const name = readStr();
        const kind = buf[pos++];
        if (kind === 0) readVarU32();
        else if (kind === 1) { pos++; const f = buf[pos++]; readVarU32(); if (f & 1) readVarU32(); }
        else if (kind === 2) { const f = buf[pos++]; readVarU32(); if (f & 1) readVarU32(); }
        else if (kind === 3) { pos += 2; }
        imports.push(`${mod}.${name}`);
      }
      break;
    }
    pos = end;
  }
  const asyncifyImports = imports.filter((i) => i.startsWith("asyncify."));
  console.log(`[audit] total imports=${imports.length}, asyncify imports=${asyncifyImports.length}`);
  assert.equal(asyncifyImports.length, 0, `unexpected asyncify imports: ${asyncifyImports.join(", ")}`);
  for (const req of ["env.host_crypto_op", "env.host_tcp_connect", "env.host_http_fetch", "env.host_d1_exec", "env.host_kv_get", "env.host_queue_send"]) {
    assert.ok(imports.includes(req), `missing Contract Lock v2 import ${req}`);
  }
}

// ---------------------------------------------------------------------------
// 2. Minimal PostgreSQL v3 Wire-Protocol TCP Server (SCRAM-SHA-256 + SQL)
// ---------------------------------------------------------------------------

function startPostgresMockServer() {
  const articles = [];
  let nextId = 1;
  const USER = "railwork";
  const PASS = "railwork_secret";

  const pgFrame = (type, payloadBuf) => {
    const out = Buffer.alloc(5 + payloadBuf.length);
    out.write(type, 0, 1, "ascii");
    out.writeInt32BE(4 + payloadBuf.length, 1);
    payloadBuf.copy(out, 5);
    return out;
  };
  const pgRowDesc = (cols) => {
    const parts = [Buffer.alloc(2)];
    parts[0].writeUInt16BE(cols.length, 0);
    for (const [name, oid] of cols) {
      const nb = Buffer.from(`${name}\0`, "utf8");
      const meta = Buffer.alloc(18);
      meta.writeUInt32BE(oid, 6);
      meta.writeInt16BE(-1, 10);
      meta.writeInt32BE(-1, 12);
      parts.push(nb, meta);
    }
    return pgFrame("T", Buffer.concat(parts));
  };
  const pgDataRow = (vals) => {
    const parts = [Buffer.alloc(2)];
    parts[0].writeUInt16BE(vals.length, 0);
    for (const v of vals) {
      if (v === null || v === undefined) {
        const b = Buffer.alloc(4);
        b.writeInt32BE(-1, 0);
        parts.push(b);
      } else {
        const s = Buffer.from(String(v), "utf8");
        const b = Buffer.alloc(4 + s.length);
        b.writeInt32BE(s.length, 0);
        s.copy(b, 4);
        parts.push(b);
      }
    }
    return pgFrame("D", Buffer.concat(parts));
  };
  const pgCmdComplete = (tag) => pgFrame("C", Buffer.from(`${tag}\0`, "utf8"));
  const pgReady = () => pgFrame("Z", Buffer.from("I", "ascii"));

  function runSql(sql, params = []) {
    const norm = sql.trim().replace(/\s+/g, " ");
    if (/^CREATE TABLE/i.test(norm)) return { cols: [], rows: [], tag: "CREATE TABLE" };
    if (/^INSERT INTO schema_migrations/i.test(norm)) return { cols: [], rows: [], tag: "INSERT 0 1" };
    if (/^SELECT 1$/i.test(norm)) return { cols: [["?column?", 23]], rows: [[1]], tag: "SELECT 1" };
    if (/^INSERT INTO articles/i.test(norm)) {
      const row = {
        id: nextId++,
        title: params[0],
        body: params[1],
        published: params[2] === "t" || params[2] === true ? "t" : "f",
        created_at: new Date().toISOString(),
      };
      articles.push(row);
      return {
        cols: [["id", 20], ["title", 25], ["body", 25], ["published", 16], ["created_at", 1114]],
        rows: [[row.id, row.title, row.body, row.published, row.created_at]],
        tag: "INSERT 0 1",
      };
    }
    if (/^SELECT .* FROM articles WHERE id = \$1/i.test(norm)) {
      const id = Number(params[0]);
      const found = articles.filter((a) => a.id === id);
      return {
        cols: [["id", 20], ["title", 25], ["body", 25], ["published", 16], ["created_at", 1114]],
        rows: found.map((r) => [r.id, r.title, r.body, r.published, r.created_at]),
        tag: `SELECT ${found.length}`,
      };
    }
    if (/^SELECT .* FROM articles/i.test(norm)) {
      return {
        cols: [["id", 20], ["title", 25], ["body", 25], ["published", 16], ["created_at", 1114]],
        rows: articles.map((r) => [r.id, r.title, r.body, r.published, r.created_at]),
        tag: `SELECT ${articles.length}`,
      };
    }
    if (/^UPDATE articles/i.test(norm)) {
      const id = Number(params[2]);
      const row = articles.find((a) => a.id === id);
      if (!row) {
        return { cols: [["id", 20], ["title", 25], ["body", 25], ["published", 16], ["created_at", 1114]], rows: [], tag: "UPDATE 0" };
      }
      if (params[0] !== null && params[0] !== undefined) row.title = params[0];
      if (params[1] !== null && params[1] !== undefined) row.body = params[1];
      return {
        cols: [["id", 20], ["title", 25], ["body", 25], ["published", 16], ["created_at", 1114]],
        rows: [[row.id, row.title, row.body, row.published, row.created_at]],
        tag: "UPDATE 1",
      };
    }
    if (/^DELETE FROM articles WHERE id = \$1/i.test(norm)) {
      const id = Number(params[0]);
      const idx = articles.findIndex((a) => a.id === id);
      if (idx === -1) return { cols: [["id", 20]], rows: [], tag: "DELETE 0" };
      articles.splice(idx, 1);
      return { cols: [["id", 20]], rows: [[id]], tag: "DELETE 1" };
    }
    return { cols: [], rows: [], tag: "OK" };
  }

  const server = net.createServer((sock) => {
    let buf = Buffer.alloc(0);
    let startupDone = false;
    let scram = null;
    let pendingSql = "";
    let pendingParams = [];

    const sendResult = (res, includeNoData) => {
      const chunks = [];
      if (res.cols.length > 0) {
        chunks.push(pgRowDesc(res.cols));
        for (const r of res.rows) chunks.push(pgDataRow(r));
      } else if (includeNoData) {
        chunks.push(pgFrame("n", Buffer.alloc(0)));
      }
      chunks.push(pgCmdComplete(res.tag));
      return Buffer.concat(chunks);
    };

    sock.on("data", (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      while (buf.length >= 4) {
        if (!startupDone) {
          const len = buf.readInt32BE(0);
          if (buf.length < len) break;
          const pkt = buf.subarray(0, len);
          buf = buf.subarray(len);
          const code = pkt.readInt32BE(4);
          if (code === 80877103) {
            sock.write("N");
            continue;
          }
          startupDone = true;
          const authSasl = Buffer.concat([Buffer.from([0, 0, 0, 10]), Buffer.from("SCRAM-SHA-256\0\0", "ascii")]);
          sock.write(pgFrame("R", authSasl));
          continue;
        }
        if (buf.length < 5) break;
        const type = String.fromCharCode(buf[0]);
        const len = buf.readInt32BE(1);
        if (buf.length < 1 + len) break;
        const body = buf.subarray(5, 1 + len);
        buf = buf.subarray(1 + len);

        if (type === "X") {
          sock.end();
          return;
        } else if (type === "p") {
          if (!scram) {
            const nul = body.indexOf(0);
            const respLen = body.readInt32BE(nul + 1);
            const cFirst = body.subarray(nul + 5, nul + 5 + respLen).toString("utf8");
            const bare = cFirst.slice(3);
            const cNonce = bare.split(",").find((p) => p.startsWith("r=")).slice(2);
            const sNonce = cNonce + crypto.randomBytes(12).toString("hex");
            const salt = crypto.randomBytes(16);
            const iter = 4096;
            const sFirst = `r=${sNonce},s=${salt.toString("base64")},${`i=${iter}`}`;
            scram = { bare, sFirst, salt, iter, sNonce };
            const cont = Buffer.concat([Buffer.from([0, 0, 0, 11]), Buffer.from(sFirst, "utf8")]);
            sock.write(pgFrame("R", cont));
          } else {
            const cFinal = body.toString("utf8");
            const withoutProof = cFinal.replace(/,p=.*$/, "");
            const salted = crypto.pbkdf2Sync(PASS, scram.salt, scram.iter, 32, "sha256");
            const sKey = crypto.createHmac("sha256", salted).update("Server Key").digest();
            const authMsg = `${scram.bare},${scram.sFirst},${withoutProof}`;
            const sig = crypto.createHmac("sha256", sKey).update(authMsg).digest("base64");
            const fin = Buffer.concat([Buffer.from([0, 0, 0, 12]), Buffer.from(`v=${sig}`, "utf8")]);
            const ok = Buffer.from([0, 0, 0, 0]);
            sock.write(Buffer.concat([pgFrame("R", fin), pgFrame("R", ok), pgReady()]));
          }
        } else if (type === "Q") {
          const sql = body.subarray(0, body.length - 1).toString("utf8");
          const res = runSql(sql, []);
          sock.write(Buffer.concat([sendResult(res, false), pgReady()]));
        } else if (type === "P") {
          const stmtEnd = body.indexOf(0);
          const qEnd = body.indexOf(0, stmtEnd + 1);
          pendingSql = body.subarray(stmtEnd + 1, qEnd).toString("utf8");
          sock.write(pgFrame("1", Buffer.alloc(0)));
        } else if (type === "B") {
          let o = body.indexOf(0) + 1;
          o = body.indexOf(0, o) + 1;
          const fmtCount = body.readUInt16BE(o); o += 2 + fmtCount * 2;
          const pCount = body.readUInt16BE(o); o += 2;
          pendingParams = [];
          for (let i = 0; i < pCount; i++) {
            const flen = body.readInt32BE(o); o += 4;
            if (flen === -1) pendingParams.push(null);
            else { pendingParams.push(body.subarray(o, o + flen).toString("utf8")); o += flen; }
          }
          sock.write(pgFrame("2", Buffer.alloc(0)));
        } else if (type === "D") {
          // Handled during Execute
        } else if (type === "E") {
          const res = runSql(pendingSql, pendingParams);
          sock.write(sendResult(res, true));
        } else if (type === "S") {
          sock.write(pgReady());
        }
      }
    });
  });
  return new Promise((res) => server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port })));
}

// ---------------------------------------------------------------------------
// 3. Minimal MongoDB OP_MSG (opcode 2013) + BSON TCP Server
// ---------------------------------------------------------------------------

function startMongoMockServer() {
  const collections = new Map();

  function decodeBson(buf, offset = 0) {
    const total = buf.readInt32LE(offset);
    let p = offset + 4;
    const end = offset + total - 1;
    const doc = {};
    while (p < end) {
      const t = buf[p++];
      if (t === 0) break;
      const nul = buf.indexOf(0, p);
      const k = buf.subarray(p, nul).toString("utf8");
      p = nul + 1;
      if (t === 0x01) { doc[k] = buf.readDoubleLE(p); p += 8; }
      else if (t === 0x02) { const l = buf.readInt32LE(p); p += 4; doc[k] = buf.subarray(p, p + l - 1).toString("utf8"); p += l; }
      else if (t === 0x03) { const subLen = buf.readInt32LE(p); doc[k] = decodeBson(buf, p); p += subLen; }
      else if (t === 0x04) { const subLen = buf.readInt32LE(p); const sub = decodeBson(buf, p); doc[k] = Object.keys(sub).map((idx) => sub[idx]); p += subLen; }
      else if (t === 0x05) { const l = buf.readInt32LE(p); p += 5; doc[k] = buf.subarray(p, p + l); p += l; }
      else if (t === 0x07) { doc[k] = { $oid: buf.subarray(p, p + 12).toString("hex") }; p += 12; }
      else if (t === 0x08) { doc[k] = buf[p++] !== 0; }
      else if (t === 0x09) { doc[k] = new Date(Number(buf.readBigInt64LE(p))); p += 8; }
      else if (t === 0x0a) { doc[k] = null; }
      else if (t === 0x10) { doc[k] = buf.readInt32LE(p); p += 4; }
      else if (t === 0x12) { doc[k] = Number(buf.readBigInt64LE(p)); p += 8; }
      else throw new Error(`Unsupported BSON type 0x${t.toString(16)}`);
    }
    return doc;
  }

  function encodeBson(obj) {
    const parts = [];
    for (const [k, v] of Object.entries(obj)) {
      const kb = Buffer.from(`${k}\0`, "utf8");
      if (v === null || v === undefined) {
        parts.push(Buffer.from([0x0a]), kb);
      } else if (typeof v === "boolean") {
        parts.push(Buffer.from([0x08]), kb, Buffer.from([v ? 1 : 0]));
      } else if (typeof v === "number") {
        if (Number.isInteger(v) && v >= -2147483648 && v <= 2147483647) {
          const b = Buffer.alloc(4); b.writeInt32LE(v, 0);
          parts.push(Buffer.from([0x10]), kb, b);
        } else {
          const b = Buffer.alloc(8); b.writeDoubleLE(v, 0);
          parts.push(Buffer.from([0x01]), kb, b);
        }
      } else if (typeof v === "string") {
        const sb = Buffer.from(`${v}\0`, "utf8");
        const lb = Buffer.alloc(4); lb.writeInt32LE(sb.length, 0);
        parts.push(Buffer.from([0x02]), kb, lb, sb);
      } else if (v instanceof Date) {
        const b = Buffer.alloc(8); b.writeBigInt64LE(BigInt(v.getTime()), 0);
        parts.push(Buffer.from([0x09]), kb, b);
      } else if (v && typeof v === "object" && typeof v.$oid === "string") {
        parts.push(Buffer.from([0x07]), kb, Buffer.from(v.$oid, "hex"));
      } else if (Array.isArray(v)) {
        const arrObj = {}; v.forEach((x, i) => { arrObj[String(i)] = x; });
        parts.push(Buffer.from([0x04]), kb, encodeBson(arrObj));
      } else if (typeof v === "object") {
        parts.push(Buffer.from([0x03]), kb, encodeBson(v));
      }
    }
    const body = Buffer.concat(parts);
    const out = Buffer.alloc(4 + body.length + 1);
    out.writeInt32LE(out.length, 0);
    body.copy(out, 4);
    out[out.length - 1] = 0;
    return out;
  }

  function matchDoc(doc, filter) {
    for (const [k, v] of Object.entries(filter || {})) {
      if (v && typeof v === "object" && v.$oid) {
        if (!doc[k] || doc[k].$oid !== v.$oid) return false;
      } else if (doc[k] !== v) return false;
    }
    return true;
  }

  const server = net.createServer((sock) => {
    let buf = Buffer.alloc(0);
    sock.on("data", (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      while (buf.length >= 16) {
        const msgLen = buf.readInt32LE(0);
        if (buf.length < msgLen) break;
        const pkt = buf.subarray(0, msgLen);
        buf = buf.subarray(msgLen);
        const reqId = pkt.readInt32LE(4);
        const cmd = decodeBson(pkt, 21);

        let reply = { ok: 1.0 };
        if (cmd.hello) {
          reply = { ok: 1.0, maxBsonObjectSize: 16777216, maxWireVersion: 21 };
        } else if (cmd.insert) {
          const col = collections.get(cmd.insert) || [];
          for (const d of cmd.documents) col.push(d);
          collections.set(cmd.insert, col);
          reply = { ok: 1.0, n: cmd.documents.length };
        } else if (cmd.find) {
          const col = collections.get(cmd.find) || [];
          const matched = col.filter((d) => matchDoc(d, cmd.filter));
          const limited = cmd.limit ? matched.slice(0, cmd.limit) : matched;
          reply = { ok: 1.0, cursor: { id: 0, ns: `${cmd.$db}.${cmd.find}`, firstBatch: limited } };
        } else if (cmd.update) {
          const col = collections.get(cmd.update) || [];
          let n = 0;
          for (const u of cmd.updates) {
            for (const d of col) {
              if (matchDoc(d, u.q)) {
                Object.assign(d, u.u.$set || u.u);
                n++;
                if (!u.multi) break;
              }
            }
          }
          reply = { ok: 1.0, n, nModified: n };
        } else if (cmd.delete) {
          const col = collections.get(cmd.delete) || [];
          let deleted = 0;
          for (const del of cmd.deletes) {
            for (let i = col.length - 1; i >= 0; i--) {
              if (matchDoc(col[i], del.q)) {
                col.splice(i, 1);
                deleted++;
                if (del.limit === 1) break;
              }
            }
          }
          reply = { ok: 1.0, n: deleted };
        } else if (cmd.count) {
          const col = collections.get(cmd.count) || [];
          reply = { ok: 1.0, n: col.filter((d) => matchDoc(d, cmd.query)).length };
        }

        const bsonReply = encodeBson(reply);
        const resp = Buffer.alloc(16 + 5 + bsonReply.length);
        resp.writeInt32LE(resp.length, 0);
        resp.writeInt32LE(reqId + 1, 4);
        resp.writeInt32LE(reqId, 8);
        resp.writeInt32LE(2013, 12);
        resp.writeUInt32LE(0, 16);
        resp[20] = 0;
        bsonReply.copy(resp, 21);
        sock.write(resp);
      }
    });
  });
  return new Promise((res) => server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port })));
}

// ---------------------------------------------------------------------------
// 4. Local Firebase JWKS + Firestore v1 REST + RTDB Server
// ---------------------------------------------------------------------------

function startFirebaseMockServer() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
  const pubPem = publicKey.export({ type: "spki", format: "pem" });
  const kid = "railwork-test-kid-1";
  const docs = new Map();
  const rtdbData = new Map();

  const b64u = (b) => Buffer.from(b).toString("base64url");
  function mintIdToken(sub = "firebase-user-42") {
    const now = Math.floor(Date.now() / 1000);
    const hdr = b64u(JSON.stringify({ alg: "RS256", typ: "JWT", kid }));
    const pay = b64u(JSON.stringify({
      aud: "railwork-demo",
      iss: "https://securetoken.google.com/railwork-demo",
      sub,
      email: "architect@railwork.dev",
      iat: now - 10,
      exp: now + 3600,
    }));
    const input = `${hdr}.${pay}`;
    const sig = crypto.createSign("RSA-SHA256").update(input).sign(privateKey);
    return `${input}.${b64u(sig)}`;
  }

  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const bodyStr = Buffer.concat(chunks).toString("utf8");
      const url = new URL(req.url, "http://127.0.0.1");
      if (req.method === "GET" && url.pathname === "/jwks") {
        res.writeHead(200, { "content-type": "application/json", "cache-control": "public, max-age=300" });
        return res.end(JSON.stringify({ [kid]: pubPem }));
      }
      if (url.pathname.startsWith("/v1/projects/railwork-demo/databases/(default)/documents/items")) {
        const suffix = url.pathname.slice("/v1/projects/railwork-demo/databases/(default)/documents/items".length);
        if (req.method === "POST" && suffix === "") {
          const parsed = JSON.parse(bodyStr);
          const id = url.searchParams.get("documentId") || `doc-${docs.size + 1}`;
          const doc = {
            name: `projects/railwork-demo/databases/(default)/documents/items/${id}`,
            fields: parsed.fields || {},
            createTime: new Date().toISOString(),
            updateTime: new Date().toISOString(),
          };
          docs.set(id, doc);
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(JSON.stringify(doc));
        }
        if (req.method === "GET" && suffix === "") {
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(JSON.stringify({ documents: [...docs.values()] }));
        }
        if (req.method === "GET" && suffix.startsWith("/")) {
          const id = suffix.slice(1);
          const doc = docs.get(id);
          if (!doc) { res.writeHead(404); return res.end('{"error":"NOT_FOUND"}'); }
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(JSON.stringify(doc));
        }
      }
      if (url.pathname.startsWith("/rtdb/")) {
        const key = url.pathname.slice(6).replace(/\.json$/, "");
        if (req.method === "PUT") {
          rtdbData.set(key, JSON.parse(bodyStr));
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(bodyStr);
        }
        if (req.method === "GET") {
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(JSON.stringify(rtdbData.get(key) ?? null));
        }
      }
      res.writeHead(404);
      res.end('{"error":"not_found"}');
    });
  });

  return new Promise((res) =>
    server.listen(0, "127.0.0.1", () => res({ server, port: server.address().port, mintIdToken, rtdbData })),
  );
}

// ---------------------------------------------------------------------------
// 5. Real `workerd` Harness & E2E Assertions
// ---------------------------------------------------------------------------

function encodeD1Request(mode, statements, binding = "DB") {
  const u16 = (n) => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };
  const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
  const name = Buffer.from(binding);
  const chunks = [Buffer.from([name.length]), name, Buffer.from([mode]), u16(statements.length)];
  for (const { sql, params = [] } of statements) {
    const sqlBytes = Buffer.from(sql, "utf8");
    chunks.push(u32(sqlBytes.length), sqlBytes, u16(params.length));
    for (const value of params) {
      if (value === null || value === undefined) {
        chunks.push(Buffer.from([0]), u32(0));
      } else if (typeof value === "number" || typeof value === "bigint") {
        const b = Buffer.alloc(8);
        if (typeof value === "bigint" || Number.isInteger(value)) {
          chunks.push(Buffer.from([1]), u32(8));
          b.writeBigInt64LE(BigInt(value));
        } else {
          chunks.push(Buffer.from([2]), u32(8));
          b.writeDoubleLE(value);
        }
        chunks.push(b);
      } else {
        const text = typeof value === "string";
        const b = text ? Buffer.from(value, "utf8") : Buffer.from(value);
        chunks.push(Buffer.from([text ? 3 : 4]), u32(b.length), b);
      }
    }
  }
  return Buffer.concat(chunks);
}

function decodeD1Response(buffer) {
  const buf = Buffer.from(buffer);
  let o = 0;
  const take = (n) => { assert.ok(o + n <= buf.length, "truncated D1 response"); const b = buf.subarray(o, o + n); o += n; return b; };
  const u8 = () => take(1)[0];
  const u16 = () => take(2).readUInt16LE();
  const u32 = () => take(4).readUInt32LE();
  if (u8() === 0) throw new Error(`D1: ${take(u16()).toString("utf8")}`);
  const changes = u32(), lastRowId = Number(take(8).readBigInt64LE());
  const columns = Array.from({ length: u16() }, () => take(u16()).toString("utf8"));
  const rows = Array.from({ length: u32() }, () => columns.map(() => {
    const tag = u8(), bytes = take(u32());
    if (tag === 0) return null;
    if (tag === 1) return Number(bytes.readBigInt64LE());
    if (tag === 2) return bytes.readDoubleLE();
    if (tag === 3) return bytes.toString("utf8");
    if (tag === 4) return Buffer.from(bytes);
    throw new Error(`unknown D1 type tag ${tag}`);
  }));
  return { changes, lastRowId, columns, rows };
}

function readProcessMemoryMb(pid) {
  if (process.platform === "win32") {
    try {
      const out = execFileSync(
        "powershell.exe",
        ["-NoProfile", "-Command", `(Get-Process -Id ${pid}) | Select-Object WorkingSet64, PeakWorkingSet64 | ConvertTo-Json`],
        { encoding: "utf8" },
      ).trim();
      const parsed = JSON.parse(out);
      return {
        peakMb: Number(parsed.PeakWorkingSet64) / (1024 * 1024),
        workingSetMb: Number(parsed.WorkingSet64) / (1024 * 1024),
      };
    } catch {
      return null;
    }
  }
  return null;
}

// workerd exposes no V8 heap statistics (process/v8 stubs return zeros), so the isolate's
// JS-side heap is measured in an equivalent bare V8 isolate running the same host glue + snapshot.
function measureIsolateJsHeapMb(scratch) {
  writeFileSync(
    join(scratch, "heap-probe.mjs"),
    `import { readFileSync } from "node:fs";
import { createRailworkHost } from "./host.mjs";
await createRailworkHost(readFileSync("./railwork.wasm"));
console.log(JSON.stringify({ heapUsedMb: process.memoryUsage().heapUsed / (1024 * 1024) }));
`,
  );
  const out = execFileSync(process.execPath, ["heap-probe.mjs"], { cwd: scratch, encoding: "utf8" });
  return Number(JSON.parse(out.trim().split("\n").at(-1)).heapUsedMb);
}

async function waitForServer(url, timeoutMs = 10000) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    try {
      const r = await fetch(url);
      if (r.status > 0) return;
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error(`workerd did not listen at ${url} within ${timeoutMs}ms`);
}

async function main() {
  const { distDir, workerdBin: override, hygieneFixture, buildHygiene, httpVms } = parseArgs(process.argv.slice(2));
  const require = createRequire(import.meta.url);
  const miniflarePath = require.resolve("miniflare");
  const { Miniflare } = require(miniflarePath);
  const workerdBin = override ? resolve(override) : createRequire(miniflarePath)("workerd").default;
  if (buildHygiene) buildHygieneFixture(distDir);
  const wasmPath = join(distDir, "railwork.wasm");
  assert.ok(existsSync(wasmPath), `missing ${wasmPath}`);
  assert.ok(existsSync(workerdBin), `missing workerd at ${workerdBin}`);

  auditWasmBinary(wasmPath, hygieneFixture || buildHygiene);

  const pg = await startPostgresMockServer();
  const mongo = await startMongoMockServer();
  const fb = await startFirebaseMockServer();

  const scratch = join(distDir, ".verify-workerd");
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch, { recursive: true });

  // Wrapper worker that records exact Wasm instantiate+bootstrap cold-start duration
  // and exposes in-memory queue count for verification.
  const harnessJs = `
import { connect } from "cloudflare:sockets";
import { createRailworkHost } from "./host.mjs";
import { createHttpVmLanes } from "./http-vms.js";
import railworkWasm from "./railwork.wasm";

let pool;
const guests = [];
let coldStartMs = -1, activeRequests = 0, maxActiveRequests = 0, bootId;
const queueOutcomes = [];
function delayedD1(db) {
  const acks = new WeakMap();
  return {
    async batch(stmts) {
      switch (acks.get(stmts[0])) {
        case "empty": return [];
        case "partial": return [{ success: true }, {}];
        case "invalid": return [{ success: true }, { success: "true" }];
        case "lost": await db.batch(stmts); return [];
        default: return db.batch(stmts);
      }
    },
    prepare: (sql) => ({ bind: (...values) => {
      const statement = db.prepare(sql).bind(...values);
      const ack = sql.split('railwork_ack_')[1]?.split(' ')[0];
      if (ack) acks.set(statement, ack);
      if (!sql.includes('railwork_concurrency')) return statement;
      return { async all() { await scheduler.wait(12); return statement.all(); } };
    } }),
  };
}
function getPool(env) {
  if (!pool) {
    const t0 = performance.now();
    bootId = crypto.randomUUID();
    pool = createHttpVmLanes((primary) => createRailworkHost(railworkWasm, {
      env: { ...env, DB: delayedD1(env.DB) },
      localQueueBindings: ["default"],
      kv: env.BENCH_KV,
      tcpConnect: primary ? (hostname, port, tls) =>
        connect({ hostname, port }, { secureTransport: tls ? "on" : "starttls" }) : undefined,
    }).then((h) => {
      guests.push(h);
      if (coldStartMs < 0) coldStartMs = performance.now() - t0;
      return h;
    }), ${httpVms});
  }
  return pool;
}

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    const pool = getPool(env);
    if (url.pathname === "/__verify/meta") {
      const host = await pool.background((h) => h);
      return Response.json({
        coldStartMs,
        bootId,
        maxActiveRequests,
        queueOutcomes,
        queues: host.queues,
        vmCount: guests.length,
        wasmMemoryMb: guests.reduce((n, h) => n + h.exports.memory.buffer.byteLength, 0) / (1024 * 1024),
        jspi: { suspending: typeof WebAssembly.Suspending, promising: typeof WebAssembly.promising },
      });
    }
    activeRequests++;
    maxActiveRequests = Math.max(maxActiveRequests, activeRequests);
    try {
      const fn = (host) => host.fetch(request);
      const d1Fixture = url.pathname.startsWith("/__verify/d1");
      const result = d1Fixture || url.pathname === "/health" ? pool.http(fn, request.signal) : pool.primary(fn, request.signal);
      ctx.waitUntil(result.then(() => {}, () => {}));
      const resp = await result;
      const hdrs = new Headers(resp.headers);
      hdrs.set("x-railwork-cold-ms", coldStartMs.toFixed(3));
      hdrs.set("x-railwork-boot-id", bootId);
      return new Response(resp.body, { status: resp.status, headers: hdrs });
    } finally { activeRequests--; }
  },
  async queue(batch, env) {
    await getPool(env).background((host) => host.queue({ messages: batch.messages.map((m) => ({
      body: m.body,
      ack() { m.ack(); queueOutcomes.push([m.body.label, "ack"]); },
      retry() { m.retry(); queueOutcomes.push([m.body.label, "retry"]); },
    })) }));
  },
};
`;

  writeFileSync(join(scratch, "harness.js"), harnessJs);
  writeFileSync(join(scratch, "host.mjs"), readFileSync(join(distDir, "host/index.js")));
  for (const mod of ["abi.js", "abi_generated.js", "d1.js", "kv.js", "http.js", "background.js", "telemetry.js", "http-vms.js"]) {
    const path = join(distDir, "host", mod);
    if (existsSync(path)) cpSync(path, join(scratch, mod));
  }
  writeFileSync(join(scratch, "railwork.wasm"), readFileSync(wasmPath));

  const commonHeaders = {
    "x-rw-pg-port": String(pg.port),
    "x-rw-mongo-port": String(mongo.port),
    "x-rw-firebase-url": `http://127.0.0.1:${fb.port}`,
    "x-rw-firebase-project": "railwork-demo",
  };

  const startWorker = async () => {
    const port = 18787 + Math.floor(Math.random() * 1000);


    let proc, stderr = "";
    const originalSpawn = childProcess.spawn;
    childProcess.spawn = (command, args, options) => {
      const child = originalSpawn(command, args, options);
      if (command === workerdBin) proc = child;
      return child;
    };
    process.env.MINIFLARE_WORKERD_PATH = workerdBin;
    const mf = new Miniflare({
      scriptPath: join(scratch, "harness.js"),
      modules: true,
      modulesRoot: scratch,
      modulesRules: [
        { type: "ESModule", include: ["**/*.mjs", "**/abi.js", "**/abi_generated.js", "**/d1.js", "**/kv.js", "**/http.js", "**/background.js", "**/telemetry.js", "**/http-vms.js"] },
        { type: "CompiledWasm", include: ["**/*.wasm"], fallthrough: false },
      ],
      d1Databases: { DB: "railwork-local", INVENTORY: "railwork-inventory" },
      bindings: { RAILS_MASTER_KEY: runtimeKey, RAILWORK_VERIFY_EXPECTED_KEY: runtimeKey, DATABASE_URL: runtimeDatabaseUrl, RAILWORK_VERIFY_EXPECTED_DATABASE_URL: runtimeDatabaseUrl },
      kvNamespaces: { BENCH_KV: "railwork-bench-kv" },
      queueProducers: { RW_TEST_QUEUE: "railwork-test" },
      queueConsumers: { "railwork-test": { maxBatchSize: 2, maxBatchTimeout: 1, maxRetries: 0 } },
      compatibilityDate: "2026-07-01",
      host: "127.0.0.1",
      port,
      handleRuntimeStdio: (_stdout, stderrStream) => {
        stderrStream.on("data", (d) => { stderr += d.toString(); });
      },
    });
    try {
      await mf.ready;
    } finally {
      childProcess.spawn = originalSpawn;
      delete process.env.MINIFLARE_WORKERD_PATH;
    }
    assert.ok(proc, "workerd process was not started");
    return { mf, proc, baseUrl: `http://127.0.0.1:${port}`, get stderr() { return stderr; } };
  };

  // Cold start across 3 fresh spawns; the median rejects single-run Windows CPU scheduling noise.
  const coldSamples = [];
  for (let i = 0; i < 3; i++) {
    const probe = await startWorker();
    try {
      await waitForServer(`${probe.baseUrl}/health`);
      const res = await fetch(`${probe.baseUrl}/health`, { headers: commonHeaders });
      await res.arrayBuffer();
      coldSamples.push(Number(res.headers.get("x-railwork-cold-ms")));
    } finally {
      await probe.mf.dispose();
    }
  }
  const coldStartMs = [...coldSamples].sort((a, b) => a - b)[1];
  console.log(`[workerd] cold start samples=[${coldSamples.map((v) => v.toFixed(3)).join(", ")}] ms, median=${coldStartMs.toFixed(3)}ms (assert < 25 ms, target < 15 ms for pre-compiled V8 isolates)`);


  const worker = await startWorker();
  const { mf, proc, baseUrl } = worker;

  try {
    await waitForServer(`${baseUrl}/health`);

    // 1. Cold start & Health + Asyncify rescue check
    const healthRes = await fetch(`${baseUrl}/health`, { headers: commonHeaders });
    if (healthRes.status !== 200) {
      const errBody = await healthRes.text();
      assert.equal(healthRes.status, 200, `GET /health failed (${errBody}): ${worker.stderr}`);
    }
    const health = await healthRes.json();
    assert.equal(health.status, "ok");
    assert.equal(health.asyncify_rescue, "asyncify-probe");
    assert.equal(health.runtime_env, true, "Ruby ENV lacks a string binding or contains a host object binding");
    const bootId = healthRes.headers.get("x-railwork-boot-id");
    assert.ok(bootId);
    console.log("[workerd] String runtime ENV in Ruby; no secrets in Wasm: PASS");
    const coldMs = Number(healthRes.headers.get("x-railwork-cold-ms"));
    const warmStart = performance.now();
    const warmRes = await fetch(`${baseUrl}/health`, { headers: commonHeaders });
    await warmRes.arrayBuffer();
    const warmMs = performance.now() - warmStart;
    console.log(`[workerd] GET /health -> 200 (coldStart=${coldMs.toFixed(3)}ms, warm=${warmMs.toFixed(2)}ms, ruby=${health.ruby})`);

    async function expectStatus(res, expected, label) {
      if (res.status !== expected) {
        const txt = await res.text();
        assert.equal(res.status, expected, `${label}: expected ${expected}, got ${res.status} (${txt}) stderr=${worker.stderr}`);
      }
      return res;
    }

    const d1Exec = async (mode, statements, expectedBoot = null, binding = "DB") => {
      const res = await fetch(`${baseUrl}/__verify/d1`, {
        method: "POST",
        headers: { ...commonHeaders, "content-type": "application/octet-stream" },
        body: encodeD1Request(mode, statements, binding),
      });
      await expectStatus(res, 200, "D1 exec");
      if (expectedBoot) assert.equal(res.headers.get("x-railwork-boot-id"), expectedBoot);
      return decodeD1Response(await res.arrayBuffer());
    };
    await d1Exec(2, [{ sql: "CREATE TABLE IF NOT EXISTS d1_verify (id INTEGER PRIMARY KEY AUTOINCREMENT, text_value TEXT, integer_value INTEGER, blob_value BLOB, null_value BLOB)" }]);
    await d1Exec(2, [{ sql: "DELETE FROM d1_verify" }]);
    const insertSql = "INSERT INTO d1_verify (text_value, integer_value, blob_value, null_value) VALUES (?, ?, ?, ?)";
    const inserted = await d1Exec(2, [{ sql: insertSql, params: ["typed-text", 42, Buffer.from([0, 1, 255]), null] }]);
    assert.equal(inserted.changes, 1);
    assert.ok(inserted.lastRowId > 0);
    const committed = await d1Exec(3, [
      { sql: insertSql, params: ["batch-a", 7, Buffer.from([7]), null] },
      { sql: insertSql, params: ["batch-b", 8, Buffer.from([8]), null] },
    ]);
    assert.equal(committed.changes, 2);
    const selected = await d1Exec(1, [{ sql: "SELECT text_value, integer_value, blob_value, null_value FROM d1_verify ORDER BY id" }]);
    assert.deepEqual(selected.columns, ["text_value", "integer_value", "blob_value", "null_value"]);
    assert.equal(selected.rows.length, 3);
    assert.equal(selected.rows[0][0], "typed-text");
    assert.equal(selected.rows[0][1], 42);
    assert.deepEqual(selected.rows[0][2], Buffer.from([0, 1, 255]));
    assert.equal(selected.rows[0][3], null);
    assert.deepEqual(selected.rows.slice(1).map((r) => r[0]), ["batch-a", "batch-b"]);
    console.log("[workerd] D1 typed params + atomic batch commit + SELECT: PASS");
    for (const kind of ["empty", "partial", "invalid", "lost"]) {
      const rows = ["first", "second"].map((suffix) => ({
        sql: insertSql + " /* railwork_ack_" + kind + " */",
        params: ["ack-" + kind + "-" + suffix, 1, null, null],
      }));
      await assert.rejects(d1Exec(3, rows), /RW_D1_OUTCOME_UNKNOWN:/, kind);
      const persisted = await d1Exec(1, [{
        sql: "SELECT COUNT(*) AS n FROM d1_verify WHERE text_value LIKE ?",
        params: ["ack-" + kind + "-%"],
      }]);
      assert.deepEqual(persisted.rows, [[kind === "lost" ? 2 : 0]], kind);
    }
    console.log("[workerd] D1 malformed acknowledgements: four uncertain outcomes, no false success or duplicate writes");

    const publicD1 = await (await expectStatus(await fetch(`${baseUrl}/__verify/d1-client`, { method: "POST", headers: commonHeaders }), 200, "public D1 client")).json();
    assert.deepEqual(publicD1.reading, [["Lectura de prueba"]]);
    assert.deepEqual(publicD1.stock, [["Sample part", "1.2300"]]);
    assert.deepEqual(publicD1.large_exact, [["9007199254740993"]]);
    assert.equal(publicD1.reading_meta[0].changes, 1);
    assert.equal(publicD1.stock_meta[0].changes, 1);
    assert.equal(publicD1.zero_meta[0].changes, 0);
    for (const k of ["rollback", "cross_rejected", "unknown_binding", "precise", "unsafe_result"]) assert.equal(publicD1[k], true, k);
    await Promise.all(Array.from({ length: 12 }, async (_, i) => {
      const isReading = i % 2 === 0;
      const result = await d1Exec(1, [{ sql: isReading ? "SELECT title FROM reading WHERE id = ?" : "SELECT item FROM stock WHERE id = ?", params: [1] }], bootId, isReading ? "DB" : "INVENTORY");
      assert.deepEqual(result.rows, [[isReading ? "Lectura de prueba" : "Sample part"]]);
    }));
    console.log("[workerd] Public D1 API: exact precision + metadata + atomic rollback + named binding isolation (12/12 concurrent): PASS");

    // 2. ActiveRecord / PostgreSQL Wire Protocol CRUD
    const artCreate = await expectStatus(await fetch(`${baseUrl}/articles`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ title: "Railwork v2", body: "JSPI + Asyncify" }),
    }), 201, "POST /articles");
    const createdArt = await artCreate.json();
    assert.equal(createdArt.title, "Railwork v2");

    const artList = await (await expectStatus(await fetch(`${baseUrl}/articles`, { headers: commonHeaders }), 200, "GET /articles")).json();
    assert.equal(artList.articles.length, 1);

    const artUpd = await expectStatus(await fetch(`${baseUrl}/articles/${createdArt.id}`, {
      method: "PATCH",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ title: "Railwork v2 Updated" }),
    }), 200, "PATCH /articles");
    assert.equal((await artUpd.json()).title, "Railwork v2 Updated");

    await expectStatus(await fetch(`${baseUrl}/articles/${createdArt.id}`, {
      method: "DELETE",
      headers: commonHeaders,
    }), 200, "DELETE /articles");
    console.log("[workerd] PostgreSQL SCRAM-SHA-256 + Extended Query CRUD: PASS");

    const concurrent = await Promise.all(Array.from({ length: 10 }, async (_, i) => {
      const label = "concurrency-" + i, data = "request-body-" + i;
      if (i % 2 === 0) {
        const result = await d1Exec(1, [{ sql: "SELECT ? AS railwork_concurrency, ? AS payload", params: [label, data] }], bootId);
        return result.rows[0];
      }
      const res = await expectStatus(await fetch(new URL("/articles", baseUrl), {
        method: "POST",
        headers: { ...commonHeaders, "content-type": "application/json" },
        body: JSON.stringify({ title: label, body: data }),
      }), 201, "concurrent article creation");
      assert.equal(res.headers.get("x-railwork-boot-id"), bootId);
      const article = await res.json();
      return [article.title, article.body];
    }));
    assert.deepEqual(concurrent, Array.from({ length: 10 }, (_, i) => ["concurrency-" + i, "request-body-" + i]));
    assert.ok((await (await fetch(new URL("/__verify/meta", baseUrl))).json()).maxActiveRequests > 1, "requests never overlapped");
    console.log("[workerd] Concurrent JSPI D1/PostgreSQL: 10/10 exact responses from the same isolate");

    // 3. Mongoid + OP_MSG + Native Rust BSON CRUD
    const noteCreate = await expectStatus(await fetch(`${baseUrl}/notes`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ title: "BSON Note", body: "Zero-JS driver", tags: ["wasm", "mongo"] }),
    }), 201, "POST /notes");
    const createdNote = await noteCreate.json();
    assert.match(createdNote.id, /^[0-9a-f]{24}$/);

    const notesList = await (await expectStatus(await fetch(`${baseUrl}/notes`, { headers: commonHeaders }), 200, "GET /notes")).json();
    assert.equal(notesList.notes.length, 1);

    await expectStatus(await fetch(`${baseUrl}/notes/${createdNote.id}`, {
      method: "DELETE",
      headers: commonHeaders,
    }), 200, "DELETE /notes");
    console.log("[workerd] Mongoid OP_MSG + Rust BSON CRUD: PASS");

    // 4. Firebase Auth (RS256 Verify) + Firestore v1 REST + RTDB
    await expectStatus(await fetch(`${baseUrl}/firebase/docs`, { headers: commonHeaders }), 401, "GET /firebase/docs unauth");

    const idToken = fb.mintIdToken("uid-777");
    await expectStatus(await fetch(`${baseUrl}/firebase/docs`, {
      method: "POST",
      headers: { ...commonHeaders, authorization: `Bearer ${idToken}`, "content-type": "application/json" },
      body: JSON.stringify({ id: "doc-1", name: "Edge Doc", count: 9, rtdb_sync: true }),
    }), 201, "POST /firebase/docs");
    const fbGet = await expectStatus(await fetch(`${baseUrl}/firebase/docs/doc-1`, {
      headers: { ...commonHeaders, authorization: `Bearer ${idToken}` },
    }), 200, "GET /firebase/docs/doc-1");
    const fbDoc = await fbGet.json();
    assert.equal(fbDoc.fields.name, "Edge Doc");
    assert.equal(fbDoc.fields.count, 9);
    assert.equal(fb.rtdbData.get("items/doc-1").name, "Edge Doc");
    console.log("[workerd] Firebase RS256 Auth + Firestore + RTDB: PASS");

    // 5. Primitives: AES-256-GCM + PBKDF2 + HMAC + KV Cache + Queue
    const encRes = await expectStatus(await fetch(`${baseUrl}/primitives/encrypt`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ plaintext: "session-user=42" }),
    }), 200, "POST /primitives/encrypt");
    assert.ok(encRes.headers.get("set-cookie")?.includes("rw_session="));
    const { token } = await encRes.json();

    const decRes = await expectStatus(await fetch(`${baseUrl}/primitives/decrypt`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ token }),
    }), 200, "POST /primitives/decrypt");
    assert.equal((await decRes.json()).plaintext, "session-user=42");

    await expectStatus(await fetch(`${baseUrl}/primitives/cache`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ key: "greeting", value: { msg: "hello-kv" }, ttl: 120 }),
    }), 200, "POST /primitives/cache");
    const cacheGet = await expectStatus(await fetch(`${baseUrl}/primitives/cache/greeting`, { headers: commonHeaders }), 200, "GET /primitives/cache/greeting");
    assert.equal((await cacheGet.json()).value.msg, "hello-kv");

    await expectStatus(await fetch(`${baseUrl}/primitives/enqueue`, {
      method: "POST",
      headers: { ...commonHeaders, "content-type": "application/json" },
      body: JSON.stringify({ article_id: 7, title: "Queued Article" }),
    }), 202, "POST /primitives/enqueue");

    const meta = await (await fetch(`${baseUrl}/__verify/meta`)).json();
    console.log(`[workerd] JSPI API: ${JSON.stringify(meta.jspi)}, queued jobs=${meta.queues.length}`);
    assert.equal(meta.queues.length, 1);

    await expectStatus(await fetch(new URL("/_railwork/queue", baseUrl), { method: "POST" }), 404, "retired HTTP route");
    const producer = await mf.getQueueProducer("RW_TEST_QUEUE");
    await producer.sendBatch([
      { body: { label: "failure", job_class: "ArticleIndexJob", arguments: [null, "Failure fixture"] } },
      { body: { label: "success", ...JSON.parse(meta.queues[0].payload) } },
    ]);
    let outcomes = [];
    for (let attempt = 0; attempt < 100 && outcomes.length < 2; attempt++) {
      await new Promise(r => setTimeout(r, 50));
      outcomes = (await (await fetch(new URL("/__verify/meta", baseUrl))).json()).queueOutcomes;
    }
    assert.deepEqual(outcomes, [["failure", "retry"], ["success", "ack"]]);
    console.log("[workerd] Native queue batch: failed job retried, successful job acknowledged, no public route");
    const indexedCache = await expectStatus(await fetch(`${baseUrl}/primitives/cache/indexed:article:7`, { headers: commonHeaders }), 200, "GET /primitives/cache/indexed:article:7");
    assert.equal((await indexedCache.json()).value.indexed, true);
    console.log("[workerd] Crypto + KV Cache + ActiveJob Queue: PASS");

    // 6. Isolate RAM budget (Wasm linear + JS heap); host OS metrics stay informational
    assert.equal(meta.vmCount, httpVms, "expected independent guest count");
    const wasmLinearMB = Number(meta.wasmMemoryMb);
    const jsHeapUsedMB = measureIsolateJsHeapMb(scratch);
    const isolateMemMB = wasmLinearMB + jsHeapUsedMB;
    assert.ok(wasmLinearMB < 75.0, `Wasm isolate linear memory ${wasmLinearMB.toFixed(2)} MB exceeded 75 MB`);
    assert.ok(isolateMemMB < 128.0, `isolate memory ${isolateMemMB.toFixed(2)} MB exceeded 128 MB budget`);
    console.log(`[workerd] Isolate wasmLinear=${wasmLinearMB.toFixed(2)} MB + jsHeapUsed=${jsHeapUsedMB.toFixed(2)} MB = ${isolateMemMB.toFixed(2)} MB (budget < 128 MB)`);
    const procMem = readProcessMemoryMb(proc.pid);
    if (procMem !== null) {
      console.log(`[workerd] host diagnostics (informational, not budgeted): workerd.exe WorkingSet=${procMem.workingSetMb.toFixed(2)} MB, PeakWorkingSet=${procMem.peakMb.toFixed(2)} MB`);
    }

    assert.ok(Number.isFinite(coldStartMs) && coldStartMs >= 0 && coldStartMs < 25.0, `median cold start ${coldStartMs.toFixed(3)}ms exceeded 25 ms budget`);
    console.log("\nALL RAILWORK PHASE 2 WORKERD E2E VERIFICATIONS PASSED!");
  } finally {
    await mf.dispose();
    pg.server.close();
    mongo.server.close();
    fb.server.close();
    rmSync(scratch, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("VERIFY FAILED:", err?.stack || err);
  process.exit(1);
});
