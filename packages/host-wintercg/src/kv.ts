import type { RailworkHostOptions, RailworkKVBinding } from "./jspi.js";
import type { TelemetryEmitter } from "./telemetry.js";

export interface LocalKvOptions {
  maxEntries?: number;
  maxValueBytes?: number;
  clock?: () => number;
}

export interface LocalKvEntry {
  v: Uint8Array;
  exp: number;
}

export const KV_GET_MISS = 0n;
export const KV_GET_UNCONFIGURED = 2n;
export const KV_GET_PROVIDER_ERROR = 3n;
export const KV_GET_INVALID = 4n;

export const KV_PUT_OK = 0;
export const KV_PUT_UNCONFIGURED = -2;
export const KV_PUT_PROVIDER_ERROR = -3;
export const KV_PUT_INVALID = -4;

const DELETE_TTL = 0xffffffff;
const MAX_KEY_BYTES = 512;
const DEFAULT_MAX_ENTRIES = 1024;
const DEFAULT_MAX_VALUE_BYTES = 1024 * 1024;
const bindingNamePattern = /^[A-Za-z_][A-Za-z0-9_]*$/;
const strictUtf8 = new TextDecoder("utf-8", { fatal: true });

function isKvBinding(value: unknown): value is RailworkKVBinding {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  return typeof candidate.get === "function"
    && typeof candidate.put === "function"
    && typeof candidate.delete === "function";
}

function isD1Binding(value: unknown): boolean {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  return typeof candidate.prepare === "function" && typeof candidate.batch === "function";
}

function decodeKvKey(raw: Uint8Array): string | undefined {
  if (raw.length === 0 || raw.length > MAX_KEY_BYTES) return undefined;
  try {
    return strictUtf8.decode(raw);
  } catch {
    return undefined;
  }
}

function positiveInt(value: unknown, fallback: number, label: string): number {
  if (value === undefined) return fallback;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`Invalid localKv ${label}`);
  }
  return value;
}

/**
 * Resolves explicit KV binding configuration from Worker `env`.
 * - Non-KV apps (neither `RAILWORK_KV_BINDING` nor `RAILWORK_KV`) start cleanly.
 * - If `RAILWORK_KV_BINDING` is declared, it must name a valid KV binding present on `env`.
 * - If `RAILWORK_KV` is present (and not `undefined`), it must implement get/put/delete.
 */
export function workerKvOptions(env: Record<string, unknown> | undefined): Pick<RailworkHostOptions, "kv"> {
  if (!env) return {};
  if (Object.hasOwn(env, "RAILWORK_KV_BINDING") && env.RAILWORK_KV_BINDING !== undefined) {
    const name = env.RAILWORK_KV_BINDING;
    if (typeof name !== "string" || !bindingNamePattern.test(name)) {
      throw new Error("Invalid Railwork KV binding declaration");
    }
    const binding = Object.hasOwn(env, name) ? env[name] : undefined;
    if (!isKvBinding(binding)) {
      throw new Error(`Missing or invalid required Railwork KV binding: ${name}`);
    }
    return { kv: binding };
  }
  if (Object.hasOwn(env, "RAILWORK_KV") && env.RAILWORK_KV !== undefined) {
    if (!isKvBinding(env.RAILWORK_KV)) {
      throw new Error("Missing or invalid required Railwork KV binding: RAILWORK_KV");
    }
    return { kv: env.RAILWORK_KV };
  }
  return {};
}

/**
 * Validates explicitly declared D1 bindings from Worker `env.RAILWORK_D1_BINDINGS`
 * (comma-separated binding names). No-op when omitted so non-D1 apps start cleanly.
 */
export function workerD1Options(env: Record<string, unknown> | undefined): void {
  if (!env || !Object.hasOwn(env, "RAILWORK_D1_BINDINGS") || env.RAILWORK_D1_BINDINGS === undefined) {
    return;
  }
  const raw = env.RAILWORK_D1_BINDINGS;
  if (typeof raw !== "string") {
    throw new Error("RAILWORK_D1_BINDINGS must be a string");
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("RAILWORK_D1_BINDINGS must not be empty");
  }
  const seen = new Set<string>();
  for (const part of trimmed.split(",")) {
    const name = part.trim();
    if (!bindingNamePattern.test(name)) {
      throw new Error("Invalid Railwork D1 binding declaration");
    }
    if (seen.has(name)) {
      throw new Error(`Duplicate Railwork D1 binding declaration: ${name}`);
    }
    seen.add(name);
    const binding = Object.hasOwn(env, name) ? env[name] : undefined;
    if (!isD1Binding(binding)) {
      throw new Error(`Missing or invalid required Railwork D1 binding: ${name}`);
    }
  }
}

