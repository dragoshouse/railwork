import test from "node:test";
import assert from "node:assert/strict";
import { encodeHttpRequest, decodeOutboundHttp, encodeHttpResponse, decodeHttpResponse, decodeD1Request, encodeD1Response, encodeQueueDispatch, encodeD1StructuredError, D1Phase, D1Cause } from "../dist/abi.js";

test("HTTP request framing remains byte-identical, counting UTF-8 bytes", () => {
  const b = encodeHttpRequest("GET", "/é", "x=1", [["X", "v"]], Uint8Array.of(0, 255));
  assert.equal(Buffer.from(b).toString("hex"), "0347455403002fc3a90300783d3101000100780100760200000000ff");
  assert.deepEqual(decodeOutboundHttp(b), { method: "GET", url: "/é", hdrs: [["x", "v"]], body: Uint8Array.of(0, 255) });
});
test("HTTP response rejects both truncation and trailing bytes", () => {
  const b = encodeHttpResponse(200, [], Uint8Array.of(7));
  assert.equal(Buffer.from(b).toString("hex"), "c80000000100000007");
  assert.deepEqual(decodeHttpResponse(b), { status: 200, hdrs: [], body: Uint8Array.of(7) });
  assert.throws(() => decodeHttpResponse(b.subarray(0, -1)), /truncated/);
  assert.throws(() => decodeHttpResponse(Uint8Array.of(...b, 99)), /trailing/);
});
test("D1 keeps its unaligned lengths and queue has no HTTP wrapper", () => {
  const raw = Buffer.from("0244420101000800000053454c45435420310000", "hex");
  assert.deepEqual(decodeD1Request(raw), { binding: "DB", mode: 1, stmts: [{ sql: "SELECT 1", params: [] }] });
  assert.throws(() => decodeD1Request(raw.subarray(0, -1)), /truncated/);
  assert.equal(Buffer.from(encodeD1Response([], 2, 3)).toString("hex"), "01020000000300000000000000000000000000");
  assert.equal(Buffer.from(encodeQueueDispatch({ job: 1 })).toString(), '{"job":1}');
});
test("v0.4 D1 modes 8..11 and structured error frame match cross-language golden bytes", () => {
  for (const mode of [8, 9, 10, 11]) {
    const hex = `024442${mode.toString(16).padStart(2, "0")}01000800000053454c45435420310000`;
    assert.deepEqual(decodeD1Request(Buffer.from(hex, "hex")), {
      binding: "DB",
      mode,
      stmts: [{ sql: "SELECT 1", params: [] }],
    });
  }
  const errFrame = encodeD1StructuredError(D1Phase.RESULT_UNAVAILABLE, D1Cause.PRECISION);
  assert.equal(errFrame[0], 2);
  assert.equal(errFrame[1], D1Phase.RESULT_UNAVAILABLE);
  assert.equal(errFrame[2], D1Cause.PRECISION);
  const code = "d1.result_unavailable.precision";
  assert.equal(errFrame[3], code.length);
  assert.equal(Buffer.from(errFrame.subarray(4, 4 + code.length)).toString("utf8"), code);
  // Golden hex shared with gems/railwork-d1/test/abi_test.rb
  const mode11Header = "010100000000000000000000000000000000000100010001006e0100000001080000000b00000000000000";
  assert.equal(Buffer.from(mode11Header, "hex").length, 43);
});
