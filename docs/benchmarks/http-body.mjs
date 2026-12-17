import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { performance } from "node:perf_hooks";

const [baselinePath, candidatePath, mode] = process.argv.slice(2);
if (!candidatePath || (mode && mode !== "--discard")) throw new Error("Usage: node http-body.mjs BASELINE_DIST CANDIDATE_DIST [--discard]");
const discard = mode === "--discard";
const route = discard ? "/benchmark-ignore-body" : "/echo";
const require = createRequire(import.meta.url);
const { Miniflare } = require("miniflare");
const workerd = createRequire(require.resolve("miniflare"))("workerd/package.json").version;
const dirs = [baselinePath, candidatePath].map((p) => resolve(p));
const sha = (dir) => createHash("sha256").update(readFileSync(join(dir, "railwork.wasm"))).digest("hex");
assert.equal(sha(dirs[0]), sha(dirs[1]), "A/B requires identical Wasm");
assert.deepEqual(dirs.map((d) => readFileSync(join(d, "worker.js"), "utf8")), Array(2).fill(readFileSync(join(dirs[0], "worker.js"), "utf8")), "A/B requires identical worker wrapper");
const instances = dirs.map((dir) => new Miniflare({
  modules: true, modulesRoot: dir, scriptPath: join(dir, "worker.js"),
  modulesRules: [{ type: "ESModule", include: ["**/*.js"] }, { type: "CompiledWasm", include: ["**/*.wasm"] }],
  compatibilityDate: "2026-07-01", host: "127.0.0.1", port: 0,
}));
function stats(samples) {
  const sorted = samples.sort((a, b) => a - b);
  const p = (q) => Number(sorted[Math.ceil(q * sorted.length) - 1].toFixed(2));
  return { count: sorted.length, p50Ms: p(.5), p95Ms: p(.95), p99Ms: p(.99) };
}
const results = {};
try {
  await Promise.all(instances.map((mf) => mf.ready));
  for (const size of [1024, 256 * 1024, 2 * 1024 * 1024]) {
    const body = Buffer.alloc(size);
    for (let i = 0; i < size; i++) body[i] = 32 + (i % 95);
    const samples = [[], []];
    for (let i = -20; i < 160; i++) {
      for (const j of i % 4 === 0 || i % 4 === 3 ? [0, 1] : [1, 0]) {
        const t = performance.now();
        const response = await instances[j].dispatchFetch("http://127.0.0.1" + route, { method: "POST", body });
        const received = Buffer.from(await response.arrayBuffer());
        const ms = performance.now() - t;
        if (discard) {
          assert.equal(response.status, 404);
          assert.equal(JSON.parse(received.toString()).path, route);
        } else {
          assert.equal(response.status, 200);
          assert.equal(response.headers.get("x-railwork-echo-length"), String(size));
          assert.equal(Buffer.compare(received, body), 0);
        }
        if (i >= 0) samples[j].push(ms);
      }
    }
    results[size] = { baseline: stats(samples[0]), candidate: stats(samples[1]) };
  }
} finally { await Promise.all(instances.map((mf) => mf.dispose())); }
console.log(JSON.stringify({ scope: "Warm, sequential local workerd HTTP, alternating order; response read in full", route, node: process.version, workerd, wasmSha256: sha(dirs[0]), results }, null, 2));
