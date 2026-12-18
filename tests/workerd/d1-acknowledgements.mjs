/** Test-only provider boundary injection against the emitted worker and real local D1. */
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Miniflare } from "miniflare";

const baseline = process.argv.includes("--baseline");
const dist = resolve(process.argv.find((arg, i) => i > 1 && !arg.startsWith("--")) ?? "dist/rails-api-full");
const scratch = mkdtempSync(join(tmpdir(), "railwork-d1-ack-"));
const wrapper = `
import worker from "./worker.js";
let fault, batches;

export default {
  fetch(request, env, ctx) {
    fault = request.headers.get("x-rw-synthetic-fault");
    batches = 0;
    const db = env.DB;
    const binding = {
      prepare: db.prepare.bind(db),
      batch: async (statements) => {
        batches++;
        switch (fault) {
          case "missing-success": return statements.map(() => ({ results: [] }));
          case "string-false": return statements.map(() => ({ success: "false", results: [] }));
          case "middle-status": return [{ success: true, results: [] }, { results: [] }, { success: true, results: [] }];
          case "malformed-committed": await db.batch(statements); return statements.map(() => ({ results: [] }));
          case "lost-committed": await db.batch(statements); return [];
          case "threw-committed": await db.batch(statements); throw new Error("synthetic post-commit failure");
          case "rolled-back": return statements.map(() => ({ success: false, rolledBack: true }));
          default: return db.batch(statements);
        }
      },
    };
    return Promise.resolve(worker.fetch(request, { ...env, DB: binding }, ctx)).then((result) => {
      const response = new Response(result.body, result);
      response.headers.set("x-rw-d1-batches", String(batches));
      return response;
    });
  },
};
`;
let mf;
try {
  for (const item of ["worker.js", "railwork.wasm", "host"]) cpSync(join(dist, item), join(scratch, item), { recursive: true });
  writeFileSync(join(scratch, "fault-fixture.mjs"), wrapper);
  mf = new Miniflare({
    scriptPath: join(scratch, "fault-fixture.mjs"), modules: true, modulesRoot: scratch,
    modulesRules: [
      { type: "ESModule", include: ["**/*.js", "**/*.mjs"] },
      { type: "CompiledWasm", include: ["**/*.wasm"], fallthrough: false },
    ],
    compatibilityDate: "2026-07-01", host: "127.0.0.1", port: 0,
    d1Databases: { DB: "acknowledgement-probe" },
  });
  const invoke = (body, fault) => mf.dispatchFetch("http://127.0.0.1/__verify/enterprise/idempotency", {
    method: "POST", headers: { "content-type": "application/json", ...(fault ? { "x-rw-synthetic-fault": fault } : {}) },
    body: JSON.stringify(body),
  });
  assert.equal((await invoke({ init: true, key: "setup" })).status, 200);
  const db = await mf.getD1Database("DB");
  const rows = [];
  for (const fault of ["healthy", "missing-success", "string-false", "middle-status", "malformed-committed", "lost-committed", "threw-committed", "rolled-back"]) {
    const response = await invoke({ key: fault, payload: "synthetic" }, fault);
    const body = await response.json();
    const persisted = [];
    for (const table of ["idem_effects", "idem_outbox", "idem_receipts"]) {
      persisted.push(await db.prepare("SELECT COUNT(*) AS n FROM " + table + " WHERE idem_key = ?").bind(fault).first("n"));
    }
    const calls = Number(response.headers.get("x-rw-d1-batches"));
    const row = { fault, status: response.status, statusBody: body.status ?? body.error, replayed: body.replayed ?? null,
      phase: body.phase ?? null, code: body.code ?? null, calls, persisted };
    rows.push(row);
    assert.equal(calls, 1, fault);
    const committed = fault === "healthy" || fault.endsWith("-committed");
    assert.deepEqual(persisted, Array(3).fill(Number(committed)), fault);
    if (baseline) continue;
    assert.equal(response.status, committed ? 200 : 500, fault);
    if (committed) {
      assert.equal(body.status, "applied", fault);
      assert.equal(body.replayed, fault !== "healthy", fault);
      const receipt = await db.prepare("SELECT response_json FROM idem_receipts WHERE idem_key = ?").bind(fault).first("response_json");
      assert.deepEqual(body, { ...JSON.parse(receipt), replayed: fault !== "healthy" }, fault);
    } else {
      assert.equal(body.status, undefined, fault);
      assert.equal(body.phase, fault === "rolled-back" ? "confirmed_rollback" : "outcome_unknown", fault);
      assert.equal(body.code, fault === "rolled-back" ? "d1.confirmed_rollback.provider" : "d1.outcome_unknown.protocol", fault);
    }
  }
  console.log(JSON.stringify(rows, null, 2));
} finally {
  await mf?.dispose();
  rmSync(scratch, { recursive: true, force: true });
}
