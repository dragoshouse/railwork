import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import ts from "typescript";
import { executeD1, decodeD1Request, encodeD1Response, D1Phase, D1Cause } from "../dist/abi.js";

function encodeReq(binding, mode, stmts) {
  const parts = [];
  const u8 = (n) => Buffer.from([n]);
  const u16 = (n) => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };
  const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32LE(n); return b; };
  const bb = Buffer.from(binding, "utf8");
  parts.push(u8(bb.length), bb, u8(mode), u16(stmts.length));
  for (const { sql, params = [] } of stmts) {
    const sb = Buffer.from(sql, "utf8");
    parts.push(u32(sb.length), sb, u16(params.length));
    for (const p of params) {
      if (p === null) parts.push(u8(0), u32(0));
      else if (typeof p === "bigint") {
        const v = Buffer.alloc(8); v.writeBigInt64LE(p);
        parts.push(u8(1), u32(8), v);
      } else if (typeof p === "string") {
        const vb = Buffer.from(p, "utf8");
        parts.push(u8(3), u32(vb.length), vb);
      } else {
        const vb = Buffer.from(p);
        parts.push(u8(4), u32(vb.length), vb);
      }
    }
  }
  return Buffer.concat(parts);
}

function decodeStructuredErr(buf) {
  const b = Buffer.from(buf);
  assert.equal(b[0], 2);
  const phase = b[1];
  const cause = b[2];
  const codeLen = b[3];
  const code = b.subarray(4, 4 + codeLen).toString("utf8");
  const msgOffset = 4 + codeLen;
  const msgLen = b.readUInt16LE(msgOffset);
  const message = b.subarray(msgOffset + 2, msgOffset + 2 + msgLen).toString("utf8");
  assert.equal(msgOffset + 2 + msgLen, b.length);
  return { phase, cause, code, message };
}

