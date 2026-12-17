import assert from "node:assert/strict";
import { resolve } from "node:path";
import { createRequire } from "node:module";
const { Miniflare } = createRequire(import.meta.url)("miniflare");

const dist = resolve(process.argv[2] ?? "dist/http-compat");
const runtime = new Miniflare({
  scriptPath: resolve(dist, "worker.js"),
  modulesRoot: dist,
  modules: true,
  modulesRules: [
    { type: "ESModule", include: ["**/*.js"] },
    { type: "CompiledWasm", include: ["**/*.wasm"] },
  ],
  bindings: { RAILWORK_MAX_REQUEST_BODY_BYTES: "8", RAILWORK_MAX_RESPONSE_BODY_BYTES: "8" },
  compatibilityDate: "2026-07-01",
});
try {
  await runtime.ready;
  const request = (path, init) => runtime.dispatchFetch("http://localhost" + path, init);
  for (const status of [204, 205, 304]) {
    const r = await request("/" + status);
    assert.equal(r.status, status);
    assert.equal(await r.text(), "");
    if (status === 204) assert.equal(r.headers.get("content-length"), null);
  }
  const head = await request("/head", { method: "HEAD" });
  assert.equal(head.status, 200);
  assert.equal(head.headers.get("content-length"), "2");
  assert.equal(await head.text(), "");
  assert.equal(await (await request("/closed")).text(), "4");
  const cookies = await request("/cookies");
  assert.equal(await cookies.text(), "ok");
  assert.deepEqual(cookies.headers.getSetCookie(), ["a=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT", "b=2"]);
  const binary = await request("/binary", { method: "POST", body: Uint8Array.of(0, 255, 1) });
  assert.deepEqual(new Uint8Array(await binary.arrayBuffer()), Uint8Array.of(0, 255, 1, 195, 161));
  const oversizedInput = await request("/binary", { method: "POST", body: "123456789" });
  assert.equal(oversizedInput.status, 413);
  const oversizedOutput = await request("/oversized");
  assert.equal(oversizedOutput.status, 502);
  console.log("workerd HTTP compatibility: statuses, cleanup, cookies, binary transport, both body limits passed");
} finally {
  await runtime.dispose();
}
