import { HttpRequestFrame as Q, HttpResponseFrame as S, OutboundHttpFrame as O, Header as H, D1ExecRequestFrame as D, D1ExecResponseFrame as R, D1Statement as T, D1Cell as C, D1Column as N, D1ResultMetadata as M, D1BatchRowsets as B, QueueDispatchFrame } from "./abi_generated.js";
import { D1LimitError, D1PrecisionError, encodeD1Error, encodeD1StructuredError, finiteD1Number, runExecuteD1, safeD1Integer, D1Cause, D1Phase } from "./d1.js";
import type { TelemetrySink } from "./telemetry.js";

export { D1LimitError, D1PrecisionError, D1Cause, D1Phase, encodeD1Error, encodeD1StructuredError };
export type { D1ErrorCause, D1ErrorPhase, D1CauseId, D1PhaseId } from "./d1.js";

const enc = new TextEncoder(), dec = new TextDecoder();
const strictUtf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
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
  strictText(n: Width) { return strictUtf8.decode(this.blob(n)); }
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
  constructor(private maxBytes?: number) {}
  raw(b: Uint8Array) {
    if (this.maxBytes !== undefined && b.length > this.maxBytes - this.size) {
      throw new D1LimitError("Railwork frame exceeds configured size limit");
    }
    this.chunks.push(b);
    this.size += b.length;
  }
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
const VALID_D1_MODES = new Set([1, 2, 3, 4, 5, 6, 8, 9, 10, 11]);
const BATCH_D1_MODES = new Set([3, 6, 10, 11]);
export function decodeD1Request(buf: Uint8Array) {
  const r = new Reader(buf), binding = r.strictText(D.binding), mode = r.uint(D.mode);
  const stmts = r.list(D.statements, () => ({ sql: r.strictText(T.sql), params: r.list(T.params, () => readCell(r)) }));
  r.finish();
  if (!VALID_D1_MODES.has(mode) || stmts.length === 0 || (!BATCH_D1_MODES.has(mode) && stmts.length !== 1)) {
    throw new RangeError("invalid D1 statement count or mode");
  }
  return { binding, mode, stmts };
}
function writeCell(w: Writer, v: unknown) {
  const tag = v === null ? 0 : typeof v === "number" ? (Number.isInteger(finiteD1Number(v)) ? 1 : 2) : typeof v === "bigint" ? 1 : typeof v === "string" ? 3 : 4;
  w.uint(C.tag, tag);
  if (tag === 0) return w.uint(C.payload, 0);
  if (tag === 1) { w.uint(C.payload, C.integer_value); return w.num(C.integer_value, BigInt(safeD1Integer(v))); }
  if (tag === 2) { w.uint(C.payload, C.float_value); return w.num(C.float_value, v as number); }
  const b = tag === 3 ? enc.encode(v as string) : v instanceof ArrayBuffer ? new Uint8Array(v) : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : Array.isArray(v) && v.every((x) => Number.isInteger(x) && x >= 0 && x <= 255) ? Uint8Array.from(v) : null;
  if (!b) throw new TypeError("D1 returned an unsupported cell type");
  w.blob(C.payload, b);
}
function writeRowset(w: Writer, rows: Array<Record<string, unknown>>) {
  const cols = Object.keys(rows[0] ?? {});
  w.uint(R.columns, cols.length);
  for (const c of cols) w.text(N.name, c);
  w.uint(R.rows, rows.length);
  for (const row of rows) {
    if (Object.keys(row).length !== cols.length || cols.some((c) => !Object.hasOwn(row, c))) {
      throw new TypeError("D1 returned inconsistent row columns");
    }
    for (const c of cols) writeCell(w, row[c]);
  }
}
export function encodeD1Response(
  rows: Array<Record<string, unknown>>,
  changes: number,
  lastRowId: number | bigint,
  metadata?: ReadonlyArray<Record<string, number | null>>,
  batchRowsets?: ReadonlyArray<Array<Record<string, unknown>>>,
  maxBytes?: number,
) {
  const w = new Writer(maxBytes);
  w.uint(R.ok, 1);
  w.uint(R.changes, changes);
  w.num(R.last_row_id, BigInt(safeD1Integer(lastRowId)));
  writeRowset(w, rows);
  if (metadata) w.text(M.statements, JSON.stringify(metadata));
  if (batchRowsets) {
    w.uint(B.rowsets, batchRowsets.length);
    for (const rs of batchRowsets) writeRowset(w, rs);
  }
  return w.finish();
}
export async function executeD1(frame: Uint8Array, env: Record<string, unknown> = {}, emit?: TelemetrySink, maxResponseBytes?: number) {
  return runExecuteD1({ decode: decodeD1Request, encodeResponse: encodeD1Response }, frame, env, emit, maxResponseBytes);
}
export function encodeQueueDispatch(body: unknown) {
  if (QueueDispatchFrame.payload !== 0) throw new Error("unsupported queue frame");
  return enc.encode(typeof body === "string" ? body : JSON.stringify(body));
}
