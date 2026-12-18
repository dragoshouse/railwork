/** Matched workerd bootstrap measurement; run only after both bundles have finished building. */
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Miniflare } from "miniflare";

const [, , beforePath, afterPath] = process.argv;
if (!beforePath || !afterPath) throw Error("usage: node tests/workerd/d1-cold-paired.mjs BEFORE_DIST AFTER_DIST");
const wrapper = `
import { createRailworkHost } from "./host/index.js";
import { createHttpVmLanes } from "./host/http-vms.js";
import wasm from "./railwork.wasm";
let lanes, start, firstMs;
export default {
  async fetch(request, env) {
    if (!lanes) {
      start = performance.now();
      lanes = createHttpVmLanes(async () => {
        const host = await createRailworkHost(wasm, { env });
        firstMs ??= performance.now() - start;
        return host;
      }, Number(env.TEST_LANES));
    }
    const result = await lanes.http((host) => host.fetch(request), request.signal);
    const headers = new Headers(result.headers);
    headers.set("x-rw-cold-ms", String(firstMs));
    return new Response(result.body, { status: result.status, headers });
  },
};
`;
const root = mkdtempSync(join(tmpdir(), "railwork-cold-paired-"));
try {
  for (const [name, source] of [["before", beforePath], ["after", afterPath]]) {
    for (const file of ["host", "railwork.wasm"]) cpSync(join(resolve(source), file), join(root, name, file), { recursive: true });
    writeFileSync(join(root, name, "cold.mjs"), wrapper);
  }
  async function trio(name, vms) {
    const dir = join(root, name);
    const samples = [];
    for (let i = 0; i < 3; i++) {
      const mf = new Miniflare({
        scriptPath: join(dir, "cold.mjs"), modules: true, modulesRoot: dir,
        modulesRules: [
          { type: "ESModule", include: ["**/*.mjs", "**/*.js"] },
          { type: "CompiledWasm", include: ["**/*.wasm"], fallthrough: false },
        ],
        bindings: { TEST_LANES: String(vms) }, compatibilityDate: "2026-07-01", host: "127.0.0.1", port: 0,
      });
      try {
        const response = await mf.dispatchFetch("http://127.0.0.1/health");
        assert.equal(response.status, 200);
        await response.arrayBuffer();
        const raw = response.headers.get("x-rw-cold-ms");
        assert.ok(raw !== null);
        const sample = Number(raw);
        assert.ok(Number.isFinite(sample) && sample >= 0);
        samples.push(sample);
      } finally {
        await mf.dispose();
      }
    }
    const median = [...samples].sort((a, b) => a - b)[1];
    return { name, vms, samples, median, budgetMet: median < 25 };
  }
  const runs = [];
  for (let trial = 1; trial <= 3; trial++) {
    for (const vms of trial === 2 ? [2, 1] : [1, 2]) {
      for (const name of trial === 2 ? ["after", "before"] : ["before", "after"]) {
        const result = { trial, ...await trio(name, vms) };
        runs.push(result);
        console.log(JSON.stringify(result));
      }
    }
  }
  if (runs.some((run) => !run.budgetMet)) process.exitCode = 1;
} finally {
  rmSync(root, { recursive: true, force: true });
}
