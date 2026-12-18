import assert from "node:assert/strict";
import test from "node:test";
import {
  KV_GET_INVALID,
  KV_GET_MISS,
  KV_GET_PROVIDER_ERROR,
  KV_GET_UNCONFIGURED,
  KV_PUT_INVALID,
  KV_PUT_OK,
  KV_PUT_PROVIDER_ERROR,
  KV_PUT_UNCONFIGURED,
  createKvBridge,
  workerD1Options,
  workerKvOptions,
} from "../dist/kv.js";
import { createTelemetry } from "../dist/telemetry.js";

const enc = new TextEncoder();
const dec = new TextDecoder();

function makeMockPack() {
  const saved = [];
  const pack = (bytes) => {
    const id = saved.length + 1;
    saved.push(bytes.slice());
    return (BigInt(id) << 32n) | BigInt(bytes.length);
  };
  return { pack, saved };
}

function makeFakeKv(store = new Map()) {
  return {
    async get(key, type) {
      assert.equal(type, "arrayBuffer");
      const val = store.get(key);
      return val ? val.slice().buffer : null;
    },
    async put(key, value) {
      store.set(key, new Uint8Array(value).slice());
    },
    async delete(key) {
      store.delete(key);
    },
  };
}

test("workerKvOptions allows absent KV and validates declared bindings", () => {
  assert.deepEqual(workerKvOptions(undefined), {});
  assert.deepEqual(workerKvOptions({}), {});
  assert.deepEqual(workerKvOptions({ RAILWORK_KV: undefined }), {});

  const kv = makeFakeKv();
  assert.equal(workerKvOptions({ RAILWORK_KV: kv }).kv, kv);
  assert.equal(workerKvOptions({ RAILWORK_KV_BINDING: "APP_KV", APP_KV: kv }).kv, kv);

  assert.throws(() => workerKvOptions({ RAILWORK_KV: {} }), /Missing or invalid required Railwork KV binding: RAILWORK_KV/);
  assert.throws(() => workerKvOptions({ RAILWORK_KV_BINDING: "MISSING_KV" }), /Missing or invalid required Railwork KV binding: MISSING_KV/);
  assert.throws(() => workerKvOptions({ RAILWORK_KV_BINDING: "BAD-NAME" }), /Invalid Railwork KV binding declaration/);
  assert.throws(() => workerKvOptions({ RAILWORK_KV_BINDING: "" }), /Invalid Railwork KV binding declaration/);
  assert.throws(() => workerKvOptions({ RAILWORK_KV_BINDING: 42 }), /Invalid Railwork KV binding declaration/);
});

test("workerD1Options allows absent declaration and rejects missing, duplicate, or invalid D1 bindings", () => {
  const db = { prepare() {}, batch() {} };
  assert.doesNotThrow(() => workerD1Options(undefined));
  assert.doesNotThrow(() => workerD1Options({}));
  assert.doesNotThrow(() => workerD1Options({ RAILWORK_D1_BINDINGS: "DB, INVENTORY", DB: db, INVENTORY: db }));

  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: "" }), /must not be empty/);
  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: 123 }), /must be a string/);
  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: "DB,DB", DB: db }), /Duplicate/);
  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: "BAD-NAME" }), /Invalid/);
  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: "MISSING_DB" }), /Missing or invalid required Railwork D1 binding: MISSING_DB/);
  assert.throws(() => workerD1Options({ RAILWORK_D1_BINDINGS: "DB", DB: { prepare() {} } }), /Missing or invalid required Railwork D1 binding: DB/);
});

test("unconfigured KV bridge fails closed without implicit memory fallback", async () => {
  const events = [];
  const { pack } = makeMockPack();
  const bridge = createKvBridge({}, createTelemetry((e) => events.push(e)), pack);

  assert.equal(bridge.localStore, undefined);
  assert.equal(await bridge.put(enc.encode("k"), enc.encode("v"), 60), KV_PUT_UNCONFIGURED);
  assert.equal(await bridge.get(enc.encode("k")), KV_GET_UNCONFIGURED);
  assert.equal(await bridge.put(enc.encode("k"), new Uint8Array(0), 0xffffffff), KV_PUT_UNCONFIGURED);

  assert.equal(events.length, 3);
  assert.ok(events.every((e) => e.kind === "kv" && e.outcome === "error" && e.error === "binding"));
});

