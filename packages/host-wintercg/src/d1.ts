import { D1ExecResponseFrame as R, D1StructuredErrorFrame as E } from "./abi_generated.js";
import type { TelemetryError, TelemetrySink } from "./telemetry.js";

const enc = new TextEncoder();

export class D1PrecisionError extends RangeError {}
export class D1LimitError extends RangeError {}

export const D1Phase = {
  BEFORE_DISPATCH: 1,
  CONFIRMED_ROLLBACK: 2,
  OUTCOME_UNKNOWN: 3,
  RESULT_UNAVAILABLE: 4,
} as const;
export type D1PhaseId = (typeof D1Phase)[keyof typeof D1Phase];

export const D1Cause = {
  BINDING: 1,
  VALIDATION: 2,
  PRECISION: 3,
  CONSTRAINT: 4,
  RESULT_LIMIT: 5,
  PROTOCOL: 6,
  PROVIDER: 7,
  CANCELLED: 8,
  UNKNOWN: 9,
} as const;
export type D1CauseId = (typeof D1Cause)[keyof typeof D1Cause];

export type D1ErrorPhase = "before_dispatch" | "confirmed_rollback" | "outcome_unknown" | "result_unavailable";
export type D1ErrorCause = "binding" | "validation" | "precision" | "constraint" | "result_limit" | "protocol" | "provider" | "cancelled" | "unknown";

type SafeErrorSpec = {
  readonly code: string;
  readonly message: string;
  readonly legacyPrefix: string;
  readonly telemetryError: TelemetryError;
};

const SAFE_ERRORS: Readonly<Record<string, SafeErrorSpec>> = {
  "1:1": { code: "d1.before_dispatch.binding", message: "D1 binding is not configured", legacyPrefix: "RW_D1_BINDING: ", telemetryError: "binding" },
  "1:2": { code: "d1.before_dispatch.validation", message: "D1 request failed pre-dispatch validation", legacyPrefix: "", telemetryError: "validation" },
  "1:3": { code: "d1.before_dispatch.precision", message: "D1 parameter exceeds safe JavaScript numeric precision; use exact text", legacyPrefix: "RW_D1_PRECISION: ", telemetryError: "validation" },
  "1:5": { code: "d1.before_dispatch.result_limit", message: "D1 request exceeds configured size limit", legacyPrefix: "", telemetryError: "validation" },
  "1:6": { code: "d1.before_dispatch.protocol", message: "D1 request frame is invalid or unsupported", legacyPrefix: "", telemetryError: "validation" },
  "1:9": { code: "d1.before_dispatch.unknown", message: "D1 request failed before dispatch", legacyPrefix: "", telemetryError: "validation" },
  "2:4": { code: "d1.confirmed_rollback.constraint", message: "D1 statement or batch was rolled back by the database", legacyPrefix: "RW_D1_CONFIRMED_ROLLBACK: ", telemetryError: "database" },
  "2:7": { code: "d1.confirmed_rollback.provider", message: "D1 statement or batch was rolled back by the database", legacyPrefix: "RW_D1_CONFIRMED_ROLLBACK: ", telemetryError: "database" },
  "3:6": { code: "d1.outcome_unknown.protocol", message: "D1 execution returned an invalid response; verify state before retrying", legacyPrefix: "RW_D1_OUTCOME_UNKNOWN: ", telemetryError: "database" },
  "3:7": { code: "d1.outcome_unknown.provider", message: "D1 execution failed with unknown write outcome; verify state before retrying", legacyPrefix: "RW_D1_OUTCOME_UNKNOWN: ", telemetryError: "database" },
  "3:8": { code: "d1.outcome_unknown.cancelled", message: "D1 execution was cancelled after dispatch with unknown write outcome", legacyPrefix: "RW_D1_OUTCOME_UNKNOWN: ", telemetryError: "cancelled" },
  "3:9": { code: "d1.outcome_unknown.unknown", message: "D1 execution ended with unknown write outcome; verify state before retrying", legacyPrefix: "RW_D1_OUTCOME_UNKNOWN: ", telemetryError: "database" },
  "4:3": { code: "d1.result_unavailable.precision", message: "D1 execution succeeded, but the result contains an unrepresentable number", legacyPrefix: "RW_D1_RESULT_UNAVAILABLE: RW_D1_PRECISION: ", telemetryError: "database" },
  "4:5": { code: "d1.result_unavailable.result_limit", message: "D1 execution succeeded, but the result exceeds the configured size limit", legacyPrefix: "RW_D1_RESULT_UNAVAILABLE: ", telemetryError: "database" },
  "4:6": { code: "d1.result_unavailable.protocol", message: "D1 execution succeeded, but the result could not be encoded", legacyPrefix: "RW_D1_RESULT_UNAVAILABLE: ", telemetryError: "database" },
  "4:9": { code: "d1.result_unavailable.unknown", message: "D1 execution succeeded, but the result is unavailable", legacyPrefix: "RW_D1_RESULT_UNAVAILABLE: ", telemetryError: "database" },
};

