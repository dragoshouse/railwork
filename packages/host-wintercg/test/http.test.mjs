import assert from "node:assert/strict";
import test from "node:test";
import { createRailworkHost } from "../dist/index.js";
import { decodeOutboundHttp, decodeHttpResponse, encodeHttpRequest, encodeHttpResponse } from "../dist/abi.js";

async function fixture(t, dispatch, opts = {}) {
  const memory = new WebAssembly.Memory({ initial: 2 });
  let at = 1024, imports;
  const live = new Map();
  const bytes = () => new Uint8Array(memory.buffer);
  const alloc = (len) => { const p = at; at += Math.max(len, 1); live.set(p, len); return p; };
  const pack = (body) => {
    const p = alloc(body.length);
    bytes().set(body, p);
    return (BigInt(p) << 32n) | BigInt(body.length);
  };
  const exports = {
    memory,
    railwork_alloc: alloc,
    railwork_dealloc: (p, len) => { assert.equal(live.get(p), len); live.delete(p); },
    railwork_bootstrap: () => {},
    railwork_set_env: () => 0,
    railwork_dispatch_queue: () => 0n,
    railwork_dispatch: async (p, len) => pack(await dispatch(decodeOutboundHttp(bytes().slice(p, p + len)), {
      outbound: async () => {
        const data = encodeHttpRequest("GET", "https://example.test", "", [], new Uint8Array());
        const ptr = alloc(data.length);
        bytes().set(data, ptr);
        try {
          const result = await imports.host_http_fetch(ptr, data.length);
          if (!result) return null;
          const offset = Number(result >> 32n), size = Number(result & 0xffffffffn);
          const decoded = decodeHttpResponse(bytes().slice(offset, offset + size));
          exports.railwork_dealloc(offset, size);
          return decoded;
        } finally { exports.railwork_dealloc(ptr, data.length); }
      },
    })),
  };
  t.mock.method(WebAssembly, "instantiate", async (_input, i) => { imports = i.env; return { instance: { exports } }; });
  if (WebAssembly.promising) t.mock.method(WebAssembly, "promising", (fn) => fn);
  if (WebAssembly.Suspending) t.mock.method(WebAssembly, "Suspending", function (fn) { return fn; });
  const host = await createRailworkHost(new Uint8Array(), opts);
  return { ...host, live };
}

test("a null Fetch body is used for HEAD and bodyless status codes", async (t) => {
  const { fetch, live } = await fixture(t, ({ url }) => encodeHttpResponse(Number(url.slice(1)), [], Uint8Array.of(1)));
  for (const status of [204, 205, 304]) {
    const r = await fetch(new Request("https://example.test/" + status));
    assert.equal(r.status, status);
    assert.equal(r.body, null);
  }
  assert.equal((await fetch(new Request("https://example.test/200", { method: "HEAD" }))).body, null);
  assert.equal(live.size, 0);
});

test("binary request and response bytes and Set-Cookie fields stay distinct", async (t) => {
  const cookies = ["x=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT", "y=2"];
  const { fetch, live } = await fixture(t, ({body}) => encodeHttpResponse(200, cookies.map((c) => ["set-cookie", c]), body));
  const bytes = Uint8Array.of(0, 255, 128);
  const response = await fetch(new Request("https://example.test/", { method: "POST", body: bytes }));
  assert.deepEqual(new Uint8Array(await response.arrayBuffer()), bytes);
  assert.deepEqual(response.headers.getSetCookie(), cookies);
  assert.equal(live.size, 0);
});

test("an oversized streamed upload stops reading with 413 before dispatch", async (t) => {
  let cancelled = false, dispatched = false;
  const { fetch, live } = await fixture(t, () => { dispatched = true; return encodeHttpResponse(200, [], new Uint8Array()); }, {
    maxRequestBodyBytes: 3,
  });
  const body = new ReadableStream({
    start(c) { c.enqueue(Uint8Array.of(1, 2, 3, 4)); },
    cancel() { cancelled = true; },
  });
  const request = new Request("https://example.test/", { method: "POST", body, duplex: "half" });
  const response = await Promise.race([fetch(request), new Promise((_, reject) => {
    const timer = setTimeout(() => reject(new Error("unbounded read did not stop")), 300);
    void timer;
  })]);
  assert.equal(response.status, 413);
  assert.ok(cancelled);
  assert.ok(!dispatched);
  assert.equal(live.size, 0);
});