test("remote KV distinguishes miss, hit, and empty value; provider failures sanitize and never fall back", async () => {
  const store = new Map();
  const { pack, saved } = makeMockPack();
  const events = [];
  const emit = createTelemetry((e) => events.push(e));
  const remote = makeFakeKv(store);
  const bridge = createKvBridge({ kv: remote }, emit, pack);

  assert.equal(await bridge.get(enc.encode("missing")), KV_GET_MISS);
  assert.equal(await bridge.put(enc.encode("empty"), new Uint8Array(0), 0), KV_PUT_OK);
  const emptyPacked = await bridge.get(enc.encode("empty"));
  assert.ok(emptyPacked !== KV_GET_MISS && (emptyPacked >> 32n) > 0n);
  assert.equal(Number(emptyPacked & 0xffffffffn), 0);

  assert.equal(await bridge.put(enc.encode("greeting"), enc.encode("José"), 120), KV_PUT_OK);
  const hit = await bridge.get(enc.encode("greeting"));
  assert.equal(dec.decode(saved[Number(hit >> 32n) - 1]), "José");

  // Invalid keys rejected pre-dispatch.
  assert.equal(await bridge.get(new Uint8Array(0)), KV_GET_INVALID);
  assert.equal(await bridge.get(new Uint8Array([0xff])), KV_GET_INVALID);
  assert.equal(await bridge.put(new Uint8Array(513).fill(97), enc.encode("x"), 0), KV_PUT_INVALID);

  // Wasm passes u32::MAX as signed i32 (-1); verify delete works for both -1 and 0xffffffff.
  assert.equal(await bridge.put(enc.encode("greeting"), enc.encode("temp"), 60), KV_PUT_OK);
  assert.equal(await bridge.put(enc.encode("greeting"), new Uint8Array(0), -1), KV_PUT_OK);
  assert.equal(await bridge.get(enc.encode("greeting")), KV_GET_MISS);

  // Provider outage returns sanitized provider error and never writes to memory.
  const canary = "KV_PROVIDER_CANARY_SECRET_77";
  const broken = {
    async get() { throw new Error(`vendor outage ${canary}`); },
    async put() { throw new Error(`vendor write ${canary}`); },
    async delete() { throw new Error(`vendor delete ${canary}`); },
  };
  const brokenBridge = createKvBridge({ kv: broken, localKv: { maxEntries: 10 } }, emit, pack);
  assert.equal(brokenBridge.localStore, undefined);
  assert.equal(await brokenBridge.put(enc.encode("k"), enc.encode("v"), 60), KV_PUT_PROVIDER_ERROR);
  assert.equal(await brokenBridge.get(enc.encode("k")), KV_GET_PROVIDER_ERROR);
  assert.equal(await brokenBridge.put(enc.encode("k"), new Uint8Array(0), 0xffffffff), KV_PUT_PROVIDER_ERROR);

  const serialized = JSON.stringify(events);
  assert.ok(!serialized.includes(canary));
  assert.ok(events.some((e) => e.kind === "kv" && e.outcome === "error" && e.error === "provider"));
});

test("explicit localKv opt-in enforces maxEntries, maxValueBytes, and TTL expiry", async () => {
  let nowMs = 1_000;
  const { pack, saved } = makeMockPack();
  const bridge = createKvBridge(
    { localKv: { maxEntries: 2, maxValueBytes: 4, clock: () => nowMs } },
    undefined,
    pack,
  );
  assert.ok(bridge.localStore instanceof Map);

  assert.equal(await bridge.put(enc.encode("a"), enc.encode("1234"), 5), KV_PUT_OK);
  assert.equal(await bridge.put(enc.encode("b"), enc.encode("ok"), 0), KV_PUT_OK);
  // Value over maxValueBytes rejected.
  assert.equal(await bridge.put(enc.encode("c"), enc.encode("12345"), 0), KV_PUT_INVALID);
  // New key when full rejected.
  assert.equal(await bridge.put(enc.encode("c"), enc.encode("x"), 0), KV_PUT_INVALID);
  // Updating existing key is allowed.
  assert.equal(await bridge.put(enc.encode("b"), enc.encode("new"), 0), KV_PUT_OK);

  const hit = await bridge.get(enc.encode("b"));
  assert.equal(dec.decode(saved[Number(hit >> 32n) - 1]), "new");

  // Expire "a" and verify capacity frees up.
  nowMs += 5_000;
  assert.equal(await bridge.get(enc.encode("a")), KV_GET_MISS);
  assert.equal(await bridge.put(enc.encode("c"), enc.encode("ok"), 0), KV_PUT_OK);
});
