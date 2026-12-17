#!/usr/bin/env node
// Fixture-only Workerd benchmark. The /__verify/d1 route takes raw SQL;
// this harness uses an ephemeral local DB and must not be deployed.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { setTimeout } from "node:timers/promises";
import { parseArgs } from "node:util";
import { fileURLToPath, pathToFileURL } from "node:url";
const { Miniflare } = createRequire(import.meta.url)("miniflare");

const { values } = parseArgs({ options: {
  dist: { type: "string", default: fileURLToPath(new URL("../../dist/rails-api-full", import.meta.url)) },
  rounds: { type: "string", default: "30" },
  width: { type: "string", default: "6" },
  delay: { type: "string", default: "100" },
  vms: { type: "string", default: "1" },
} });
const boundedInt = (name, min, max) => {
  const n = Number(values[name]);
  assert.ok(Number.isInteger(n) && n >= min && n <= max, `--${name} must be ${min}–${max}`);
  return n;
};
const rounds = boundedInt("rounds", 1, 1000);
const width = boundedInt("width", 1, 32);
const delay = boundedInt("delay", 25, 2000);
const vms = boundedInt("vms", 1, 2);
const dist = resolve(values.dist);
const fromDist = (file) => pathToFileURL(resolve(dist, file)).href;
const { D1ExecRequestFrame: Q, D1Statement: S, D1Cell: C } =
  await import(fromDist("host/abi_generated.js"));
const { encodeD1Response } = await import(fromDist("host/abi.js"));
const uint = (size, n) => { const b = Buffer.alloc(size); b.writeUIntLE(n, 0, size); return b; };
const text = (size, value) => {
  const content = Buffer.from(value);
  return [uint(size, content.length), content];
};
const d1Request = (sql, mode, id) => Buffer.concat([
  ...text(Q.binding, "DB"), uint(Q.mode, mode), uint(Q.statements, 1),
  ...text(S.sql, sql), uint(S.params, id === undefined ? 0 : 1),
  ...(id === undefined ? [] : [uint(C.tag, 3), ...text(C.payload, id)]),
]);

const wasm = readFileSync(resolve(dist, "railwork.wasm"));
const harness = `
import { createRailworkHost } from "./host/index.js";
import wasm from "./railwork.wasm";
import { createHttpVmLanes } from "./host/http-vms.js";

let boot;
let pool;
const guests = [];
let active = 0;
let peakRequests = 0;
let activeD1 = 0;
let peakD1 = 0;
let slowActive = false;

function instrument(db) {
  return {
    prepare(sql) {
      const statement = db.prepare(sql);
      return { bind(...params) {
        const bound = statement.bind(...params);
        return {
          run() { return bound.run(); },
          async all() {
            const slow = sql.includes("/* benchmark-slow */");
            peakD1 = Math.max(peakD1, ++activeD1);
            try {
              if (slow) {
                slowActive = true;
                await scheduler.wait(${delay});
              }
              return await bound.all();
            } finally {
              activeD1--;
              if (slow) slowActive = false;
            }
          },
        };
      } };
    },
  };
}

export default {
  async fetch(request, env) {
    boot ??= crypto.randomUUID();
    if (new URL(request.url).pathname === "/__bench/meta") {
      return Response.json({ boot, slowActive, peakRequests, peakD1, guests: guests.length, wasmLinearBytes: guests.reduce((n, h) => n + h.exports.memory.buffer.byteLength, 0) });
    }
    pool ??= createHttpVmLanes(async () => {
      const guest = await createRailworkHost(wasm, { env: { ...env, DB: instrument(env.DB) } });
      guests.push(guest);
      return guest;
    }, ${vms});
    peakRequests = Math.max(peakRequests, ++active);
    const queuedBehindSlow = slowActive;
    try {
      const isSlow = request.headers.get("x-bench-slow") === "1";
      const response = await (isSlow ? pool.primary : pool.http)((guest) => guest.fetch(request), request.signal);
      const headers = new Headers(response.headers);
      headers.set("x-bench-boot", boot);
      headers.set("x-bench-behind-slow", queuedBehindSlow ? "yes" : "no");
      return new Response(response.body, { status: response.status, headers });
    } finally {
      active--;
    }
  },
};`;

let runtimeStderr = "";
const mf = new Miniflare({
  handleRuntimeStdio: (_stdout, stderr) => stderr.on("data", (data) => { runtimeStderr += data; }),
  compatibilityDate: "2026-07-01",
  host: "127.0.0.1",
  port: 0,
  modulesRoot: dist,
  modules: [
    { type: "ESModule", path: resolve(dist, "bench.js"), contents: harness },
    ...readdirSync(resolve(dist, "host")).filter((name) => name.endsWith(".js")).map((name) => ({
      type: "ESModule", path: resolve(dist, "host", name),
    })),
    { type: "CompiledWasm", path: resolve(dist, "railwork.wasm"), contents: wasm },
  ],
  d1Databases: { DB: "railwork-benchmark" },
});

