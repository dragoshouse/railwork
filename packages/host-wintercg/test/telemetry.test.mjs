import assert from "node:assert/strict";
import test from "node:test";
import { createTelemetry } from "../dist/telemetry.js";

test("a disabled sink skips event allocation with optional chaining", () => {
  const emit = createTelemetry();
  assert.equal(emit, undefined);
  let allocated = false;
  emit?.((allocated = true));
  assert.equal(allocated, false);
});

test("the allowlist drops arbitrary application fields, invalid counts and error strings", () => {
  const received = [];
  const emit = createTelemetry((event) => received.push(event));
  const poison = { sql: "SELECT secret FROM private", params: ["sensitive"], path: "/private", body: "data", token: "credential", message: "private" };
  emit({ ...poison, kind: "d1", outcome: "error", error: "private error detail", durationMs: 2.25, rowsRead: 0, rowsWritten: -1, statements: 3 });
  emit({ ...poison, kind: "request", outcome: "ok", error: "database", durationMs: 1, status: 201 });
  emit({ ...poison, kind: "queue", outcome: "error", error: "runtime", durationMs: 1.5, acknowledged: 2, retried: 0 });
  emit({ ...poison, kind: "scheduled", outcome: "ok", durationMs: NaN });
  emit({ ...poison, kind: "boot", outcome: "ok", durationMs: 3, wasmMemoryBytes: 65536 });
  emit({ ...poison, kind: "resources", wasmMemoryBytes: 65536 });
  emit({ kind: "resources", wasmMemoryBytes: Infinity });
  emit({ kind: "private event" });
  assert.deepEqual(received, [
    { kind: "d1", outcome: "error", error: "unknown", durationMs: 2.25, rowsRead: 0, rowsWritten: undefined, statements: 3 },
    { kind: "request", outcome: "ok", durationMs: 1, status: 201 },
    { kind: "queue", outcome: "error", error: "runtime", durationMs: 1.5, acknowledged: 2, retried: 0 },
    { kind: "scheduled", outcome: "ok", durationMs: 0 },
    { kind: "boot", outcome: "ok", durationMs: 3, wasmMemoryBytes: 65536 },
    { kind: "resources", wasmMemoryBytes: 65536 },
  ]);
  assert.ok(received.every(Object.isFrozen));
});

test("a failing sink neither throws nor produces an unhandled rejection", async () => {
  const record = { kind: "scheduled", outcome: "ok", durationMs: 0 };
  assert.doesNotThrow(() => createTelemetry(() => { throw Error("sync"); })(record));
  assert.doesNotThrow(() => createTelemetry(() => Promise.reject(Error("async")))(record));
  await new Promise((resolve) => setImmediate(resolve));
});