const FALLBACK_ERROR: SafeErrorSpec = {
  code: "d1.outcome_unknown.unknown",
  message: "D1 execution ended with unknown write outcome; verify state before retrying",
  legacyPrefix: "RW_D1_OUTCOME_UNKNOWN: ",
  telemetryError: "database",
};

export function safeErrorSpec(phase: D1PhaseId, cause: D1CauseId): SafeErrorSpec {
  return SAFE_ERRORS[`${phase}:${cause}`] ?? FALLBACK_ERROR;
}

function writeUint(out: Uint8Array, view: DataView, offset: number, width: 1 | 2 | 4, value: number): number {
  if (width === 1) view.setUint8(offset, value);
  else if (width === 2) view.setUint16(offset, value, true);
  else view.setUint32(offset, value, true);
  return offset + width;
}

export function encodeD1Error(message: string): Uint8Array {
  const safe = enc.encode(message).subarray(0, 16383);
  const out = new Uint8Array(R.ok + R.error + safe.length);
  const view = new DataView(out.buffer);
  let pos = writeUint(out, view, 0, R.ok as 1, 0);
  pos = writeUint(out, view, pos, R.error as 2, safe.length);
  out.set(safe, pos);
  return out;
}

export function encodeD1StructuredError(phase: D1PhaseId, cause: D1CauseId): Uint8Array {
  const spec = safeErrorSpec(phase, cause);
  const code = enc.encode(spec.code);
  const message = enc.encode(spec.message);
  const out = new Uint8Array(E.ok + E.phase + E.cause + E.code + code.length + E.message + message.length);
  const view = new DataView(out.buffer);
  let pos = writeUint(out, view, 0, E.ok as 1, 2);
  pos = writeUint(out, view, pos, E.phase as 1, phase);
  pos = writeUint(out, view, pos, E.cause as 1, cause);
  pos = writeUint(out, view, pos, E.code as 1, code.length);
  out.set(code, pos);
  pos += code.length;
  pos = writeUint(out, view, pos, E.message as 2, message.length);
  out.set(message, pos);
  return out;
}

/**
 * Only explicit, non-prose structured rollback signals qualify.
 * Never inspect or branch on provider error message text.
 */
export function hasConfirmedRollbackSignal(err: unknown): { rolledBack: boolean; cause: D1CauseId } {
  if (err && typeof err === "object") {
    const rec = err as { rolledBack?: unknown; railworkOutcome?: unknown; causeCategory?: unknown };
    if (rec.rolledBack === true || rec.railworkOutcome === "confirmed_rollback") {
      return { rolledBack: true, cause: rec.causeCategory === "constraint" ? D1Cause.CONSTRAINT : D1Cause.PROVIDER };
    }
  }
  return { rolledBack: false, cause: D1Cause.PROVIDER };
}

export function safeD1Integer(value: unknown): number {
  if (typeof value === "bigint" && value >= -9007199254740991n && value <= 9007199254740991n) return Number(value);
  if (typeof value === "number" && Number.isSafeInteger(value)) return value;
  throw new D1PrecisionError("D1 integer exceeds safe JavaScript precision; use TEXT");
}

export function finiteD1Number(value: number): number {
  if (!Number.isFinite(value)) throw new D1PrecisionError("D1 does not support non-finite numbers");
  if (Number.isInteger(value)) safeD1Integer(value);
  return value;
}

export type D1Result = { results?: Array<Record<string, unknown>> | null; success: boolean; rolledBack?: boolean; meta?: Record<string, unknown> };
export type D1Prepared = { bind: (...params: unknown[]) => D1Prepared; all: () => Promise<D1Result>; run: () => Promise<D1Result> };
export type D1Binding = { prepare: (sql: string) => D1Prepared; batch?: (stmts: D1Prepared[]) => Promise<D1Result[]> };

