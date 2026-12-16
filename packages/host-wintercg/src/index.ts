// Railwork WinterCG JSPI host (< 130 lines): binds Contract Lock v2 host_* imports via WebAssembly.Suspending.
import type { RailworkHostOptions, RailworkQueueBatch, WinterCGSocket } from "./jspi.js";
export type { RailworkHostOptions, RailworkQueueBatch, WinterCGSocket, RailworkKVBinding, RailworkQueueBinding } from "./jspi.js";
type Exports = { memory: WebAssembly.Memory; railwork_alloc: (n: number) => number; railwork_dealloc: (p: number, n: number) => void; railwork_dispatch: (p: number, n: number) => bigint; railwork_bootstrap: () => void; railwork_set_env: (p: number, n: number) => number; railwork_dispatch_queue: (p: number, n: number) => bigint };
type Sock = { s: WinterCGSocket; r: ReadableStreamDefaultReader<Uint8Array>; w: WritableStreamDefaultWriter<Uint8Array>; q: Uint8Array };
const enc = new TextEncoder(), dec = new TextDecoder();
const susp = <T extends (...a: any[]) => any>(fn: T): T => (typeof WebAssembly.Suspending === "function" ? (new WebAssembly.Suspending(fn) as unknown as T) : fn);
const prom = <T extends (...a: any[]) => any>(fn: T): T => (typeof WebAssembly.promising === "function" ? (WebAssembly.promising(fn) as unknown as T) : fn);

