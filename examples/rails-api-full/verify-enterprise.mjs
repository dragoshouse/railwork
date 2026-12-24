#!/usr/bin/env node
/**
 * Enterprise Serverless Verification Suite (Workstreams A-F) against real workerd/Miniflare.
 *
 * Exercises:
 *   - Unmodified emitted dist/d1-reading/worker.js and dist/d1-stock/worker.js
 *     with isolated local D1 DBs (including identical local DB IDs).
 *   - Unmodified emitted dist/rails-api-full/worker.js for:
 *     A: Text/binary identity, independently seeded UTF-8 catalog, NUL, empty, invalid UTF-8
 *     B: Pre-dispatch vs post-commit precision errors, full numeric boundaries, exact_text
 *     C: batch_results ordered rowsets, empty rowsets, atomic SQL guard, late constraint rollback,
 *        and RAILWORK_MAX_D1_RESPONSE_BYTES overflow (committed write -> ResultUnavailable)
 *     D: Absent KV (non-KV 200, KV -> ConfigurationError), cross-Worker shared KV + TTL,
 *        declared missing KV/D1/Queue binding startup failures, simulated KV outage -> ProviderError
 *     E: Canary redaction on uncaught 500 and KV provider outage
 *     F: 12 concurrent duplicate submissions across 2 Workers sharing 1 D1 DB -> 1 effect,
 *        1 outbox row, 1 receipt; 13th conflicting payload -> HTTP 409 with zero mutation
 */

import assert from "node:assert/strict";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..", "..");
const require = createRequire(import.meta.url);
const miniflarePath = require.resolve("miniflare");
const { Miniflare } = require(miniflarePath);
const workerdBin = process.env.WORKERD_BIN
  ? resolve(process.env.WORKERD_BIN)
  : createRequire(miniflarePath)("workerd").default;

const MOD_RULES = [
  { type: "ESModule", include: ["**/*.js", "**/*.mjs"] },
  { type: "CompiledWasm", include: ["**/*.wasm"], fallthrough: false },
];

function startEmittedWorker(distDir, options = {}) {
  assert.ok(existsSync(join(distDir, "worker.js")), `missing ${join(distDir, "worker.js")}`);
  assert.ok(existsSync(join(distDir, "railwork.wasm")), `missing ${join(distDir, "railwork.wasm")}`);
  process.env.MINIFLARE_WORKERD_PATH = workerdBin;
  return new Miniflare({
    scriptPath: join(distDir, "worker.js"),
    modules: true,
    modulesRoot: distDir,
    modulesRules: MOD_RULES,
    compatibilityDate: "2026-07-01",
    host: "127.0.0.1",
    port: 0,
    ...options,
  });
}

