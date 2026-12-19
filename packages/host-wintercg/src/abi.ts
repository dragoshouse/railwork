import { HttpRequestFrame as Q, HttpResponseFrame as S, OutboundHttpFrame as O, Header as H, D1ExecRequestFrame as D, D1ExecResponseFrame as R, D1Statement as T, D1Cell as C, D1Column as N, D1ResultMetadata as M, QueueDispatchFrame } from "./abi_generated.js";

import type { TelemetrySink } from "./telemetry.js";
const enc = new TextEncoder(), dec = new TextDecoder();
export class D1PrecisionError extends RangeError {}
const strictUtf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
function safeD1Integer(value: unknown): number {
  if (typeof value === "bigint" && value >= -9007199254740991n && value <= 9007199254740991n) return Number(value);
  if (typeof value === "number" && Number.isSafeInteger(value)) return value;
  throw new D1PrecisionError("D1 integer exceeds safe JavaScript precision; use TEXT");
}
function finiteD1Number(value: number): number {
  if (!Number.isFinite(value)) throw new D1PrecisionError("D1 does not support non-finite numbers");
  if (Number.isInteger(value)) safeD1Integer(value);
  return value;
}
type Width = 1 | 2 | 4;
type Headers = Array<[string, string]>;
class Reader {
  private at = 0;
  private view: DataView;
  constructor(private b: Uint8Array) { this.view = new DataView(b.buffer, b.byteOffset, b.byteLength); }
  take(n: number) {
    if (n > this.b.length - this.at) throw new RangeError("truncated Railwork frame");
    const p = this.at; this.at += n; return this.b.subarray(p, this.at);
  }
  uint(n: Width) {
    const p = this.at; this.take(n);
    return n === 1 ? this.view.getUint8(p) : n === 2 ? this.view.getUint16(p, true) : this.view.getUint32(p, true);
  }
  blob(n: Width) { return this.take(this.uint(n)); }
  text(n: Width) { return dec.decode(this.blob(n)); }
  list<T>(n: Width, f: () => T) {
    const count = this.uint(n), out: T[] = [];
    for (let i = 0; i < count; i++) out.push(f());
    return out;
  }
  finish() { if (this.at !== this.b.length) throw new RangeError("trailing Railwork frame data"); }
}
class Writer {
  private chunks: Uint8Array[] = [];
  private size = 0;
  raw(b: Uint8Array) { this.chunks.push(b); this.size += b.length; }
  uint(n: Width, v: number) {
    if (!Number.isInteger(v) || v < 0 || v >= 2 ** (n * 8)) throw new RangeError("Railwork frame integer too large");
    const b = new Uint8Array(n), d = new DataView(b.buffer);
    if (n === 1) d.setUint8(0, v); else if (n === 2) d.setUint16(0, v, true); else d.setUint32(0, v, true);
    this.raw(b);
  }
  num(n: 8, v: bigint | number) {
    const b = new Uint8Array(n), d = new DataView(b.buffer);
    if (typeof v === "bigint") d.setBigInt64(0, v, true); else d.setFloat64(0, v, true);
    this.raw(b);
  }
  blob(n: Width, b: Uint8Array) { this.uint(n, b.length); this.raw(b); }
  text(n: Width, s: string) { this.blob(n, enc.encode(s)); }
  get length() { return this.size; }
  writeInto(out: Uint8Array) {
    if (out.length !== this.size) throw new RangeError("incorrect Railwork frame buffer size");
    let at = 0;
    for (const b of this.chunks) { out.set(b, at); at += b.length; }
    return out;
  }
  finish() { return this.writeInto(new Uint8Array(this.size)); }
}
const writeHeaders = (w: Writer, n: Width, hdrs: Headers) => {
  w.uint(n, hdrs.length);
  for (const [k, v] of hdrs) { w.text(H.key, k.toLowerCase()); w.text(H.value, v); }
};
const readHeaders = (r: Reader, n: Width) => r.list(n, (): [string, string] => [r.text(H.key), r.text(H.value)]);

