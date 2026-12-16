#!/usr/bin/env node
/**
 * Railwork cold-start benchmark.
 *
 * Measures, using the WinterCG host under Node (same instantiate path as
 * workerd):
 *   1. Cold start: `createRailworkHost` (compile + instantiate + bootstrap)
 *      per fresh isolate, N times.
 *   2. Warm dispatch: `fetch()` latency distribution over the warm isolate.
 *
 * Usage:
 *   node examples/v8-hello-rack/benchmark.mjs [--wasm <path>] [--runs N] [--reqs N]
 *
 * Env:
 *   RAILWORK_WASM   path to dist/railwork.wasm (default: ../../dist/railwork.wasm)
 *
 * For a workerd-native measurement, serve dist/worker.mjs with
 * `workerd serve` / `wrangler dev` and point a standard HTTP benchmark
 * (oha, wrk, autocannon) at it; the numbers to compare are the
 * time-to-first-response after process start (Wizer snapshot restore).
 */

import { readFileSync, existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { performance } from "node:perf_hooks";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..", "..");

function parseArgs(argv) {
  const opts = {
    wasm: process.env.RAILWORK_WASM || resolve(repoRoot, "dist", "railwork.wasm"),
    runs: 20,
    reqs: 200,
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--wasm") opts.wasm = resolve(argv[++i]);
    else if (arg === "--runs") opts.runs = Number(argv[++i]);
    else if (arg === "--reqs") opts.reqs = Number(argv[++i]);
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: benchmark.mjs [--wasm <path>] [--runs N] [--reqs N]");
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return opts;
}

function percentile(sorted, p) {
  if (sorted.length === 0) return NaN;
  const index = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[index];
}

function summarize(label, samplesMs) {
  const sorted = [...samplesMs].sort((a, b) => a - b);
  const mean = samplesMs.reduce((sum, v) => sum + v, 0) / samplesMs.length;
  console.log(
    `${label}: n=${sorted.length} mean=${mean.toFixed(3)}ms ` +
      `p50=${percentile(sorted, 50).toFixed(3)}ms ` +
      `p90=${percentile(sorted, 90).toFixed(3)}ms ` +
      `p99=${percentile(sorted, 99).toFixed(3)}ms ` +
      `min=${sorted[0].toFixed(3)}ms max=${sorted[sorted.length - 1].toFixed(3)}ms`,
  );
  return { mean, p50: percentile(sorted, 50), p99: percentile(sorted, 99) };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (!existsSync(opts.wasm)) {
    console.error(
      `railwork wasm not found at ${opts.wasm}\n` +
        "Build it first:\n" +
        "  pnpm install\n" +
        "  pnpm --filter @railwork/host-wintercg run build\n" +
        "  pnpm --filter @railwork/cli run build -- --app examples/v8-hello-rack\n" +
        "or pass --wasm <path>.",
    );
    process.exit(1);
  }

  const hostModuleUrl = pathToFileURL(resolve(repoRoot, "packages", "host-wintercg", "dist", "index.js"));
  if (!existsSync(hostModuleUrl)) {
    console.error(
      `WinterCG host not built at ${hostModuleUrl.pathname}\n` +
        "Run: pnpm --filter @railwork/host-wintercg run build",
    );
    process.exit(1);
  }
  const { createRailworkHost } = await import(hostModuleUrl.href);
  const wasmBytes = readFileSync(opts.wasm);
  console.log(`railwork benchmark: ${opts.wasm} (${(wasmBytes.length / 1024 / 1024).toFixed(2)} MiB)`);

  // 1. Cold start: fresh instantiation per run.
  const coldSamples = [];
  let warmHost = null;
  for (let i = 0; i < opts.runs; i++) {
    const start = performance.now();
    const host = await createRailworkHost(wasmBytes);
    const elapsed = performance.now() - start;
    coldSamples.push(elapsed);
    if (i === 0) warmHost = host;
  }
  const cold = summarize("cold start (instantiate+bootstrap)", coldSamples);

  // 2. Smoke check the warm isolate.
  const smoke = await warmHost.fetch(new Request("http://railwork.test/"));
  const smokeBody = await smoke.text();
  console.log(`smoke GET / -> ${smoke.status} ${JSON.stringify(smokeBody.trim())}`);
  if (smoke.status !== 200) {
    console.error("benchmark aborted: smoke request did not return 200");
    process.exit(1);
  }

  // 3. Warm dispatch latency.
  const warmSamples = [];
  for (let i = 0; i < opts.reqs; i++) {
    const start = performance.now();
    const response = await warmHost.fetch(
      new Request("http://railwork.test/echo", {
        method: "POST",
        headers: { "content-type": "text/plain" },
        body: "benchmark-payload",
      }),
    );
    await response.arrayBuffer();
    warmSamples.push(performance.now() - start);
  }
  const warm = summarize("warm dispatch POST /echo", warmSamples);

  console.log("");
  console.log(`summary: cold p50=${cold.p50.toFixed(3)}ms, warm p50=${warm.p50.toFixed(3)}ms, warm p99=${warm.p99.toFixed(3)}ms`);
  console.log("target envelope: cold < 10ms (Wizer snapshot), binary < 64 MiB.");
}

main().catch((error) => {
  console.error(`benchmark failed: ${error?.stack || error}`);
  process.exit(1);
});
