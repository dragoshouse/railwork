# Host observability

Telemetry is opt-in. The host helper takes an optional sink and returns no emitter if disabled; callers use optional chaining so they do not construct events when disabled. Send only the allowlisted fields:

| Kind | Extra fields |
| --- | --- |
| request | HTTP status |
| d1 | statements, rows read, rows written |
| kv | none |
| queue | acknowledged and retried message counts |
| scheduled | none |
| boot | Wasm linear memory bytes, if available |
| resources | Wasm linear memory bytes |

All except `resources` carry duration in milliseconds and outcome. For failures, supply one coarse, constant error category: `binding`, `database`, `provider`, `timeout`, `cancelled`, `validation`, `runtime`, or `unknown`. Never derive categories from error text. Omit unavailable counts rather than recording zero. Linear-memory bytes are not isolate RSS or JavaScript-heap size.

The host should start timers with a monotonic clock. Emit in the operation's existing completion or failure path, not during retries or body iteration, and never use telemetry to decide whether to retry. For example, a host integrating the helper can do:

```ts
const emit = createTelemetry(sink);
const start = emit ? performance.now() : 0;
// After a database call returns:
emit?.({ kind: "d1", durationMs: performance.now() - start,
  outcome: "ok", rowsRead: result.meta?.rows_read });
```

The emitter reconstructs records and strips unknown fields at runtime. There is no path, URL, binding name, SQL, parameter, row value, payload, credential, or exception message. A sink may still correlate timing with external data; configure it only in trusted host code. Use a fast, bounded sink; the helper does not queue or await deliveries and it swallows sink failures. If guaranteed delivery is needed, implement that in the sink, not in the runtime's request path.

Run `pnpm --filter @railwork/host-wintercg build` and `node --test packages/host-wintercg/test/telemetry.test.mjs` from the repository root.