test("v0.4 structured errors separate before_dispatch, confirmed_rollback, outcome_unknown, and result_unavailable", async () => {
  const canary = "SECRET_CANARY_Z991";
  const secretSql = "SELECT * FROM private_tbl WHERE token = 'CANARY_SQL_Z992'";
  const events = [];
  const emit = (e) => events.push(e);

  // 1. Pre-dispatch precision failure: 0 execution calls
  let calls = 0;
  const db = {
    prepare: () => { const s = { bind: () => s, all: async () => { calls++; return { success: true, results: [] }; }, run: async () => { calls++; return { success: true, meta: { changes: 1 } }; } }; return s; },
    batch: async () => { calls++; return []; },
  };
  const preRes = await executeD1(encodeReq("DB", 9, [{ sql: secretSql, params: [9007199254740993n] }]), { DB: db }, emit);
  assert.deepEqual(decodeStructuredErr(preRes), {
    phase: D1Phase.BEFORE_DISPATCH,
    cause: D1Cause.PRECISION,
    code: "d1.before_dispatch.precision",
    message: "D1 parameter exceeds safe JavaScript numeric precision; use exact text",
  });
  assert.equal(calls, 0);

  // 2. Missing binding: 0 execution calls, binding name not echoed
  const bindRes = await executeD1(encodeReq("MISSING_CANARY", 8, [{ sql: "SELECT 1" }]), {}, emit);
  const bindErr = decodeStructuredErr(bindRes);
  assert.equal(bindErr.phase, D1Phase.BEFORE_DISPATCH);
  assert.equal(bindErr.cause, D1Cause.BINDING);
  assert.ok(!bindErr.message.includes("MISSING_CANARY"));
  assert.equal(calls, 0);

  // 3. Explicit structured rollback contract -> confirmed_rollback
  let rbCalls = 0;
  const rbDb = {
    prepare: () => { const s = { bind: () => s, run: async () => { rbCalls++; const e = new Error(canary); e.rolledBack = true; e.causeCategory = "constraint"; throw e; }, all: async () => ({ success: true, results: [] }) }; return s; },
  };
  const rbRes = await executeD1(encodeReq("DB", 9, [{ sql: secretSql, params: [canary] }]), { DB: rbDb }, emit);
  const rbErr = decodeStructuredErr(rbRes);
  assert.equal(rbErr.phase, D1Phase.CONFIRMED_ROLLBACK);
  assert.equal(rbErr.cause, D1Cause.CONSTRAINT);
  assert.ok(!rbErr.message.includes(canary));
  assert.equal(rbCalls, 1);

  // 4. Prose-only constraint error (like D1 today) -> conservative outcome_unknown, zero prose branching
  let proseCalls = 0;
  const proseDb = {
    prepare: () => { const s = { bind: () => s, run: async () => { proseCalls++; throw new Error(`D1_ERROR: CHECK constraint failed: ${canary}`); }, all: async () => ({ success: true, results: [] }) }; return s; },
  };
  const proseRes = await executeD1(encodeReq("DB", 9, [{ sql: secretSql, params: [canary] }]), { DB: proseDb }, emit);
  const proseErr = decodeStructuredErr(proseRes);
  assert.equal(proseErr.phase, D1Phase.OUTCOME_UNKNOWN);
  assert.equal(proseErr.cause, D1Cause.PROVIDER);
  assert.ok(!proseErr.message.includes(canary));
  assert.equal(proseCalls, 1);

  // 5. Cancellation after dispatch -> outcome_unknown + cancelled, 1 call
  let abortCalls = 0;
  const abortDb = {
    prepare: () => { const s = { bind: () => s, run: async () => { abortCalls++; const e = new Error(canary); e.name = "AbortError"; throw e; }, all: async () => ({ success: true, results: [] }) }; return s; },
  };
  const abortRes = await executeD1(encodeReq("DB", 9, [{ sql: secretSql }]), { DB: abortDb }, emit);
  const abortErr = decodeStructuredErr(abortRes);
  assert.equal(abortErr.phase, D1Phase.OUTCOME_UNKNOWN);
  assert.equal(abortErr.cause, D1Cause.CANCELLED);
  assert.equal(abortCalls, 1);

  // 6. Post-execution unsafe row / last_row_id -> result_unavailable + precision, 1 call
  for (const mode of ["row", "id"]) {
    let postCalls = 0;
    const postDb = {
      prepare: () => {
        const s = {
          bind: () => s,
          all: async () => {
            postCalls++;
            return {
              success: true,
              results: [{ risky: mode === "row" ? 2 ** 53 : 1 }],
              meta: { changes: 1, last_row_id: mode === "id" ? 2 ** 53 : 1 },
            };
          },
          run: async () => ({ success: true }),
        };
        return s;
      },
    };
    const postRes = await executeD1(encodeReq("DB", 8, [{ sql: "INSERT INTO t VALUES ('committed') RETURNING 9007199254740993 AS risky" }]), { DB: postDb }, emit);
    const postErr = decodeStructuredErr(postRes);
    assert.equal(postErr.phase, D1Phase.RESULT_UNAVAILABLE);
    assert.equal(postErr.cause, D1Cause.PRECISION);
    assert.equal(postErr.code, "d1.result_unavailable.precision");
    assert.equal(postCalls, 1);
  }

  // 7. Post-execution oversized response -> result_unavailable + result_limit, 1 call
  let bigCalls = 0;
  const bigDb = {
    prepare: () => {
      const s = { bind: () => s, all: async () => { bigCalls++; return { success: true, results: [{ data: "x".repeat(200) }], meta: { changes: 1 } }; }, run: async () => ({ success: true }) };
      return s;
    },
  };
  const bigRes = await executeD1(encodeReq("DB", 8, [{ sql: "INSERT INTO t VALUES ('ok') RETURNING data" }]), { DB: bigDb }, emit, 64);
  const bigErr = decodeStructuredErr(bigRes);
  assert.equal(bigErr.phase, D1Phase.RESULT_UNAVAILABLE);
  assert.equal(bigErr.cause, D1Cause.RESULT_LIMIT);
  assert.equal(bigCalls, 1);

  // 8. Zero canary leakage across telemetry
  const telemetryJson = JSON.stringify(events);
  assert.ok(!telemetryJson.includes(canary));
  assert.ok(!telemetryJson.includes("CANARY_SQL_Z992"));
  assert.ok(!telemetryJson.includes("MISSING_CANARY"));
});