export async function createRailworkHost(source: ArrayBuffer | Uint8Array | WebAssembly.Module, opts: RailworkHostOptions = {}) {
  let mem!: WebAssembly.Memory, ex!: Exports, nextFd = 1;
  const socks = new Map<number, Sock>(), memKv = new Map<string, { v: Uint8Array; exp: number }>(), memQueues: Array<{ queue: string; payload: string }> = [];
  const bytes = (p: number, n: number) => new Uint8Array(mem.buffer, p, n), copy = (p: number, n: number) => (n > 0 ? bytes(p, n).slice() : new Uint8Array(0));
  const pack = (b: Uint8Array): bigint => { const p = ex.railwork_alloc(b.length); if (b.length) new Uint8Array(mem.buffer, p, b.length).set(b); return (BigInt(p >>> 0) << 32n) | BigInt(b.length >>> 0); };
  const encFrame = (head: Uint8Array, hdrs: Array<[string, string]>, body: Uint8Array): Uint8Array => {
    const hb = hdrs.map(([k, v]) => [enc.encode(k.toLowerCase()), enc.encode(v)] as const);
    const out = new Uint8Array(head.length + 2 + hb.reduce((a, [k, v]) => a + 4 + k.length + v.length, 0) + 4 + body.length), dv = new DataView(out.buffer);
    out.set(head, 0); let o = head.length; const put = (b: Uint8Array) => { out.set(b, o); o += b.length; }, u16 = (v: number) => { dv.setUint16(o, v, true); o += 2; };
    u16(hb.length); for (const [k, v] of hb) { u16(k.length); put(k); u16(v.length); put(v); } dv.setUint32(o, body.length, true); o += 4; put(body); return out;
  };
  const encReq = (m: string, path: string, q: string, hdrs: Array<[string, string]>, body: Uint8Array) => {
    const mb = enc.encode(m), pb = enc.encode(path), qb = enc.encode(q), head = new Uint8Array(5 + mb.length + pb.length + qb.length), dv = new DataView(head.buffer);
    let o = 0; dv.setUint8(o++, mb.length); head.set(mb, o); o += mb.length; dv.setUint16(o, pb.length, true); head.set(pb, o + 2); o += 2 + pb.length; dv.setUint16(o, qb.length, true); head.set(qb, o + 2); return encFrame(head, hdrs, body);
  };
  const decFrame = (buf: Uint8Array, isReq: boolean) => {
    const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength); let o = 0;
    const u16 = () => { const v = dv.getUint16(o, true); o += 2; return v; }, str = (n: number) => { const s = dec.decode(buf.subarray(o, o + n)); o += n; return s; };
    const status = isReq ? 0 : u16(), method = isReq ? str(dv.getUint8(o++)) : "", url = isReq ? str(u16()) : ""; if (isReq) str(u16());
    const hc = u16(), hdrs: Array<[string, string]> = []; for (let i = 0; i < hc; i++) hdrs.push([str(u16()), str(u16())]);
    const bl = dv.getUint32(o, true); o += 4; return { status, method, url, hdrs, body: buf.subarray(o, o + bl) };
  };
  const host = {
    host_crypto_op: susp(async (alg: number, kp: number, kl: number, ip: number, il: number, dp: number, dl: number): Promise<bigint> => {
      try {
        const key = copy(kp, kl), iv = copy(ip, il), data = copy(dp, dl), cs = crypto.subtle;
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
    host_random_bytes: (p: number, n: number): number => { crypto.getRandomValues(bytes(p, n)); return 0; },
    host_tcp_connect: susp(async (hp: number, hl: number, port: number, tls: number): Promise<number> => { try { const s = await opts.tcpConnect?.(dec.decode(copy(hp, hl)), port, tls !== 0); if (!s) return -2; const fd = nextFd++; socks.set(fd, { s, r: s.readable.getReader(), w: s.writable.getWriter(), q: new Uint8Array(0) }); return fd; } catch { return -1; } }),
    host_tcp_start_tls: susp(async (fd: number): Promise<number> => { const st = socks.get(fd); if (!st?.s.startTls) return -2; st.r.releaseLock(); st.w.releaseLock(); const ts = st.s.startTls(); st.s = ts; st.r = ts.readable.getReader(); st.w = ts.writable.getWriter(); return 0; }),
    host_tcp_write: susp(async (fd: number, p: number, n: number): Promise<number> => { const st = socks.get(fd); if (!st) return -2; const d = copy(p, n); await st.w.write(d); return d.length; }),
    host_tcp_read: susp(async (fd: number, max: number): Promise<bigint> => { const st = socks.get(fd); if (!st || max <= 0) return 0n; while (st.q.length === 0) { const { done, value } = await st.r.read(); if (done) return 0n; if (value?.length) st.q = value; } const out = st.q.subarray(0, max); st.q = st.q.subarray(out.length); return pack(out); }),
    host_tcp_close: (fd: number) => { const st = socks.get(fd); if (st) { socks.delete(fd); void Promise.resolve(st.s.close()).catch(() => {}); } },
    host_http_fetch: susp(async (rp: number, rl: number): Promise<bigint> => { try { const req = decFrame(copy(rp, rl), true), h = new Headers(); for (const [k, v] of req.hdrs) h.append(k, v); const r = await (opts.fetch ?? globalThis.fetch)(req.url, { method: req.method, headers: h, body: req.method === "GET" || req.method === "HEAD" ? undefined : (req.body as BodyInit) }), rh: Array<[string, string]> = []; r.headers.forEach((v, k) => rh.push([k, v])); const head = new Uint8Array(2); new DataView(head.buffer).setUint16(0, r.status, true); return pack(encFrame(head, rh, new Uint8Array(await r.arrayBuffer()))); } catch { return 0n; } }),
    host_d1_exec: susp(async (rp: number, rl: number): Promise<bigint> => {
      const out: number[] = [], raw = (b: Uint8Array) => { for (const x of b) out.push(x); }, u16 = (v: number) => { out.push(v & 255, (v >>> 8) & 255); }, u32 = (v: number) => { out.push(v & 255, (v >>> 8) & 255, (v >>> 16) & 255, (v >>> 24) & 255); };
      const num = (v: bigint | number) => { const b = new Uint8Array(8), d = new DataView(b.buffer); if (typeof v === "bigint") d.setBigInt64(0, v, true); else d.setFloat64(0, v, true); raw(b); };
      const cell = (v: any) => { const tag = v == null ? 0 : typeof v === "number" ? (Number.isInteger(v) ? 1 : 2) : typeof v === "bigint" ? 1 : typeof v === "string" ? 3 : 4; out.push(tag); if (tag === 0) { u32(0); return; } if (tag <= 2) { u32(8); num(tag === 1 ? (typeof v === "bigint" ? v : BigInt(v)) : v); return; } const b = tag === 3 ? enc.encode(v) : v instanceof ArrayBuffer ? new Uint8Array(v) : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : Array.isArray(v) ? Uint8Array.from(v) : enc.encode(String(v)); u32(b.length); raw(b); };
      try {
        const req = copy(rp, rl), dv = new DataView(req.buffer, req.byteOffset, req.byteLength); let o = 0;
        const take = (n: number) => { const b = req.subarray(o, o + n); o += n; return b; }, u8 = () => dv.getUint8(o++), r16 = () => { const v = dv.getUint16(o, true); o += 2; return v; }, r32 = () => { const v = dv.getUint32(o, true); o += 4; return v; }, str = (n: number) => dec.decode(take(n));
        const binding = str(u8()), mode = u8(), count = r16(), stmts: Array<{ sql: string; params: any[] }> = [];
        for (let i = 0; i < count; i++) { const sql = str(r32()), pc = r16(), params: any[] = []; for (let j = 0; j < pc; j++) { const tag = u8(), b = take(r32()); params.push(tag === 0 ? null : tag === 1 ? Number(dv.getBigInt64(o - 8, true)) : tag === 2 ? dv.getFloat64(o - 8, true) : tag === 3 ? dec.decode(b) : b.slice()); } stmts.push({ sql, params }); }
        const db = (opts.env as Record<string, any> | undefined)?.[binding]; if (!db) throw new Error(`missing D1 binding ${binding}`);
        let result; if (mode === 3) { const rs = await db.batch(stmts.map((s) => db.prepare(s.sql).bind(...s.params))); result = { results: [], meta: { changes: rs.reduce((a: number, r: any) => a + Number(r.meta?.changes || 0), 0), last_row_id: rs.at(-1)?.meta?.last_row_id || 0 } }; } else { const s = stmts[0]; result = await db.prepare(s.sql).bind(...s.params)[mode === 2 ? "run" : "all"](); }
        const rows = result.results || [], cols = Object.keys(rows[0] || {}), meta = result.meta || {}; out.push(1); u32(Number(meta.changes || 0)); num(BigInt(Math.trunc(Number(meta.last_row_id || 0)))); u16(cols.length);
        for (const c of cols) { const b = enc.encode(c); u16(b.length); raw(b); } u32(rows.length); for (const row of rows) for (const c of cols) cell(row[c]);
      } catch (e) { const b = enc.encode(e instanceof Error ? e.message : String(e)); out.length = 0; out.push(0); u16(b.length); raw(b); }
      return pack(new Uint8Array(out));
    }),
    host_kv_get: susp(async (kp: number, kl: number): Promise<bigint> => { const k = dec.decode(copy(kp, kl)); if (opts.kv) { const v = await opts.kv.get(k, "arrayBuffer"); return v ? pack(new Uint8Array(v)) : 0n; } const e = memKv.get(k); if (!e || (e.exp > 0 && Date.now() > e.exp)) { memKv.delete(k); return 0n; } return pack(e.v); }),
    host_kv_put: susp(async (kp: number, kl: number, vp: number, vl: number, ttl: number): Promise<number> => { const k = dec.decode(copy(kp, kl)), v = copy(vp, vl); if (opts.kv) { if (ttl === 0xffffffff) await opts.kv.delete(k); else await opts.kv.put(k, v, ttl >= 60 ? { expirationTtl: ttl } : undefined); return 0; } if (ttl === 0xffffffff) memKv.delete(k); else memKv.set(k, { v, exp: ttl > 0 ? Date.now() + ttl * 1000 : 0 }); return 0; }),
    host_queue_send: susp(async (qp: number, ql: number, pp: number, pl: number): Promise<number> => { const q = dec.decode(copy(qp, ql)), payload = dec.decode(copy(pp, pl)); if (opts.queues?.[q]) await opts.queues[q].send(payload); else memQueues.push({ queue: q, payload }); return 0; }),
    host_fd_write: (fd: number, p: number, n: number) => { console[fd === 2 ? "error" : "log"](dec.decode(bytes(p, n)).replace(/\n$/, "")); return 0; },
    host_time_ns: () => BigInt(Date.now()) * 1000000n,
    host_proc_exit: (c: number): never => { throw new Error(`host proc_exit(${c})`); },
  };
  const wasi = new Proxy({}, { get: (_t, k) => ({ random_get: (p: number, n: number) => host.host_random_bytes(p, n), fd_write: (fd: number, iovs: number, n: number, w: number) => { const dv = new DataView(mem.buffer); let tot = 0; for (let i = 0; i < n; i++) { host.host_fd_write(fd, dv.getUint32(iovs + i * 8, true), dv.getUint32(iovs + i * 8 + 4, true)); tot += dv.getUint32(iovs + i * 8 + 4, true); } dv.setUint32(w, tot, true); return 0; }, proc_exit: host.host_proc_exit } as Record<string, (...a: any[]) => number>)[k as string] ?? (() => 52) }) as unknown as WebAssembly.ModuleImports;
  const inst = source instanceof WebAssembly.Module ? await WebAssembly.instantiate(source, { env: host, wasi_snapshot_preview1: wasi }) : (await WebAssembly.instantiate(source as BufferSource, { env: host, wasi_snapshot_preview1: wasi })).instance;
  ex = inst.exports as unknown as Exports; mem = ex.memory;
  const input = (frame: Uint8Array) => { const p = ex.railwork_alloc(frame.length); if (!p) throw new Error("Railwork allocation failed"); bytes(p, frame.length).set(frame); return p; };
  const vars = Object.entries(opts.env ?? {}).filter(([k, v]) => typeof v === "string" && k.length > 0 && !/[=\0]/.test(k) && !v.includes("\0"));
  const envFrame = enc.encode(vars.map(([k, v]) => k + "\0" + v + "\0").join(""));
  if (envFrame.length) {
    const p = input(envFrame);
    try { if (ex.railwork_set_env(p, envFrame.length) !== 0) throw new Error("Railwork environment initialization failed"); }
    finally { bytes(p, envFrame.length).fill(0); ex.railwork_dealloc(p, envFrame.length); envFrame.fill(0); }
  }
  await prom(ex.railwork_bootstrap)();
  const dispatch = prom(ex.railwork_dispatch), dispatchJob = prom(ex.railwork_dispatch_queue);
  let lock = Promise.resolve();
  const call = async (run: typeof dispatch, frame: Uint8Array) => {
    const previous = lock; let release!: () => void;
    lock = new Promise<void>((resolve) => { release = resolve; });
    await previous;
    try {
      const p = input(frame);
      let packed: bigint; try { packed = await run(p, frame.length); } finally { ex.railwork_dealloc(p, frame.length); }
      if (!packed) throw new Error("Railwork returned an empty frame");
      const rp = Number(packed >> 32n), rl = Number(packed & 0xffffffffn);
      try { return decFrame(copy(rp, rl), false); } finally { ex.railwork_dealloc(rp, rl); }
    } finally { release(); }
  };
  const fetch = async (req: Request): Promise<Response> => {
    const u = new URL(req.url), hdrs: Array<[string, string]> = []; req.headers.forEach((v, k) => hdrs.push([k, v]));
    const frame = encReq(req.method, u.pathname, u.search.slice(1), hdrs, new Uint8Array(await req.arrayBuffer()));
    const resp = await call(dispatch, frame), rh = new Headers(); for (const [k, v] of resp.hdrs) rh.append(k, v);
    return new Response(resp.body as BodyInit, { status: resp.status, headers: rh });
  };
  const queue = async (batch: RailworkQueueBatch) => {
    for (const msg of batch.messages) {
      let ok = false;
      try { ok = (await call(dispatchJob, enc.encode(typeof msg.body === "string" ? msg.body : JSON.stringify(msg.body)))).status === 200; }
      catch { /* Dispatch failures must be retried too. */ }
      if (ok) msg.ack(); else msg.retry();
    }
  };
  return { instance: inst, exports: ex, fetch, queue, kv: memKv, queues: memQueues };
}