try {
  const base = await mf.ready;
  const meta = () => fetch(new URL("/__bench/meta", base), { signal: AbortSignal.timeout(5000) })
    .then((r) => r.json());
  const boot = (await meta()).boot;
  const check = async (path, method, body, slow = false) => {
    const start = performance.now();
    const r = await fetch(new URL(path, base), { method, body, headers: slow ? { "x-bench-slow": "1" } : undefined, signal: AbortSignal.timeout(15000) });
    const payload = Buffer.from(await r.arrayBuffer());
    const ms = performance.now() - start;
    assert.equal(r.status, 200, `${path}: ${payload.toString()}`);
    assert.equal(r.headers.get("x-bench-boot"), boot, "different isolate served a request");
    return { payload, ms, queued: r.headers.get("x-bench-behind-slow") === "yes" };
  };
  const health = async () => {
    const result = await check("/health");
    assert.equal(JSON.parse(result.payload).status, "ok");
    return result;
  };
  const rows = Array.from({ length: rounds * (width * 2 + 1) }, (_, i) => `bench-${i}`);
  const db = await mf.getD1Database("DB");
  await db.exec("CREATE TABLE benchmark (id TEXT PRIMARY KEY)");
  for (let i = 0; i < rows.length; i += 100) {
    await db.batch(rows.slice(i, i + 100).map((id) =>
      db.prepare("INSERT INTO benchmark VALUES (?)").bind(id)));
  }
  const select = "SELECT id AS payload FROM benchmark WHERE id = ?";
  const d1 = async (id, slow = false) => {
    const result = await check("/__verify/d1", "POST", d1Request(
      slow ? select + " /* benchmark-slow */" : select, 1, id), slow);
    assert.deepEqual(result.payload, Buffer.from(encodeD1Response([{ payload: id }], 0, rows.length)));
    return result;
  };
  const samples = {
    baselineHealth: [], baselineD1: [], mixedHealth: [], mixedD1: [], slowD1: [],
  };
  for (let i = 0; i < 20; i++) {
    await health();
    await d1(rows[0]);
  }
  for (let i = 0; i < 5; i++) await Promise.all([health(), d1(rows[0]), d1(rows[1])]);
  const burst = (first, healthGroup, d1Group) => Promise.all(
    Array.from({ length: width }, (_, i) => [
      health().then((sample) => samples[healthGroup].push(sample)),
      d1(rows[first + i]).then((sample) => samples[d1Group].push(sample)),
    ]).flat(),
  );
  for (let i = 0; i < rounds; i++) {
    const first = i * (width * 2 + 1);
    await burst(first, "baselineHealth", "baselineD1");
    const slow = d1(rows[first + width * 2], true);
    const deadline = performance.now() + 5000;
    await Promise.all([slow.then((sample) => samples.slowD1.push(sample)), (async () => {
      while (!(await meta()).slowActive) {
        assert.ok(performance.now() < deadline, "could not observe suspended D1 request");
        await setTimeout(1);
      }
      await burst(first + width, "mixedHealth", "mixedD1");
    })()]);
  }

  const last = await meta();
  assert.equal(last.boot, boot);
  assert.ok(last.peakRequests > 1, "the HTTP requests never overlapped");
  assert.equal(last.peakD1, vms, "expected concurrent D1 calls on independent Ruby VMs only");
  assert.equal(last.guests, vms);
  assert.doesNotMatch(runtimeStderr, /promise was resolved or rejected from a different request context|Cannot perform I\/O on behalf of a different request/i);
  const require = createRequire(import.meta.url);
  const miniflareRequire = createRequire(require.resolve("miniflare"));
  console.log(JSON.stringify({
    mode: "local workerd, warmed, closed-loop bursts on a single isolate",
    node: process.version,
    workerd: miniflareRequire("workerd/package.json").version,
    wasmSha256: createHash("sha256").update(wasm).digest("hex"),
    vms, wasmLinearMiB: last.wasmLinearBytes / (1024 * 1024),
    rounds, followersPerBurst: width * 2, injectedD1DelayMs: delay,
    peakOverlappingHttpRequests: last.peakRequests, peakOverlappingD1Calls: last.peakD1,
    measuredSuccessfulResponses: Object.values(samples).reduce((n, xs) => n + xs.length, 0),
    cohorts: Object.fromEntries(Object.entries(samples).map(([name, batch]) => {
      const sorted = batch.map((s) => s.ms).sort((a, b) => a - b);
      const quantile = (p) => Number(sorted[Math.ceil(p * sorted.length) - 1].toFixed(2));
      const arrivedDuringSlowD1 = batch.filter((s) => s.queued).length;
      if (name.startsWith("mixed")) assert.ok(arrivedDuringSlowD1, "no followers arrived during slow D1");
      return [name, { samples: batch.length, arrivedDuringSlowD1, p50Ms: quantile(.5), p95Ms: quantile(.95), p99Ms: quantile(.99) }];
    })),
  }, null, 2));
} finally {
  await mf.dispose();
}