test("v0.4 mode 11 batch returns ordered rowsets, empty rowsets, null cells, binary, and metadata in one native batch call", async () => {
  let batchCalls = 0;
  const db = {
    prepare: (sql) => { const s = { sql, bind: () => s, all: async () => { throw new Error("unexpected all"); }, run: async () => { throw new Error("unexpected run"); } }; return s; },
    batch: async (stmts) => {
      batchCalls++;
      assert.equal(stmts.length, 4);
      return [
        { success: true, results: [{ n: 11 }], meta: { changes: 0, last_row_id: null, rows_read: 1, rows_written: 0, duration: 0.5 } },
        { success: true, results: [], meta: { changes: 0, last_row_id: null, rows_read: 0, rows_written: 0, duration: 0.1 } },
        { success: true, results: [{ label: "José", raw: new Uint8Array([0, 255]), empty: null }], meta: { changes: 1, last_row_id: 7 } },
        { success: true, results: [{ n: 22 }], meta: { changes: 0, rows_read: 1, rows_written: 0, duration: 0 } },
      ];
    },
  };
  const req = encodeReq("DB", 11, [
    { sql: "SELECT 11 AS n" },
    { sql: "SELECT * FROM empty_tbl" },
    { sql: "INSERT INTO t VALUES ('José') RETURNING label, raw, empty" },
    { sql: "SELECT 22 AS n" },
  ]);
  const res = Buffer.from(await executeD1(req, { DB: db }));
  assert.equal(batchCalls, 1);
  assert.equal(res[0], 1);
  // Decode aggregate header + empty legacy rowset + JSON metadata + 4 batch rowsets
  let o = 1;
  const changes = res.readUInt32LE(o); o += 4;
  const lastRowId = Number(res.readBigInt64LE(o)); o += 8;
  assert.equal(changes, 1);
  assert.equal(lastRowId, 0);
  const topCols = res.readUInt16LE(o); o += 2;
  const topRows = res.readUInt32LE(o); o += 4;
  assert.equal(topCols, 0);
  assert.equal(topRows, 0);
  const metaLen = res.readUInt32LE(o); o += 4;
  const meta = JSON.parse(res.subarray(o, o + metaLen).toString("utf8")); o += metaLen;
  assert.equal(meta.length, 4);
  assert.deepEqual(meta[2], { changes: 1, last_row_id: 7, rows_read: null, rows_written: null, duration_ms: null });
  const rsCount = res.readUInt16LE(o); o += 2;
  assert.equal(rsCount, 4);
  // Verify first rowset has column "n" and value 11
  const c1 = res.readUInt16LE(o); o += 2;
  assert.equal(c1, 1);
  const c1Len = res.readUInt16LE(o); o += 2;
  assert.equal(res.subarray(o, o + c1Len).toString("utf8"), "n"); o += c1Len;
  const r1 = res.readUInt32LE(o); o += 4;
  assert.equal(r1, 1);
  assert.equal(res[o++], 1);
  assert.equal(res.readUInt32LE(o), 8); o += 4;
  assert.equal(Number(res.readBigInt64LE(o)), 11);
});

test("v0.1/v0.2/v0.3.1 legacy clients still work against v0.4 host with sanitized errors", async () => {
  const canary = "LEGACY_CANARY_881";
  const db = {
    prepare: () => { const s = { bind: () => s, all: async () => { throw new Error(canary); }, run: async () => ({ success: true, meta: { changes: 1 } }) }; return s; },
    batch: async () => [],
  };
  for (const mode of [1, 4]) {
    const res = Buffer.from(await executeD1(encodeReq("DB", mode, [{ sql: "SELECT 1" }]), { DB: db }));
    assert.equal(res[0], 0);
    const errLen = res.readUInt16LE(1);
    const errMsg = res.subarray(3, 3 + errLen).toString("utf8");
    assert.match(errMsg, /^RW_D1_OUTCOME_UNKNOWN:/);
    assert.ok(!errMsg.includes(canary));
  }
});