test("queued abort skips dispatch without releasing the running isolate early", async (t) => {
  let release, started;
  const startedSignal = new Promise((r) => { started = r; });
  const hold = new Promise((r) => { release = r; });
  const visited = [];
  const { fetch, live } = await fixture(t, async ({ url }) => {
    visited.push(url);
    if (url === "/first") { started(); await hold; }
    return encodeHttpResponse(200, [], new Uint8Array());
  });
  const first = fetch(new Request("https://example.test/first"));
  await startedSignal;
  const controller = new AbortController();
  const second = fetch(new Request("https://example.test/second", { signal: controller.signal }));
  const rejected = assert.rejects(second, { name: "AbortError" });
  controller.abort();
  const third = fetch(new Request("https://example.test/third"));
  await Promise.resolve();
  assert.deepEqual(visited, ["/first"]);
  release();
  await Promise.all([first, rejected, third]);
  assert.deepEqual(visited, ["/first", "/third"]);
  assert.equal(live.size, 0);
});

test("outbound fetch preserves individual cookie fields and rejects oversized data", async (t) => {
  let mode = "small";
  const { fetch, live } = await fixture(t, async (_request, { outbound }) => {
    const response = await outbound();
    if (mode === "small") assert.deepEqual(response.hdrs.filter(([key]) => key === "set-cookie"), [["set-cookie", "a=1"], ["set-cookie", "b=2"]]);
    if (mode === "big") assert.equal(response, null);
    return encodeHttpResponse(200, [], new Uint8Array());
  }, { maxOutboundBodyBytes: 3, fetch: async () => new Response(mode === "small" ? "ok" : "too large", {
    headers: [["set-cookie", "a=1"], ["set-cookie", "b=2"]],
  }) });
  await fetch(new Request("https://example.test/"));
  mode = "big";
  await fetch(new Request("https://example.test/"));
  assert.equal(live.size, 0);
});

test("outbound deadline aborts fetch and lets subsequent requests finish", async (t) => {
  let sawAbort = false;
  const { fetch, live } = await fixture(t, async ({ url }, { outbound }) => {
    if (url === "/slow") assert.equal(await outbound(), null);
    return encodeHttpResponse(200, [], new Uint8Array());
  }, { outboundTimeoutMs: 5, fetch: async (_url, { signal }) => new Promise((_, reject) => {
    const failsafe = setTimeout(() => reject(new Error("no abort signal")), 500);
    signal.addEventListener("abort", () => {
      sawAbort = true;
      clearTimeout(failsafe);
      reject(signal.reason);
    }, { once: true });
  }) });
  const slow = fetch(new Request("https://example.test/slow"));
  const next = fetch(new Request("https://example.test/next"));
  assert.deepEqual((await Promise.all([slow, next])).map((r) => r.status), [200, 200]);
  assert.ok(sawAbort);
  assert.equal(live.size, 0);
});

test("streamed bodies with many tiny chunks keep the exact bytes", async (t) => {
  const { fetch, live } = await fixture(t, ({ body }) => encodeHttpResponse(200, [], body), { maxRequestBodyBytes: 1024 });
  let i = 0;
  const body = new ReadableStream({ pull(c) {
    if (i === 1024) c.close();
    else c.enqueue(Uint8Array.of(i++ % 251));
  } });
  const actual = await fetch(new Request("https://example.test/", { method: "POST", body, duplex: "half" }));
  assert.deepEqual(new Uint8Array(await actual.arrayBuffer()), Uint8Array.from({ length: 1024 }, (_, j) => j % 251));
  assert.equal(live.size, 0);
});

test("a queued body is captured before the active dispatch releases the VM", async (t) => {
  let release, started;
  const hold = new Promise((r) => { release = r; });
  const ready = new Promise((r) => { started = r; });
  const { fetch, live } = await fixture(t, async ({ url, body }) => {
    if (url === "/first") { started(); await hold; }
    return encodeHttpResponse(200, [], body);
  });
  const first = fetch(new Request("https://example.test/first"));
  await ready;
  const chunk = Uint8Array.of(0, 255, 42);
  const stream = new ReadableStream({ start(c) { c.enqueue(chunk); c.close(); } });
  const queued = fetch(new Request("https://example.test/second", { method: "POST", body: stream, duplex: "half" }));
  await new Promise((r) => setImmediate(r));
  chunk.fill(7);
  release();
  const [, response] = await Promise.all([first, queued]);
  assert.deepEqual(new Uint8Array(await response.arrayBuffer()), Uint8Array.of(0, 255, 42));
  assert.equal(live.size, 0);
});
