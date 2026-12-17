import type { RailworkHostOptions, RailworkQueueBatch, RailworkQueueBinding } from "./jspi.js";

import type { TelemetrySink } from "./telemetry.js";
const namePattern = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/;
export function workerQueueOptions(env: Record<string, unknown>): Pick<RailworkHostOptions, "queues"> {
  const queues: Record<string, RailworkQueueBinding> = Object.create(null);
  const bind = (alias: string, name: string) => {
    if (!namePattern.test(alias) || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) throw new Error("Invalid Railwork queue declaration");
    if (Object.hasOwn(queues, alias)) throw new Error("Duplicate Railwork queue declaration");
    const binding = Object.hasOwn(env, name) ? env[name] : undefined;
    if (!binding || typeof binding !== "object" || typeof (binding as RailworkQueueBinding).send !== "function") {
      throw new Error(`Missing required Railwork queue binding: ${name}`);
    }
    queues[alias] = binding as RailworkQueueBinding;
  };
  const configuration = env.RAILWORK_QUEUES;
  if (configuration !== undefined && typeof configuration !== "string") throw new Error("RAILWORK_QUEUES must be a string");
  for (const entry of (configuration ?? "").split(",").map((s) => s.trim()).filter(Boolean)) {
    const declaration = entry.split("=");
    if (declaration.length !== 2) throw new Error("Expected alias=BINDING in RAILWORK_QUEUES");
    bind(declaration[0].trim(), declaration[1].trim());
  }
  if (Object.hasOwn(env, "RAILWORK_QUEUE") && !Object.hasOwn(queues, "default")) bind("default", "RAILWORK_QUEUE");
  return { queues: Object.freeze(queues) };
}

export function queueProducer(opts: RailworkHostOptions, pending: Array<{ queue: string; payload: string }>) {
  const { localQueueBindings = [] } = opts;
  const queues = new Map(Object.entries(opts.queues ?? {}));
  const local = new Set(localQueueBindings);
  return async (queue: string, payload: string): Promise<number> => {
    if (!namePattern.test(queue)) return -1;
    const binding = queues.get(queue);
    if (binding) {
      try { await binding.send(payload); return 0; } catch { return -1; }
    }
    if (!local.has(queue) || pending.length >= 1024) return -1;
    pending.push({ queue, payload });
    return 0;
  };
}

export async function consumeQueue(batch: RailworkQueueBatch, dispatch: (body: unknown) => Promise<boolean>, emit?: TelemetrySink) {
  for (const msg of batch.messages) {
    const start = emit ? performance.now() : 0;
    let ok = false;
    try { ok = await dispatch(msg.body); } catch { /* The broker owns retries. */ }
    if (ok) msg.ack(); else msg.retry();
    emit?.({ kind: "queue", durationMs: performance.now() - start, outcome: ok ? "ok" : "error", acknowledged: ok ? 1 : 0, retried: ok ? 0 : 1 });
  }
}