test("the actual v0.3.1 host rejects new modes without dispatch and legacy wire bytes match", async () => {
  const revision = "35bf4e26196b4b42ceb7b37cf3e99a79a5065b31";
  const root = fileURLToPath(new URL("../../../", import.meta.url));
  const fixture = mkdtempSync(join(tmpdir(), "railwork-host-031-"));
  try {
    writeFileSync(join(fixture, "package.json"), '{"type":"module"}');
    for (const name of ["abi", "abi_generated"]) {
      const source = execFileSync("git", ["show", revision + ":packages/host-wintercg/src/" + name + ".ts"], {
        cwd: root, encoding: "utf8", windowsHide: true,
      });
      const result = ts.transpileModule(source, {
        compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
      });
      writeFileSync(join(fixture, name + ".js"), result.outputText);
    }
    const previous = await import(pathToFileURL(join(fixture, "abi.js")).href);
    let calls = 0;
    const ack = { success: true, results: [], meta: { changes: 0 } };
    const reply = async () => { calls++; return ack; };
    const db = {
      prepare: () => ({ bind: () => ({ all: reply, run: reply }) }),
      batch: async (stmts) => { calls++; return stmts.map(() => ack); },
    };
    for (const mode of [8, 9, 10, 11]) {
      const frame = encodeReq("DB", mode, [{ sql: "SELECT 1" }]);
      assert.equal(decodeD1Request(frame).mode, mode);
      assert.throws(() => previous.decodeD1Request(frame), /mode/);
      assert.equal((await previous.executeD1(frame, { DB: db }))[0], 0);
    }
    assert.equal(calls, 0);
    for (const mode of [1, 2, 3, 4, 5, 6]) {
      const frame = encodeReq("DB", mode, [{ sql: "SELECT 1" }]);
      assert.deepEqual(await executeD1(frame, { DB: db }), await previous.executeD1(frame, { DB: db }));
    }
    assert.equal(calls, 12);
    assert.equal(encodeD1Response([], 0, 0, [{ changes: 0, last_row_id: null, rows_read: 0, rows_written: null, duration_ms: null }], [[]])[0], 1);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("D1 rejects missing, malformed and contradictory acknowledgements without retrying", async () => {
  const valid = { success: true, results: [] };
  const cases = [
    [8, { results: [] }],
    [8, { success: "false", results: [] }],
    [8, { success: true }],
    [8, { success: true, results: null }],
    [8, { success: true, results: {} }],
    [8, { success: true, results: [, { id: 1 }] }],
    [9, { success: true, rolledBack: true }],
    [9, { success: true, results: [null] }],
    [10, [valid, {} , valid]],
    [10, [valid, , valid]],
    [10, [valid]],
    [10, [valid, { success: false }, valid]],
    [11, [valid, { success: true, results: "not rows" }, valid]],
    [11, [valid, { success: true, results: undefined }, valid]],
  ];
  for (const [mode, reply] of cases) {
    let calls = 0;
    const provider = async () => { calls++; return reply; };
    const db = {
      prepare: () => ({ bind: () => ({ all: provider, run: provider }) }),
      batch: provider,
    };
    const stmts = Array.from({ length: mode >= 10 ? 3 : 1 }, () => ({ sql: "SELECT 1" }));
    const output = await executeD1(encodeReq("DB", mode, stmts), { DB: db });
    assert.equal(calls, 1);
    assert.equal(decodeStructuredErr(output).code, "d1.outcome_unknown.protocol", JSON.stringify(reply));
  }
});

test("D1 preserves valid zero-row, optional metadata and structured rollback semantics", async () => {
  const all = { success: true, results: [] };
  const run = { success: true, results: null };
  let calls = 0;
  const provider = (reply) => async () => { calls++; return reply; };
  const db = {
    prepare: () => ({ bind: () => ({ all: provider(all), run: provider(run) }) }),
    batch: provider([all, run]),
  };
  for (const mode of [1, 2, 3, 4, 5, 6, 8, 9, 10, 11]) {
    const stmts = Array.from({ length: [3, 6, 10, 11].includes(mode) ? 2 : 1 }, () => ({ sql: "SELECT 1" }));
    assert.equal((await executeD1(encodeReq("DB", mode, stmts), { DB: db }))[0], 1);
  }
  assert.equal(calls, 10);
  const rejected = { success: false, rolledBack: true };
  db.batch = provider([rejected, rejected]);
  const output = await executeD1(encodeReq("DB", 11, [{ sql: "SELECT 1" }, { sql: "SELECT 2" }]), { DB: db });
  assert.equal(decodeStructuredErr(output).code, "d1.confirmed_rollback.provider");
  assert.equal(calls, 11);
});
