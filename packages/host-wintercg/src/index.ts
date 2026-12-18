import { prepareHttpRequest, encodeHttpResponse, decodeHttpResponse, decodeOutboundHttp, executeD1, encodeQueueDispatch } from "./abi.js";
import { createTelemetry } from "./telemetry.js";
export type { TelemetryEvent, TelemetrySink } from "./telemetry.js";
import { consumeQueue, queueProducer } from "./background.js";
export { workerQueueOptions } from "./background.js";
// Railwork WinterCG JSPI host (< 130 lines): binds Contract Lock v2 host_* imports via WebAssembly.Suspending.
import type { RailworkHostOptions, RailworkQueueBatch, WinterCGSocket } from "./jspi.js";
export type { RailworkHostOptions, RailworkQueueBatch, WinterCGSocket, RailworkKVBinding, RailworkQueueBinding } from "./jspi.js";
type Exports = { memory: WebAssembly.Memory; railwork_alloc: (n: number) => number; railwork_dealloc: (p: number, n: number) => void; railwork_dispatch: (p: number, n: number) => bigint; railwork_bootstrap: () => void; railwork_set_env: (p: number, n: number) => number; railwork_dispatch_queue: (p: number, n: number) => bigint };
type Sock = { s: WinterCGSocket; r: ReadableStreamDefaultReader<Uint8Array>; w: WritableStreamDefaultWriter<Uint8Array>; q: Uint8Array };
const enc = new TextEncoder(), dec = new TextDecoder();
const susp = <T extends (...a: any[]) => any>(fn: T): T => (typeof WebAssembly.Suspending === "function" ? (new WebAssembly.Suspending(fn) as unknown as T) : fn);
const prom = <T extends (...a: any[]) => any>(fn: T): T => (typeof WebAssembly.promising === "function" ? (WebAssembly.promising(fn) as unknown as T) : fn);

import { BodyLimitError, headerPairs, limit, readBody } from "./http.js";
const MiB = 1024 * 1024;

