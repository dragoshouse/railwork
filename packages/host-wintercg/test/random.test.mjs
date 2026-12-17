import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import test from "node:test";
import { fillSecureRandom } from "../dist/index.js";

test("splits secure randomness at the Web Crypto byte limit", () => {
  const seen = [];
  const provider = {
    getRandomValues(chunk) {
      assert.ok(chunk.byteLength > 0 && chunk.byteLength <= 65536);
      seen.push(chunk.byteLength);
      chunk.fill(seen.length);
      return chunk;
    },
  };
  const bytes = new Uint8Array(131073);
  fillSecureRandom(provider, new Uint8Array());
  assert.deepEqual(seen, []);
  fillSecureRandom(provider, bytes);
  assert.deepEqual(seen, [65536, 65536, 1]);
  assert.ok(bytes.subarray(0, 65536).every((byte) => byte === 1));
  assert.ok(bytes.subarray(65536, 131072).every((byte) => byte === 2));
  assert.equal(bytes[131072], 3);
  assert.doesNotThrow(() => fillSecureRandom(webcrypto, new Uint8Array(1 << 20)));
});

test("provider errors do not trigger alternate randomness", () => {
  const failure = Error("provider unavailable");
  assert.throws(
    () => fillSecureRandom({getRandomValues() { throw failure; }}, new Uint8Array(1)),
    (error) => error === failure,
  );
});