const isRecord = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** Shape checks precede execution confirmation; encoding checks follow it. */
function validRowset(value: unknown): value is Array<Record<string, unknown>> {
  if (!Array.isArray(value)) return false;
  for (let i = 0; i < value.length; i++) {
    if (!Object.hasOwn(value, i) || !isRecord(value[i])) return false;
  }
  return true;
}

function classifyAcknowledgements(results: unknown, expected: number, op: number, batchRowsets: boolean) {
  if (!Array.isArray(results) || results.length !== expected || expected === 0) return "protocol";
  let positive = 0;
  let rolledBack = 0;
  for (let i = 0; i < expected; i++) {
    // Array.every and Array.some ignore sparse slots.
    if (!Object.hasOwn(results, i)) return "protocol";
    const result: unknown = results[i];
    if (!isRecord(result) || !Object.hasOwn(result, "success") || typeof result.success !== "boolean") return "protocol";
    if (result.rolledBack !== undefined && typeof result.rolledBack !== "boolean") return "protocol";
    if (!result.success) {
      if (result.rolledBack === true) rolledBack++;
      continue;
    }
    if (result.rolledBack === true) return "protocol";
    const rows = result.results;
    if (op === 1 || rows != null) {
      if (!validRowset(rows)) return "protocol";
    } else if (batchRowsets && (rows !== null || !Object.hasOwn(result, "results"))) {
      // A requested batch slot must identify its rowset or explicitly mark it not applicable.
      return "protocol";
    }
    positive++;
  }
  if (positive === expected) return "acknowledged";
  if (positive !== 0 || (rolledBack !== 0 && rolledBack !== expected)) return "protocol";
  return rolledBack === expected ? "rollback" : "provider";
}

export type DecodedD1Request = {
  binding: string;
  mode: number;
  stmts: Array<{ sql: string; params: unknown[] }>;
};

export function integerMeta(value: unknown, unsigned: boolean): number | null {
  if (value == null) return null;
  const count = safeD1Integer(value);
  if (unsigned && count < 0) throw new D1PrecisionError("D1 metadata count cannot be negative");
  return count;
}

export function d1ErrorResponse(structured: boolean, phase: D1PhaseId, cause: D1CauseId): Uint8Array {
  if (structured) return encodeD1StructuredError(phase, cause);
  const spec = safeErrorSpec(phase, cause);
  return encodeD1Error(spec.legacyPrefix + spec.message);
}

export function emitD1Error(emit: TelemetrySink | undefined, start: number, phase: D1PhaseId, cause: D1CauseId): void {
  if (!emit) return;
  const spec = safeErrorSpec(phase, cause);
  emit({ kind: "d1", outcome: "error", durationMs: performance.now() - start, error: spec.telemetryError });
}

export type ExecuteD1Deps = {
  decode: (frame: Uint8Array) => DecodedD1Request;
  encodeResponse: (
    rows: Array<Record<string, unknown>>,
    changes: number,
    lastRowId: number | bigint,
    metadata?: ReadonlyArray<Record<string, number | null>>,
    batchRowsets?: ReadonlyArray<Array<Record<string, unknown>>>,
    maxBytes?: number,
  ) => Uint8Array;
};