export function fillSecureRandom(provider: Pick<Crypto, "getRandomValues">, target: Uint8Array<ArrayBuffer>): void { for (let i = 0; i < target.length; i += 65536) provider.getRandomValues(target.subarray(i, i + 65536)); }
export async function createRailworkHost(source: ArrayBuffer | Uint8Array | WebAssembly.Module, opts: RailworkHostOptions = {}) {
  const emit = createTelemetry(opts.telemetry), time = () => emit ? performance.now() : 0, bootStarted = time();
  let mem!: WebAssembly.Memory, ex!: Exports, nextFd = 1, activeRequest: AbortSignal | undefined;
  const requestLimit = limit(opts.maxRequestBodyBytes ?? opts.env?.RAILWORK_MAX_REQUEST_BODY_BYTES, "request body limit", 8 * MiB, 32 * MiB);
  const responseLimit = limit(opts.maxResponseBodyBytes ?? opts.env?.RAILWORK_MAX_RESPONSE_BODY_BYTES, "response body limit", 8 * MiB, 32 * MiB);
  const outboundLimit = limit(opts.maxOutboundBodyBytes ?? opts.env?.RAILWORK_MAX_OUTBOUND_BODY_BYTES, "outbound body limit", 8 * MiB, 32 * MiB);
  const d1ResponseLimit = limit(opts.maxD1ResponseBytes ?? opts.env?.RAILWORK_MAX_D1_RESPONSE_BYTES, "D1 response body limit", 8 * MiB, 32 * MiB);
  const outboundTimeout = limit(opts.outboundTimeoutMs ?? opts.env?.RAILWORK_OUTBOUND_TIMEOUT_MS, "outbound HTTP timeout", 30_000, 120_000);
  const socks = new Map<number, Sock>(), memKv = new Map<string, { v: Uint8Array; exp: number }>(), memQueues: Array<{ queue: string; payload: string }> = [];
  const sendQueue = queueProducer(opts, memQueues);
  const bytes = (p: number, n: number) => new Uint8Array(mem.buffer, p, n), copy = (p: number, n: number) => (n > 0 ? bytes(p, n).slice() : new Uint8Array(0));
  const pack = (b: Uint8Array): bigint => { const p = ex.railwork_alloc(b.length); if (b.length) new Uint8Array(mem.buffer, p, b.length).set(b); return (BigInt(p >>> 0) << 32n) | BigInt(b.length >>> 0); };
  const host = {
    host_crypto_op: susp(async (alg: number, kp: number, kl: number, ip: number, il: number, dp: number, dl: number): Promise<bigint> => {
      try {
        const key = copy(kp, kl), iv = copy(ip, il), data = copy(dp, dl), cs = (opts.crypto ?? globalThis.crypto).subtle;
        if (alg === 1 || alg === 2) return pack(new Uint8Array(await cs.digest(alg === 1 ? "SHA-256" : "SHA-512", data)));
        if (alg === 3) { const k = await cs.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]); return pack(new Uint8Array(await cs.sign("HMAC", k, data))); }
        if (alg === 4 || alg === 5) {
          const ivLen = new DataView(iv.buffer).getUint16(0, true), nonce = iv.subarray(2, 2 + ivLen), aad = iv.subarray(2 + ivLen), k = await cs.importKey("raw", key, "AES-GCM", false, [alg === 4 ? "encrypt" : "decrypt"]);
          const p = aad.length ? { name: "AES-GCM", iv: nonce, additionalData: aad } : { name: "AES-GCM", iv: nonce };
          return pack(new Uint8Array(await (alg === 4 ? cs.encrypt(p, k, data) : cs.decrypt(p, k, data))));
        }
        if (alg === 6) { const dv = new DataView(iv.buffer), k = await cs.importKey("raw", key, "PBKDF2", false, ["deriveBits"]); return pack(new Uint8Array(await cs.deriveBits({ name: "PBKDF2", salt: data, iterations: dv.getUint32(0, true), hash: "SHA-256" }, k, dv.getUint32(4, true) * 8))); }
        if (alg === 7) { const k = await cs.importKey("pkcs8", key, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["sign"]); return pack(new Uint8Array(await cs.sign("RSASSA-PKCS1-v1_5", k, data))); }
        if (alg === 8) { const k = await cs.importKey("spki", key, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["verify"]); return (await cs.verify("RSASSA-PKCS1-v1_5", k, iv, data)) ? pack(new Uint8Array([1])) : 0n; }
      } catch { /* ignore */ } return 0n;
    }),
    host_random_bytes: (p: number, n: number): number => { try { fillSecureRandom(opts.crypto ?? globalThis.crypto, bytes(p, n)); return 0; } catch { return -1; } },
    host_tcp_connect: susp(async (hp: number, hl: number, port: number, tls: number): Promise<number> => { try { const s = await opts.tcpConnect?.(dec.decode(copy(hp, hl)), port, tls !== 0); if (!s) return -2; const fd = nextFd++; socks.set(fd, { s, r: s.readable.getReader(), w: s.writable.getWriter(), q: new Uint8Array(0) }); return fd; } catch { return -1; } }),
    host_tcp_start_tls: susp(async (fd: number): Promise<number> => { const st = socks.get(fd); if (!st?.s.startTls) return -2; st.r.releaseLock(); st.w.releaseLock(); const ts = st.s.startTls(); st.s = ts; st.r = ts.readable.getReader(); st.w = ts.writable.getWriter(); return 0; }),
    host_tcp_write: susp(async (fd: number, p: number, n: number): Promise<number> => { const st = socks.get(fd); if (!st) return -2; const d = copy(p, n); await st.w.write(d); return d.length; }),
    host_tcp_read: susp(async (fd: number, max: number): Promise<bigint> => { const st = socks.get(fd); if (!st || max <= 0) return 0n; while (st.q.length === 0) { const { done, value } = await st.r.read(); if (done) return 0n; if (value?.length) st.q = value; } const out = st.q.subarray(0, max); st.q = st.q.subarray(out.length); return pack(out); }),
    host_tcp_close: (fd: number) => { const st = socks.get(fd); if (st) { socks.delete(fd); void Promise.resolve(st.s.close()).catch(() => {}); } },
    host_http_fetch: susp(async (rp: number, rl: number): Promise<bigint> => { try { const req = decodeOutboundHttp(copy(rp, rl)), h = new Headers(); for (const [k, v] of req.hdrs) h.append(k, v); const deadline = AbortSignal.timeout(outboundTimeout), signal = activeRequest ? AbortSignal.any([deadline, activeRequest]) : deadline; const r = await (opts.fetch ?? globalThis.fetch)(req.url, { method: req.method, headers: h, signal, body: req.method === "GET" || req.method === "HEAD" ? undefined : (req.body as BodyInit) }); return pack(encodeHttpResponse(r.status, headerPairs(r.headers), await readBody(r, outboundLimit, signal))); } catch { return 0n; } }),
    host_d1_exec: susp(async (rp: number, rl: number): Promise<bigint> => pack(await executeD1(copy(rp, rl), opts.env, emit, d1ResponseLimit))),
    host_kv_get: susp(async (kp: number, kl: number): Promise<bigint> => { const k = dec.decode(copy(kp, kl)); if (opts.kv) { const v = await opts.kv.get(k, "arrayBuffer"); return v ? pack(new Uint8Array(v)) : 0n; } const e = memKv.get(k); if (!e || (e.exp > 0 && Date.now() > e.exp)) { memKv.delete(k); return 0n; } return pack(e.v); }),
    host_kv_put: susp(async (kp: number, kl: number, vp: number, vl: number, ttl: number): Promise<number> => { const k = dec.decode(copy(kp, kl)), v = copy(vp, vl); if (opts.kv) { if (ttl === 0xffffffff) await opts.kv.delete(k); else await opts.kv.put(k, v, ttl >= 60 ? { expirationTtl: ttl } : undefined); return 0; } if (ttl === 0xffffffff) memKv.delete(k); else memKv.set(k, { v, exp: ttl > 0 ? Date.now() + ttl * 1000 : 0 }); return 0; }),
    host_queue_send: susp((qp: number, ql: number, pp: number, pl: number) => sendQueue(dec.decode(copy(qp, ql)), dec.decode(copy(pp, pl)))),
    host_fd_write: (fd: number, p: number, n: number) => { console[fd === 2 ? "error" : "log"](dec.decode(bytes(p, n)).replace(/\n$/, "")); return 0; },
    host_time_ns: () => BigInt(Date.now()) * 1000000n,
    host_proc_exit: (c: number): never => { throw new Error(`host proc_exit(${c})`); },
  };
  const wasi = new Proxy({}, { get: (_t, k) => ({ random_get: (p: number, n: number) => host.host_random_bytes(p, n), fd_write: (fd: number, iovs: number, n: number, w: number) => { const dv = new DataView(mem.buffer); let tot = 0; for (let i = 0; i < n; i++) { host.host_fd_write(fd, dv.getUint32(iovs + i * 8, true), dv.getUint32(iovs + i * 8 + 4, true)); tot += dv.getUint32(iovs + i * 8 + 4, true); } dv.setUint32(w, tot, true); return 0; }, proc_exit: host.host_proc_exit } as Record<string, (...a: any[]) => number>)[k as string] ?? (() => 52) }) as unknown as WebAssembly.ModuleImports;
  const inst = source instanceof WebAssembly.Module ? await WebAssembly.instantiate(source, { env: host, wasi_snapshot_preview1: wasi }) : (await WebAssembly.instantiate(source as BufferSource, { env: host, wasi_snapshot_preview1: wasi })).instance;
  ex = inst.exports as unknown as Exports; mem = ex.memory;
  const input = (frame: Uint8Array) => { const p = ex.railwork_alloc(frame.length); if (!p) throw new Error("Railwork allocation failed"); bytes(p, frame.length).set(frame); return p; };
  const vars = Object.entries({ ...opts.env, RAILWORK_MAX_RESPONSE_BODY_BYTES: String(responseLimit) }).filter(([k, v]) => typeof v === "string" && k.length > 0 && !/[=\0]/.test(k) && !v.includes("\0"));
  const envFrame = enc.encode(vars.map(([k, v]) => k + "\0" + v + "\0").join(""));
  if (envFrame.length) {
    const p = input(envFrame);
    try { if (ex.railwork_set_env(p, envFrame.length) !== 0) throw new Error("Railwork environment initialization failed"); }
    finally { bytes(p, envFrame.length).fill(0); ex.railwork_dealloc(p, envFrame.length); envFrame.fill(0); }
  }
  await prom(ex.railwork_bootstrap)();
  emit?.({ kind: "boot", outcome: "ok", durationMs: time() - bootStarted, wasmMemoryBytes: mem.buffer.byteLength });
  const dispatch = prom(ex.railwork_dispatch), dispatchJob = prom(ex.railwork_dispatch_queue);
  let lock: Promise<void> | undefined;
  const call = async (run: typeof dispatch, frame: Uint8Array | ReturnType<typeof prepareHttpRequest>, signal?: AbortSignal) => {
    signal?.throwIfAborted();
    const previous = lock; let release!: () => void;
    // Queued requests must own their bytes while the guest is suspended.
    if (previous && !(frame instanceof Uint8Array)) frame = frame.finish();
    const tail = lock = new Promise<void>((resolve) => { release = resolve; });
    if (previous) await previous;
    try {
      signal?.throwIfAborted(); activeRequest = signal;
      const p = ex.railwork_alloc(frame.length); if (!p) throw new Error("Railwork allocation failed");
      let packed: bigint;
      try { const target = bytes(p, frame.length); if (frame instanceof Uint8Array) target.set(frame); else frame.writeInto(target); packed = await run(p, frame.length); }
      finally { ex.railwork_dealloc(p, frame.length); }
      if (!packed) throw new Error("Railwork returned an empty frame");
      const rp = Number(packed >> 32n), rl = Number(packed & 0xffffffffn);
      try { return decodeHttpResponse(copy(rp, rl)); } finally { ex.railwork_dealloc(rp, rl); }
    } finally { activeRequest = undefined; if (lock === tail) lock = undefined; release(); }
  };
  const fetch = async (req: Request): Promise<Response> => {
    const u = new URL(req.url); let body;
    try { body = await readBody(req, requestLimit, req.signal); } catch (e) { if (e instanceof BodyLimitError) return new Response("Railwork request exceeds configured body limit", { status: 413 }); throw e; }
    const frame = prepareHttpRequest(req.method, u.pathname, u.search.slice(1), headerPairs(req.headers), body);
    const resp = await call(dispatch, frame, req.signal), rh = new Headers();
    for (const [k, v] of resp.hdrs) { if (resp.status !== 204 || (k !== "content-length" && k !== "transfer-encoding")) rh.append(k, v); }
    return new Response(req.method === "HEAD" || [204, 205, 304].includes(resp.status) ? null : resp.body as BodyInit, { status: resp.status, headers: rh });
  };
  const background = async (event: unknown) => (await call(dispatchJob, encodeQueueDispatch(event))).status === 200;
  const queue = (batch: RailworkQueueBatch) => consumeQueue(batch, (body) => background({ type: "job", body }), emit);
  const scheduled = async ({ cron, scheduledTime }: { cron: string; scheduledTime: number }) => {
    const start = time();
    try { if (!(await background({ type: "scheduled", cron, scheduled_time: scheduledTime }))) throw new Error("Railwork scheduled event failed"); }
    catch (e) { emit?.({ kind: "scheduled", outcome: "error", durationMs: time() - start, error: "runtime" }); throw e; }
    emit?.({ kind: "scheduled", outcome: "ok", durationMs: time() - start });
  };
  const observedFetch = !emit ? fetch : async (req: Request) => {
    const start = time();
    try { const r = await fetch(req); emit({ kind: "request", durationMs: time() - start, status: r.status, outcome: r.status >= 500 ? "error" : "ok" }); return r; }
    catch (e) { emit({ kind: "request", durationMs: time() - start, outcome: "error", error: req.signal.aborted ? "cancelled" : "runtime" }); throw e; }
    finally { emit({ kind: "resources", wasmMemoryBytes: mem.buffer.byteLength }); }
  };
  return { instance: inst, exports: ex, fetch: observedFetch, queue, scheduled, kv: memKv, queues: memQueues };
}