async function postJson(mf, path, body = {}, headers = {}) {
  const res = await mf.dispatchFetch(`http://127.0.0.1${path}`, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  let json = null;
  try { json = JSON.parse(text); } catch { /* raw text */ }
  return { status: res.status, text, json };
}

async function verifyEmittedD1Examples(distRoot) {
  const readingDir = resolve(distRoot, "d1-reading");
  const stockDir = resolve(distRoot, "d1-stock");

  // Use the exact same local D1 ID on two separate Miniflare instances with isolated storage
  // to verify runtime isolation with identical local IDs and distinct data.
  const mfReading = startEmittedWorker(readingDir, {
    d1Databases: { DB: "shared-local-id-test" },
  });
  const mfStock = startEmittedWorker(stockDir, {
    d1Databases: { INVENTORY: "shared-local-id-test" },
  });
  try {
    const dbR = await mfReading.getD1Database("DB");
    await dbR.prepare("CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT NOT NULL)").run();
    await dbR.prepare("INSERT INTO books (id, title) VALUES (?, ?)").bind(1, "Guía de Railwork").run();

    const dbS = await mfStock.getD1Database("INVENTORY");
    await dbS.prepare("CREATE TABLE stock (id INTEGER PRIMARY KEY, label TEXT NOT NULL, exact_weight TEXT NOT NULL)").run();
    await dbS.prepare("INSERT INTO stock (id, label, exact_weight) VALUES (?, ?, ?)").bind(1, "Valve A", "12.5000").run();

    const r1 = await mfReading.dispatchFetch("http://127.0.0.1/books/1");
    assert.equal(r1.status, 200);
    assert.deepEqual(await r1.json(), { title: "Guía de Railwork" });

    const r2 = await mfStock.dispatchFetch("http://127.0.0.1/counts");
    assert.equal(r2.status, 200);
    assert.deepEqual(await r2.json(), { stock: [["Valve A", "12.5000"]] });

    // Confirm d1-reading DB does not contain stock table (isolated despite identical local ID).
    await assert.rejects(() => dbR.prepare("SELECT * FROM stock").all());
    console.log("[enterprise] emitted d1-reading & d1-stock isolated Workers: PASS");
  } finally {
    await mfReading.dispose();
    await mfStock.dispose();
  }
}

async function verifyDeclaredBindingStartupFailures(apiDir) {
  const cases = [
    { name: "RAILWORK_KV_BINDING", bindings: { RAILWORK_KV_BINDING: "ABSENT_KV" }, match: /KV binding/i },
    { name: "RAILWORK_D1_BINDINGS", bindings: { RAILWORK_D1_BINDINGS: "ABSENT_DB" }, match: /D1 binding/i },
    { name: "RAILWORK_QUEUES", bindings: { RAILWORK_QUEUES: "jobs=ABSENT_Q" }, match: /queue binding/i },
  ];
  for (const c of cases) {
    const mf = startEmittedWorker(apiDir, { bindings: c.bindings });
    try {
      let threw = false;
      let errMsg = "";
      try {
        const res = await mf.dispatchFetch("http://127.0.0.1/health");
        if (res.status >= 500) {
          threw = true;
          errMsg = await res.text();
        }
      } catch (e) {
        threw = true;
        errMsg = String(e);
      }
      assert.ok(threw, `expected startup failure for missing ${c.name}`);
      if (errMsg && !errMsg.includes("internal error")) {
        assert.match(errMsg, c.match);
      }
    } finally {
      await mf.dispose();
    }
  }
  console.log("[enterprise] startup binding validation (KV/D1/Queue): PASS");
}

async function verifyTextBinaryOutcomesBatchAndRedaction(apiDir) {
  const canary = "ULTRA_SECRET_CANARY_E99";
  const mf = startEmittedWorker(apiDir, {
    d1Databases: { DB: "ent-db", INVENTORY: "ent-inv" },
    bindings: {
      RAILWORK_D1_BINDINGS: "DB,INVENTORY",
      RAILWORK_VERIFY_CANARY: canary,
    },
  });
  try {
    // Workstream D: non-KV app boots and serves 200 without KV binding.
    const health = await mf.dispatchFetch("http://127.0.0.1/health");
    assert.equal(health.status, 200);

    // Workstream D: unconfigured KV fails closed with ConfigurationError (never memory fallback).
    const kvPut = await postJson(mf, "/__verify/enterprise/kv", { op: "put", key: "k", value: "v", ttl: 60 });
    assert.equal(kvPut.status, 503);
    assert.equal(kvPut.json.error_class, "Railwork::KV::ConfigurationError");
    const kvGet = await postJson(mf, "/__verify/enterprise/kv", { op: "get", key: "k" });
    assert.equal(kvGet.status, 503);
    assert.equal(kvGet.json.error_class, "Railwork::KV::ConfigurationError");

    // Workstream A: independently seed catalog ('A', 'José') via Miniflare D1 API.
    const db = await mf.getD1Database("DB");
    await db.prepare("CREATE TABLE catalog (id TEXT PRIMARY KEY, label TEXT NOT NULL)").run();
    await db.prepare("INSERT INTO catalog (id, label) VALUES (?, ?)").bind("A", "A").run();
    await db.prepare("INSERT INTO catalog (id, label) VALUES (?, ?)").bind("José", "José").run();

    // HTTP/1.1 headers in Fetch are ByteString (ASCII/Latin-1); use ASCII "A" via D1.text(header)
    // and UTF-8 "José" via JSON body, Ruby literal, and D1.text(raw).
    const tb = await postJson(mf, "/__verify/enterprise/text-binary", { label: "José" }, { "x-rw-text": "A" });
    assert.equal(tb.status, 200, tb.text);
    assert.deepEqual(tb.json.seeded_a, [["A", "A"]]);
    assert.deepEqual(tb.json.seeded_jose, [["José", "José"]]);
    assert.deepEqual(tb.json.json_hits, [["José", "José"]]);
    assert.deepEqual(tb.json.header_hits, [["A", "A"]], `header_hits=${JSON.stringify(tb.json.header_hits)}`);
    assert.equal(tb.json.literal_encoding, "UTF-8");
    assert.equal(tb.json.nul_text_encoding, "UTF-8");
    assert.equal(tb.json.nul_text_len, 3);
    assert.equal(tb.json.nul_text_exact, true);
    assert.equal(tb.json.nul_blob_encoding, "ASCII-8BIT");
    assert.deepEqual(tb.json.nul_blob_bytes, [97, 0, 98]);
    assert.equal(tb.json.empty_text, "");
    assert.deepEqual(tb.json.empty_blob_bytes, []);
    assert.deepEqual(tb.json.row3_blob_bytes, [65]);
    assert.deepEqual(tb.json.row4_blob_bytes, [65]);
    assert.equal(tb.json.invalid_rejected, true);
    assert.equal(tb.json.unique_ok, true);
    const typeMap = Object.fromEntries(tb.json.types.map(([id, tt, bt, bl]) => [id, { tt, bt, bl }]));
    assert.deepEqual(typeMap.row1, { tt: "text", bt: "blob", bl: 3 });
    assert.deepEqual(typeMap.row2, { tt: "text", bt: "blob", bl: 0 });
    assert.deepEqual(typeMap.row3, { tt: "text", bt: "blob", bl: 1 });
    assert.deepEqual(typeMap.row4, { tt: "text", bt: "blob", bl: 1 });
    console.log("[enterprise] Workstream A (text/binary identity in workerd): PASS");

    // Workstream B: outcomes & numeric boundary matrix.
    const oc = await postJson(mf, "/__verify/enterprise/outcomes");
    assert.equal(oc.status, 200, oc.text);
    assert.deepEqual(oc.json.pre_err, {
      class: "Railwork::D1::PrecisionError",
      phase: "before_dispatch",
      cause: "precision",
      before_dispatch: true,
    });
    assert.equal(oc.json.after_pre_count, 0);
    assert.deepEqual(oc.json.post_err, {
      class: "Railwork::D1::ResultUnavailable",
      phase: "result_unavailable",
      cause: "precision",
      execution_confirmed: true,
      result_unavailable: true,
    });
    assert.equal(oc.json.after_post_count, 1);
    assert.equal(oc.json.boundaries.safe_pos, 9_007_199_254_740_991);
    assert.equal(oc.json.boundaries.safe_neg, -9_007_199_254_740_991);
    assert.equal(oc.json.boundaries.pos_2p53_rejected, true);
    assert.equal(oc.json.boundaries.neg_2p53_rejected, true);
    assert.equal(oc.json.boundaries.pos_i64_max_rejected, true);
    assert.equal(oc.json.boundaries.neg_i64_min_rejected, true);
    assert.equal(oc.json.boundaries.nan_rejected, true);
    assert.equal(oc.json.boundaries.inf_rejected, true);
    assert.equal(oc.json.boundaries.exact_neg, "-17.00100");
    assert.equal(oc.json.boundaries.exact_zero, "+0.00000000");
    console.log("[enterprise] Workstream B (outcomes & boundaries in workerd): PASS");

    // Workstream C: batch rowsets, SQL guard, late constraint rollback.
    const ba = await postJson(mf, "/__verify/enterprise/batch");
    assert.equal(ba.status, 200, ba.text);
    assert.equal(ba.json.mixed_count, 4);
    assert.deepEqual(ba.json.mixed_r0_cols, ["id", "name", "qty"]);
    assert.deepEqual(ba.json.mixed_r0_rows, [[1, "alpha", 5]]);
    assert.deepEqual(ba.json.mixed_r1_rows, [[2, "José"]]);
    assert.deepEqual(ba.json.mixed_r2_rows, [[6]]);
    assert.deepEqual(ba.json.mixed_r3_cols, []);
    assert.deepEqual(ba.json.mixed_r3_rows, []);
    assert.ok(ba.json.guard_err, "expected guard error");
    assert.equal(ba.json.row3_after_guard, 0);
    assert.ok(ba.json.late_err, "expected late constraint error");
    assert.equal(ba.json.row4_after_late, 0);
    console.log("[enterprise] Workstream C (batch_results, SQL guard, rollback): PASS");

    // Workstream E: uncaught 500 redacts canary.
    const uncaught = await postJson(mf, "/__verify/enterprise/uncaught");
    assert.equal(uncaught.status, 500);
    assert.ok(!uncaught.text.includes(canary), `canary leaked in 500 body: ${uncaught.text}`);
    console.log("[enterprise] Workstream E (uncaught 500 canary redaction): PASS");

    // Runtime checks: unicode_normalize fix, date_core LoadError confirmation, Time.utc workaround.
    const rt = await postJson(mf, "/__verify/enterprise/runtime-checks");
    assert.equal(rt.status, 200, rt.text);
    assert.equal(rt.json.unicode_nfc, "café");
    assert.equal(rt.json.unicode_nfd_match, true);
    assert.equal(rt.json.unicode_normalized, true);
    assert.equal(rt.json.unicode_nfkc, "fi");
    assert.equal(rt.json.utf16be_dummy, true);
    assert.equal(rt.json.ucs2be_alias, true);
    assert.match(rt.json.date_load_error, /date_core/);
    assert.equal(rt.json.time_utc_iso, "2026-12-23T12:00:00Z");
    console.log("[enterprise] runtime checks (unicode_normalize, date_core, Time.utc): PASS");
  } finally {
    await mf.dispose();
  }

  // Workstream C: oversized response post-commit -> ResultUnavailable (result_limit), row committed.
  const mfSmall = startEmittedWorker(apiDir, {
    d1Databases: { DB: "ent-db-small", INVENTORY: "ent-inv-small" },
    bindings: { RAILWORK_MAX_D1_RESPONSE_BYTES: "256" },
  });
  try {
    const over = await postJson(mfSmall, "/__verify/enterprise/batch", { mode: "oversized" });
    assert.equal(over.status, 200, over.text);
    assert.deepEqual(over.json.err, {
      class: "Railwork::D1::ResultUnavailable",
      phase: "result_unavailable",
      cause: "result_limit",
      execution_confirmed: true,
    });
    assert.equal(over.json.count, 1);
    console.log("[enterprise] Workstream C (maxD1ResponseBytes post-commit overflow): PASS");
  } finally {
    await mfSmall.dispose();
  }
}

async function verifyMultiWorkerKvAndOutage(apiDir) {
  const kvDir = mkdtempSync(join(tmpdir(), "railwork-kv-shared-"));
  const mfA = startEmittedWorker(apiDir, {
    kvNamespaces: { APP_KV: "shared-kv-ns" },
    kvPersist: kvDir,
    bindings: { RAILWORK_KV_BINDING: "APP_KV" },
  });
  const mfB = startEmittedWorker(apiDir, {
    kvNamespaces: { APP_KV: "shared-kv-ns" },
    kvPersist: kvDir,
    bindings: { RAILWORK_KV_BINDING: "APP_KV" },
  });
  try {
    const put = await postJson(mfA, "/__verify/enterprise/kv", { op: "put", key: "shared:1", value: "from-A", ttl: 120 });
    assert.equal(put.status, 200, put.text);
    assert.equal(put.json.ok, true);

    const getB = await postJson(mfB, "/__verify/enterprise/kv", { op: "get", key: "shared:1" });
    assert.equal(getB.status, 200, getB.text);
    assert.deepEqual(getB.json, { found: true, value: "from-A" });

    const delB = await postJson(mfB, "/__verify/enterprise/kv", { op: "delete", key: "shared:1" });
    assert.equal(delB.status, 200, delB.text);

    const getA = await postJson(mfA, "/__verify/enterprise/kv", { op: "get", key: "shared:1" });
    assert.equal(getA.status, 200, getA.text);
    assert.deepEqual(getA.json, { found: false, value: null });
    console.log("[enterprise] Workstream D (cross-Worker shared KV + delete): PASS");
  } finally {
    await mfA.dispose();
    await mfB.dispose();
    rmSync(kvDir, { recursive: true, force: true });
  }

  // Simulated KV provider outage must raise ProviderError, redact canary, and never fall back to memory.
  const scratch = mkdtempSync(join(tmpdir(), "railwork-kv-outage-"));
  const canary = "KV_OUTAGE_CANARY_E42";
  try {
    cpSync(join(apiDir, "host"), join(scratch, "host"), { recursive: true });
    cpSync(join(apiDir, "railwork.wasm"), join(scratch, "railwork.wasm"));
    writeFileSync(join(scratch, "worker.js"), `
import { createRailworkHost } from "./host/index.js";
import railworkWasm from "./railwork.wasm";
let host;
const brokenKv = {
  async get() { throw new Error("provider down ${canary}"); },
  async put() { throw new Error("provider down ${canary}"); },
  async delete() { throw new Error("provider down ${canary}"); },
};
export default {
  async fetch(request, env) {
    host ??= await createRailworkHost(railworkWasm, { env, kv: brokenKv });
    return host.fetch(request);
  },
};
`);
    const mfOutage = new Miniflare({
      scriptPath: join(scratch, "worker.js"),
      modules: true,
      modulesRoot: scratch,
      modulesRules: MOD_RULES,
      compatibilityDate: "2026-07-01",
      host: "127.0.0.1",
      port: 0,
    });
    try {
      const p = await postJson(mfOutage, "/__verify/enterprise/kv", { op: "put", key: "k", value: "v", ttl: 60 });
      assert.equal(p.status, 503);
      assert.equal(p.json.error_class, "Railwork::KV::ProviderError");
      assert.ok(!p.text.includes(canary), `canary leaked: ${p.text}`);
      const g = await postJson(mfOutage, "/__verify/enterprise/kv", { op: "get", key: "k" });
      assert.equal(g.status, 503);
      assert.equal(g.json.error_class, "Railwork::KV::ProviderError");
      assert.ok(!g.text.includes(canary), `canary leaked: ${g.text}`);
      console.log("[enterprise] Workstream D+E (KV outage ProviderError + canary redaction): PASS");
    } finally {
      await mfOutage.dispose();
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

async function verifyTwoWorkerIdempotency(apiDir) {
  const d1Dir = mkdtempSync(join(tmpdir(), "railwork-idem-shared-"));
  const mf1 = startEmittedWorker(apiDir, {
    d1Databases: { DB: "idem-db" },
    d1Persist: d1Dir,
  });
  const mf2 = startEmittedWorker(apiDir, {
    d1Databases: { DB: "idem-db" },
    d1Persist: d1Dir,
  });
  try {
    const init = await postJson(mf1, "/__verify/enterprise/idempotency", { init: true, key: "init" });
    assert.equal(init.status, 200, init.text);

    // 12 concurrent duplicate submissions across 2 separate Workers sharing 1 D1 DB.
    const jobs = Array.from({ length: 12 }, (_, i) =>
      postJson(i % 2 === 0 ? mf1 : mf2, "/__verify/enterprise/idempotency", {
        key: "order-idem-1",
        payload: "charge-100",
      })
    );
    const results = await Promise.all(jobs);
    for (const r of results) {
      assert.equal(r.status, 200, r.text);
      assert.equal(r.json.idem_key, "order-idem-1");
      assert.equal(r.json.status, "applied");
    }
    const hashes = new Set(results.map((r) => r.json.payload_hash));
    assert.equal(hashes.size, 1, "all 12 responses must share identical payload_hash");

    const db = await mf1.getD1Database("DB");
    const eff = await db.prepare("SELECT COUNT(*) AS n FROM idem_effects").first();
    const out = await db.prepare("SELECT COUNT(*) AS n FROM idem_outbox").first();
    const rec = await db.prepare("SELECT COUNT(*) AS n FROM idem_receipts").first();
    assert.equal(eff.n, 1, `expected 1 effect, got ${eff.n}`);
    assert.equal(out.n, 1, `expected 1 outbox row, got ${out.n}`);
    assert.equal(rec.n, 1, `expected 1 receipt, got ${rec.n}`);

    // 13th submission: same key, different payload -> 409 conflict, zero state mutation.
    const conflict = await postJson(mf2, "/__verify/enterprise/idempotency", {
      key: "order-idem-1",
      payload: "charge-999",
    });
    assert.equal(conflict.status, 409, conflict.text);
    assert.equal(conflict.json.error, "idempotency_conflict");

    const effAfter = await db.prepare("SELECT COUNT(*) AS n, MIN(payload) AS p FROM idem_effects").first();
    const outAfter = await db.prepare("SELECT COUNT(*) AS n FROM idem_outbox").first();
    const recAfter = await db.prepare("SELECT COUNT(*) AS n FROM idem_receipts").first();
    assert.equal(effAfter.n, 1);
    assert.equal(effAfter.p, "charge-100");
    assert.equal(outAfter.n, 1);
    assert.equal(recAfter.n, 1);

    console.log("[enterprise] Workstream F (2-Worker 12x concurrent idempotency + 409 conflict): PASS");
  } finally {
    await mf1.dispose();
    await mf2.dispose();
    rmSync(d1Dir, { recursive: true, force: true });
  }
}

async function verifyScheduledNoop(apiDir) {
  const scratch = mkdtempSync(join(tmpdir(), "railwork-sched-noop-"));
  try {
    for (const item of ["worker.js", "railwork.wasm", "host"]) {
      cpSync(join(apiDir, item), join(scratch, item), { recursive: true });
    }
    writeFileSync(join(scratch, "sched-probe.mjs"), `
import worker from "./worker.js";
export default {
  async fetch(_request, env, ctx) {
    await worker.scheduled({ cron: "*/5 * * * *", scheduledTime: 1700000000000 }, env, ctx);
    return Response.json({ ok: true });
  },
};
`);
    const mf = new Miniflare({
      scriptPath: join(scratch, "sched-probe.mjs"),
      modules: true,
      modulesRoot: scratch,
      modulesRules: MOD_RULES,
      compatibilityDate: "2026-07-01",
      host: "127.0.0.1",
      port: 0,
    });
    try {
      const res = await mf.dispatchFetch("http://127.0.0.1/");
      const text = await res.text();
      assert.equal(res.status, 200, text);
      assert.deepEqual(JSON.parse(text), { ok: true });
      console.log("[enterprise] scheduled no-op when no handlers registered: PASS");
    } finally {
      await mf.dispose();
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

async function main() {
  const apiDir = resolve(process.argv[2] ?? join(repoRoot, "dist/rails-api-full"));
  await verifyEmittedD1Examples(resolve(process.argv[3] ?? join(repoRoot, "dist")));
  await verifyDeclaredBindingStartupFailures(apiDir);
  await verifyTextBinaryOutcomesBatchAndRedaction(apiDir);
  await verifyMultiWorkerKvAndOutage(apiDir);
  await verifyTwoWorkerIdempotency(apiDir);
  await verifyScheduledNoop(apiDir);
  console.log("[enterprise] ALL ENTERPRISE SERVERLESS CHECKS PASSED");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