export async function runExecuteD1(
  deps: ExecuteD1Deps,
  frame: Uint8Array,
  env: Record<string, unknown> = {},
  emit?: TelemetrySink,
  maxResponseBytes = 8 * 1024 * 1024,
): Promise<Uint8Array> {
  const start = emit ? performance.now() : 0;
  let phase: D1PhaseId = D1Phase.BEFORE_DISPATCH;
  let structured = false;
  try {
    // Peek mode byte if frame is long enough so malformed v0.4 requests still get structured errors.
    if (frame.length >= 2) {
      const bLen = frame[0];
      if (1 + bLen < frame.length) {
        const peekMode = frame[1 + bLen];
        structured = peekMode >= 8 && peekMode <= 11;
      }
    }
    const { binding, mode, stmts } = deps.decode(frame);
    structured = mode >= 8 && mode <= 11;
    const isLegacyMeta = mode >= 4 && mode <= 6;
    const includeMeta = structured || isLegacyMeta;
    const includeBatchRowsets = mode === 11;
    const op = mode >= 8 ? (mode === 11 ? 3 : mode - 7) : (mode > 3 ? mode - 3 : mode);

    const db = (Object.hasOwn(env, binding) ? env[binding] : undefined) as D1Binding | undefined;
    if (!db || typeof db.prepare !== "function" || (op === 3 && typeof db.batch !== "function")) {
      emitD1Error(emit, start, D1Phase.BEFORE_DISPATCH, D1Cause.BINDING);
      return d1ErrorResponse(structured, D1Phase.BEFORE_DISPATCH, D1Cause.BINDING);
    }

    const prepared = stmts.map(({ sql, params }) => db.prepare(sql).bind(...params));

    // D1 does not accept AbortSignal and provides no SQL-prefix read-only guarantee.
    // Once invoked, never retry and never assume rollback without an explicit structured signal.
    phase = D1Phase.OUTCOME_UNKNOWN;
    const results = op === 3 ? await db.batch!(prepared) : [await prepared[0][op === 2 ? "run" : "all"]()];
    const acknowledgement = classifyAcknowledgements(results, stmts.length, op, includeBatchRowsets);
    if (acknowledgement !== "acknowledged") {
      const failurePhase = acknowledgement === "rollback" ? D1Phase.CONFIRMED_ROLLBACK : D1Phase.OUTCOME_UNKNOWN;
      const cause = acknowledgement === "protocol" ? D1Cause.PROTOCOL : D1Cause.PROVIDER;
      emitD1Error(emit, start, failurePhase, cause);
      return d1ErrorResponse(structured, failurePhase, cause);
    }

    phase = D1Phase.RESULT_UNAVAILABLE;
    const metadata = results.map(({ meta }) => {
      const duration = meta?.duration;
      if (duration != null && (typeof duration !== "number" || !Number.isFinite(duration) || duration < 0)) {
        throw new D1PrecisionError("invalid D1 duration");
      }
      return {
        changes: integerMeta(meta?.changes, true),
        last_row_id: integerMeta(meta?.last_row_id, false),
        rows_read: integerMeta(meta?.rows_read, true),
        rows_written: integerMeta(meta?.rows_written, true),
        duration_ms: duration == null ? null : duration,
      };
    });
    const changes = metadata.reduce((total, item) => total + (item.changes ?? 0), 0);
    const frameOut = deps.encodeResponse(
      op === 3 ? [] : (results[0].results ?? []),
      changes,
      metadata.at(-1)?.last_row_id ?? 0,
      includeMeta ? metadata : undefined,
      includeBatchRowsets ? results.map((r) => r.results ?? []) : undefined,
      maxResponseBytes,
    );
    if (emit) {
      const total = (key: "rows_read" | "rows_written") =>
        metadata.every((m) => m[key] !== null) ? metadata.reduce((sum, m) => sum + m[key]!, 0) : undefined;
      emit({
        kind: "d1",
        outcome: "ok",
        durationMs: performance.now() - start,
        statements: results.length,
        rowsRead: total("rows_read"),
        rowsWritten: total("rows_written"),
      });
    }
    return frameOut;
  } catch (e) {
    if (phase === D1Phase.BEFORE_DISPATCH) {
      const cause = e instanceof D1PrecisionError
        ? D1Cause.PRECISION
        : e instanceof D1LimitError
          ? D1Cause.RESULT_LIMIT
          : e instanceof RangeError
            ? D1Cause.PROTOCOL
            : D1Cause.VALIDATION;
      emitD1Error(emit, start, phase, cause);
      return d1ErrorResponse(structured, phase, cause);
    }
    if (phase === D1Phase.OUTCOME_UNKNOWN) {
      const rb = hasConfirmedRollbackSignal(e);
      if (rb.rolledBack) {
        emitD1Error(emit, start, D1Phase.CONFIRMED_ROLLBACK, rb.cause);
        return d1ErrorResponse(structured, D1Phase.CONFIRMED_ROLLBACK, rb.cause);
      }
      const isAbort = e instanceof Error && e.name === "AbortError";
      const cause = isAbort ? D1Cause.CANCELLED : D1Cause.PROVIDER;
      emitD1Error(emit, start, D1Phase.OUTCOME_UNKNOWN, cause);
      return d1ErrorResponse(structured, D1Phase.OUTCOME_UNKNOWN, cause);
    }
    const cause = e instanceof D1PrecisionError
      ? D1Cause.PRECISION
      : e instanceof D1LimitError
        ? D1Cause.RESULT_LIMIT
        : D1Cause.PROTOCOL;
    emitD1Error(emit, start, D1Phase.RESULT_UNAVAILABLE, cause);
    return d1ErrorResponse(structured, D1Phase.RESULT_UNAVAILABLE, cause);
  }
}