export function prepareHttpRequest(method: string, path: string, query: string, hdrs: Headers, body: Uint8Array) {
  const w = new Writer();
  w.text(Q.method, method); w.text(Q.path, path); w.text(Q.query, query);
  writeHeaders(w, Q.headers, hdrs); w.blob(Q.body, body);
  return w;
}
export function encodeHttpRequest(...args: Parameters<typeof prepareHttpRequest>) {
  return prepareHttpRequest(...args).finish();
}
export function decodeOutboundHttp(buf: Uint8Array) {
  const r = new Reader(buf), method = r.text(O.method), url = r.text(O.path);
  r.text(O.query);
  const hdrs = readHeaders(r, O.headers), body = r.blob(O.body);
  r.finish(); return { method, url, hdrs, body };
}
export function encodeHttpResponse(status: number, hdrs: Headers, body: Uint8Array) {
  const w = new Writer();
  w.uint(S.status, status); writeHeaders(w, S.headers, hdrs); w.blob(S.body, body);
  return w.finish();
}
export function decodeHttpResponse(buf: Uint8Array) {
  const r = new Reader(buf), status = r.uint(S.status), hdrs = readHeaders(r, S.headers), body = r.blob(S.body);
  r.finish(); return { status, hdrs, body };
}
function readCell(r: Reader) {
  const tag = r.uint(C.tag), b = r.blob(C.payload);
  const d = new DataView(b.buffer, b.byteOffset, b.byteLength);
  if (tag === 0 && b.length === 0) return null;
  if (tag === 1 && b.length === C.integer_value) return safeD1Integer(d.getBigInt64(0, true));
  if (tag === 2 && b.length === C.float_value) return finiteD1Number(d.getFloat64(0, true));
  if (tag === 3) return strictUtf8.decode(b);
  if (tag === 4) return Uint8Array.from(b);
  throw new RangeError("invalid D1 cell");
}
export function decodeD1Request(buf: Uint8Array) {
  const r = new Reader(buf), binding = r.text(D.binding), mode = r.uint(D.mode);
  const stmts = r.list(D.statements, () => ({ sql: r.text(T.sql), params: r.list(T.params, () => readCell(r)) }));
  r.finish();
  if (![1, 2, 3, 4, 5, 6].includes(mode) || stmts.length === 0 || (mode !== 3 && mode !== 6 && stmts.length !== 1)) throw new RangeError("invalid D1 statement count or mode");
  return { binding, mode, stmts };
}
function writeCell(w: Writer, v: unknown) {
  const tag = v === null ? 0 : typeof v === "number" ? (Number.isInteger(finiteD1Number(v)) ? 1 : 2) : typeof v === "bigint" ? 1 : typeof v === "string" ? 3 : 4;
  w.uint(C.tag, tag);
  if (tag === 0) return w.uint(C.payload, 0);
  if (tag === 1) { w.uint(C.payload, C.integer_value); return w.num(C.integer_value, BigInt(safeD1Integer(v))); }
  if (tag === 2) { w.uint(C.payload, C.float_value); return w.num(C.float_value, v as number); }
  const b = tag === 3 ? enc.encode(v as string) : v instanceof ArrayBuffer ? new Uint8Array(v) : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : Array.isArray(v) && v.every((b) => Number.isInteger(b) && b >= 0 && b <= 255) ? Uint8Array.from(v) : null;
  if (!b) throw new TypeError("D1 returned an unsupported cell type");
  w.blob(C.payload, b);
}
export function encodeD1Response(rows: Array<Record<string, unknown>>, changes: number, lastRowId: number | bigint, metadata?: ReadonlyArray<Record<string, number | null>>) {
  const w = new Writer(), cols = Object.keys(rows[0] ?? {});
  w.uint(R.ok, 1); w.uint(R.changes, changes); w.num(R.last_row_id, BigInt(safeD1Integer(lastRowId)));
  w.uint(R.columns, cols.length); for (const c of cols) w.text(N.name, c);
  w.uint(R.rows, rows.length);
  for (const row of rows) {
    if (Object.keys(row).length !== cols.length || cols.some((c) => !Object.hasOwn(row, c))) throw new TypeError("D1 returned inconsistent row columns");
    for (const c of cols) writeCell(w, row[c]);
  }
  if (metadata) w.text(M.statements, JSON.stringify(metadata));
  return w.finish();
}
type D1Result = { results?: Array<Record<string, unknown>>; success?: boolean; meta?: Record<string, unknown> };
type D1Prepared = { bind: (...params: unknown[]) => D1Prepared; all: () => Promise<D1Result>; run: () => Promise<D1Result> };
type D1Binding = { prepare: (sql: string) => D1Prepared; batch?: (stmts: D1Prepared[]) => Promise<D1Result[]> };
const integerMeta = (value: unknown, unsigned: boolean): number | null => {
  if (value == null) return null;
  const count = safeD1Integer(value);
  if (unsigned && count < 0) throw new D1PrecisionError("D1 metadata count cannot be negative");
  return count;
};
export async function executeD1(frame: Uint8Array, env: Record<string, unknown> = {}, emit?: TelemetrySink) {
  const start = emit ? performance.now() : 0;
  let outcome = "";
  try {
    const { binding, mode, stmts } = decodeD1Request(frame);
    const db = (Object.hasOwn(env, binding) ? env[binding] : undefined) as D1Binding | undefined;
    const op = mode > 3 ? mode - 3 : mode;
    if (!db || typeof db.prepare !== "function" || (op === 3 && typeof db.batch !== "function")) {
      emit?.({ kind: "d1", outcome: "error", durationMs: performance.now() - start, error: "binding" });
      return encodeD1Error("RW_D1_BINDING: missing D1 binding " + binding);
    }
    const prepared = stmts.map(({ sql, params }) => db.prepare(sql).bind(...params));
    // D1 does not accept AbortSignal. Once invoked, do not retry a write here.
    // Mode 1 can also run a statement with RETURNING and is not inferred read-only.
    outcome = "RW_D1_OUTCOME_UNKNOWN: ";
    const results = op === 3 ? await db.batch!(prepared) : [await prepared[0][op === 2 ? "run" : "all"]()];
    if (!Array.isArray(results) || results.length !== stmts.length) {
      throw new Error("D1 did not acknowledge every statement");
    }
    // An array can have the expected length but still omit a statement slot.
    for (let i = 0; i < stmts.length; i++) {
      if (!Object.hasOwn(results, i) || results[i]?.success !== true) {
        throw new Error("D1 did not acknowledge every statement");
      }
    }
    outcome = "RW_D1_RESULT_UNAVAILABLE: ";
    const metadata = results.map(({ meta }) => {
      const duration = meta?.duration;
      if (duration != null && (typeof duration !== "number" || !Number.isFinite(duration) || duration < 0)) throw new D1PrecisionError("invalid D1 duration");
      return {
        changes: integerMeta(meta?.changes, true), last_row_id: integerMeta(meta?.last_row_id, false),
        rows_read: integerMeta(meta?.rows_read, true), rows_written: integerMeta(meta?.rows_written, true),
        duration_ms: duration == null ? null : duration,
      };
    });
    const changes = metadata.reduce((total, item) => total + (item.changes ?? 0), 0);
    const frameOut = encodeD1Response(op === 3 ? [] : (results[0].results ?? []), changes, metadata.at(-1)?.last_row_id ?? 0, mode > 3 ? metadata : undefined);
    if (emit) {
      const total = (key: "rows_read" | "rows_written") => metadata.every((m) => m[key] !== null) ? metadata.reduce((sum, m) => sum + m[key]!, 0) : undefined;
      emit({ kind: "d1", outcome: "ok", durationMs: performance.now() - start, statements: results.length, rowsRead: total("rows_read"), rowsWritten: total("rows_written") });
    }
    return frameOut;
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    emit?.({ kind: "d1", outcome: "error", durationMs: performance.now() - start, error: outcome ? "database" : "validation" });
    const category = e instanceof D1PrecisionError ? "RW_D1_PRECISION: " : "";
    return encodeD1Error(outcome + category + message);
  }
}
export function encodeD1Error(message: string) {
  const w = new Writer(); w.uint(R.ok, 0); w.blob(R.error, enc.encode(message.slice(0, 16383))); return w.finish();
}
export function encodeQueueDispatch(body: unknown) {
  if (QueueDispatchFrame.payload !== 0) throw new Error("unsupported queue frame");
  return enc.encode(typeof body === "string" ? body : JSON.stringify(body));
}
