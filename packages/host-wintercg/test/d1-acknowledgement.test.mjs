import test from "node:test";
import assert from "node:assert/strict";
import { executeD1 } from "../dist/abi.js";

function request(mode, count = [3, 6].includes(mode) ? 2 : 1) {
  const statement = Buffer.from("0800000053454c45435420310000", "hex");
  const header = Buffer.from([2, 68, 66, mode, count, 0]);
  return Buffer.concat([header, ...Array.from({ length: count }, () => statement)]);
}

const ok = { success: true, results: [], meta: { changes: 0 } };
async function execute(mode, providerResult) {
  let calls = 0;
  const invoke = async () => { calls++; return providerResult; };
  const statement = { bind: () => statement, all: invoke, run: invoke };
  const frame = Buffer.from(await executeD1(request(mode), {
    DB: { prepare: () => statement, batch: invoke },
  }));
  assert.equal(calls, 1, "dispatch exactly once");
  return frame;
}
function assertUnknown(frame) {
  assert.equal(frame[0], 0);
  assert.match(frame.subarray(3).toString("utf8"), /^RW_D1_OUTCOME_UNKNOWN:/);
}

test("D1 keeps positive acknowledgements compatible with all six existing ABI modes", async () => {
  for (const mode of [1, 2, 3, 4, 5, 6]) {
    assert.equal((await execute(mode, [3, 6].includes(mode) ? [ok, ok] : ok))[0], 1);
  }
});

test("D1 requires an explicit true for every expected batch statement", async () => {
  for (const mode of [3, 6]) {
    for (const response of [null, { 0: ok, 1: ok, length: 2 }, [], [ok], [ok, ok, ok],
      [ok, ,], [ok, null], [ok, undefined], [ok, {}], [ok, { success: false }],
      [ok, { success: "true" }], [ok, { success: 1 }]]) {
      assertUnknown(await execute(mode, response));
    }
  }
});

test("D1 treats invalid single-statement acknowledgements as uncertain and never retries", async () => {
  for (const mode of [1, 2, 4, 5]) {
    for (const response of [null, undefined, {}, { success: false }, { success: "true" }]) {
      assertUnknown(await execute(mode, response));
    }
  }
});

test("D1 distinguishes a confirmed execution with an unusable result", async () => {
  for (const mode of [1, 4]) {
    const frame = await execute(mode, { ...ok, results: [{ unsupported: {} }] });
    assert.equal(frame[0], 0);
    assert.match(frame.subarray(3).toString("utf8"), /^RW_D1_RESULT_UNAVAILABLE:/);
  }
});
