import test from "node:test";
import assert from "node:assert/strict";
import { decodeD1Request, D1PrecisionError, encodeD1Response, executeD1 } from "../dist/abi.js";

function request(tag, bytes) {
  const head = Buffer.from("0244420101000800000053454c45435420310100", "hex");
  const size = Buffer.alloc(4); size.writeUInt32LE(bytes.length);
  return Buffer.concat([head, Uint8Array.of(tag), size, bytes]);
}
function integer(value) { const b = Buffer.alloc(8); b.writeBigInt64LE(value); return b; }

test("D1 rejects unsafe wire integers and keeps the safe signed boundaries", () => {
  for (const v of [9007199254740991n, -9007199254740991n]) {
    assert.equal(decodeD1Request(request(1, integer(v))).stmts[0].params[0], Number(v));
  }
  for (const v of [9007199254740992n, 9007199254740993n, -9007199254740992n, -9007199254740993n, (1n << 63n) - 1n, -(1n << 63n)]) {
    assert.throws(() => decodeD1Request(request(1, integer(v))), D1PrecisionError);
    assert.throws(() => encodeD1Response([{ v }], 0, 0), D1PrecisionError);
  }
});
test("D1 validates row ids, cells and binary response bytes", () => {
  for (const id of [NaN, Infinity, 1.5, 9007199254740992, -9007199254740992]) {
    assert.throws(() => encodeD1Response([], 0, id), D1PrecisionError);
  }
  assert.throws(() => encodeD1Response([{ n: Infinity }], 0, 0), D1PrecisionError);
  assert.throws(() => encodeD1Response([{ n: [256] }], 0, 0), TypeError);
  assert.throws(() => encodeD1Response([{ n: 1 }, { m: 2 }], 0, 0), TypeError);
  assert.deepEqual(decodeD1Request(request(4, Uint8Array.of(0, 255))).stmts[0].params[0], Uint8Array.of(0, 255));
  assert.equal(decodeD1Request(request(0, new Uint8Array())).stmts[0].params[0], null);
  assert.equal(decodeD1Request(request(3, new TextEncoder().encode("niño ₡"))).stmts[0].params[0], "niño ₡");
});
test("D1 preserves exact strings without reinterpreting them as numbers", () => {
  for (const text of ["123456789012345678901234567890", "-9007199254740993", "123.45000"]) {
    assert.equal(decodeD1Request(request(3, new TextEncoder().encode(text))).stmts[0].params[0], text);
    assert.ok(Buffer.from(encodeD1Response([{ text }], 0, 0)).includes(text));
  }
});

test("D1 explicitly distinguishes missing and zero metadata", async () => {
  const extended = request(3, new TextEncoder().encode("sample"));
  extended[3] = 5; // mode 5 is execute with metadata; legacy frame starts with a u8 binding length.
  const prepared = { bind: () => prepared, run: async () => ({ success: true, meta: { changes: 0, rows_read: 0 } }) };
  const response = Buffer.from(await executeD1(extended, { DB: { prepare: () => prepared } }));
  assert.equal(response[0], 1);
  assert.deepEqual(JSON.parse(response.subarray(23).toString("utf8")), [{
    changes: 0, last_row_id: null, rows_read: 0, rows_written: null, duration_ms: null,
  }]);
});

test("D1 does not retry an interrupted execution or fall through unknown bindings", async () => {
  const extended = request(3, new TextEncoder().encode("sample"));
  extended[3] = 5;
  let executions = 0;
  const prepared = { bind: () => prepared, run: async () => { executions++; throw new Error("interrupted"); } };
  const response = Buffer.from(await executeD1(extended, { DB: { prepare: () => prepared } }));
  assert.equal(response[0], 0);
  const msg = response.subarray(3).toString("utf8");
  assert.match(msg, /^RW_D1_OUTCOME_UNKNOWN:/);
  assert.ok(!msg.includes("interrupted"), "provider error prose leaked in legacy error frame");
  assert.equal(executions, 1);
  const missing = Buffer.from(await executeD1(extended, { OTHER: { prepare: () => prepared } }));
  assert.match(missing.subarray(3).toString("utf8"), /^RW_D1_BINDING:/);
  assert.equal(executions, 1);
});