export function createKvBridge(
  opts: Pick<RailworkHostOptions, "kv" | "localKv">,
  emit: TelemetryEmitter | undefined,
  pack: (bytes: Uint8Array) => bigint,
) {
  if (opts.kv !== undefined && !isKvBinding(opts.kv)) {
    throw new Error("Invalid Railwork KV binding supplied to host");
  }
  const remote = opts.kv;
  const localCfg = !remote && opts.localKv !== undefined ? opts.localKv : undefined;
  const localStore = localCfg ? new Map<string, LocalKvEntry>() : undefined;
  const maxEntries = localCfg ? positiveInt(localCfg.maxEntries, DEFAULT_MAX_ENTRIES, "maxEntries") : 0;
  const maxValueBytes = localCfg ? positiveInt(localCfg.maxValueBytes, DEFAULT_MAX_VALUE_BYTES, "maxValueBytes") : 0;
  const clock = localCfg?.clock ?? Date.now;
  if (localCfg && typeof clock !== "function") {
    throw new Error("Invalid localKv clock");
  }

  const now = () => (emit ? performance.now() : 0);

  const pruneExpired = (ts: number) => {
    if (!localStore) return;
    for (const [k, entry] of localStore) {
      if (entry.exp > 0 && ts >= entry.exp) localStore.delete(k);
    }
  };

  const get = async (rawKey: Uint8Array): Promise<bigint> => {
    const key = decodeKvKey(rawKey);
    if (key === undefined) {
      emit?.({ kind: "kv", outcome: "error", error: "validation", durationMs: 0 });
      return KV_GET_INVALID;
    }
    const start = now();
    if (remote) {
      try {
        const value = await remote.get(key, "arrayBuffer");
        emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
        return value === null || value === undefined ? KV_GET_MISS : pack(new Uint8Array(value));
      } catch {
        // Never fall back to memory or leak provider prose.
        emit?.({ kind: "kv", outcome: "error", error: "provider", durationMs: now() - start });
        return KV_GET_PROVIDER_ERROR;
      }
    }
    if (localStore) {
      const ts = clock();
      const entry = localStore.get(key);
      if (!entry || (entry.exp > 0 && ts >= entry.exp)) {
        if (entry) localStore.delete(key);
        emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
        return KV_GET_MISS;
      }
      emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
      return pack(entry.v);
    }
    emit?.({ kind: "kv", outcome: "error", error: "binding", durationMs: now() - start });
    return KV_GET_UNCONFIGURED;
  };

  const put = async (rawKey: Uint8Array, value: Uint8Array, ttl: number): Promise<number> => {
    const key = decodeKvKey(rawKey);
    if (key === undefined) {
      emit?.({ kind: "kv", outcome: "error", error: "validation", durationMs: 0 });
      return KV_PUT_INVALID;
    }
    const start = now();
    // Wasm i32 parameters cross into JS as signed 32-bit ints; u32::MAX arrives as -1.
    const ttlU32 = ttl >>> 0;
    const isDelete = ttlU32 === DELETE_TTL;
    if (remote) {
      try {
        if (isDelete) {
          await remote.delete(key);
        } else {
          await remote.put(key, value, ttlU32 >= 60 ? { expirationTtl: ttlU32 } : undefined);
        }
        emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
        return KV_PUT_OK;
      } catch {
        // Never fall back to memory or leak provider prose.
        emit?.({ kind: "kv", outcome: "error", error: "provider", durationMs: now() - start });
        return KV_PUT_PROVIDER_ERROR;
      }
    }
    if (localStore) {
      if (isDelete) {
        localStore.delete(key);
        emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
        return KV_PUT_OK;
      }
      if (value.length > maxValueBytes) {
        emit?.({ kind: "kv", outcome: "error", error: "validation", durationMs: now() - start });
        return KV_PUT_INVALID;
      }
      const ts = clock();
      if (!localStore.has(key) && localStore.size >= maxEntries) {
        pruneExpired(ts);
        if (localStore.size >= maxEntries) {
          emit?.({ kind: "kv", outcome: "error", error: "validation", durationMs: now() - start });
          return KV_PUT_INVALID;
        }
      }
      localStore.set(key, { v: value.slice(), exp: ttlU32 > 0 ? ts + ttlU32 * 1000 : 0 });
      emit?.({ kind: "kv", outcome: "ok", durationMs: now() - start });
      return KV_PUT_OK;
    }
    emit?.({ kind: "kv", outcome: "error", error: "binding", durationMs: now() - start });
    return KV_PUT_UNCONFIGURED;
  };

  return { get, put, localStore };
}
