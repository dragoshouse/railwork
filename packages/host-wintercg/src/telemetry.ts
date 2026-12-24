/**
 * Host-only observations. All outgoing fields are rebuilt from an explicit
 * allowlist so a structurally compatible input cannot smuggle request data.
 */
export type TelemetryOutcome = "ok" | "error";
export type TelemetryError = "binding" | "database" | "provider" | "timeout" | "cancelled" | "validation" | "runtime" | "unknown";

type Timing = { durationMs: number; outcome: TelemetryOutcome; error?: TelemetryError };

export type TelemetryEvent =
  | ({ kind: "request"; status?: number } & Timing)
  | ({ kind: "queue"; acknowledged?: number; retried?: number } & Timing)
  | ({ kind: "scheduled" } & Timing)
  | ({ kind: "d1"; rowsRead?: number; rowsWritten?: number; statements?: number } & Timing)
  | ({ kind: "kv" } & Timing)
  | ({ kind: "boot"; wasmMemoryBytes?: number } & Timing)
  | { kind: "resources"; wasmMemoryBytes: number };

export type TelemetrySink = (event: Readonly<TelemetryEvent>) => void | Promise<void>;
export type TelemetryEmitter = (event: TelemetryEvent) => void;

function count(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

function timing(event: Timing): Timing {
  const durationMs = typeof event.durationMs === "number" && Number.isFinite(event.durationMs) && event.durationMs >= 0
    ? event.durationMs
    : 0;
  if (event.outcome === "ok") return { durationMs, outcome: "ok" };

  let error: TelemetryError = "unknown";
  switch (event.error) {
    case "binding": case "database": case "provider": case "timeout": case "cancelled":
    case "validation": case "runtime": case "unknown":
      error = event.error;
  }
  return { durationMs, outcome: "error", error };
}

function sanitize(event: TelemetryEvent): TelemetryEvent | undefined {
  switch (event.kind) {
    case "request": {
      const status = count(event.status);
      return { kind: "request", ...timing(event), status: status !== undefined && status >= 100 && status <= 599 ? status : undefined };
    }
    case "queue":
      return { kind: "queue", ...timing(event), acknowledged: count(event.acknowledged), retried: count(event.retried) };
    case "scheduled":
      return { kind: "scheduled", ...timing(event) };
    case "d1":
      return { kind: "d1", ...timing(event), rowsRead: count(event.rowsRead), rowsWritten: count(event.rowsWritten), statements: count(event.statements) };
    case "kv":
      return { kind: "kv", ...timing(event) };
    case "boot":
      return { kind: "boot", ...timing(event), wasmMemoryBytes: count(event.wasmMemoryBytes) };
    case "resources": {
      const wasmMemoryBytes = count(event.wasmMemoryBytes);
      return wasmMemoryBytes === undefined ? undefined : { kind: "resources", wasmMemoryBytes };
    }
    default:
      return undefined;
  }
}

/** Returns no emitter when disabled. Call with optional chaining to skip event construction. */
export function createTelemetry(sink?: TelemetrySink): TelemetryEmitter | undefined {
  if (!sink) return undefined;
  return (event) => {
    try {
      const safe = sanitize(event);
      if (!safe) return;
      const result = sink(Object.freeze(safe));
      if (result !== undefined) void Promise.resolve(result).catch(() => {});
    } catch { /* telemetry cannot change the outcome of a runtime operation */ }
  };
}
