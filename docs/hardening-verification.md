# Universal hardening candidate verification

Implementation candidate: `476223323061976d4b641995f5956b7e0aec4861`, based on upstream `165c873`. No release or production deployment is represented by this record. Build artifacts contain synthetic data only.

## Decisions

| Area | What changed and why |
| --- | --- |
| RW01: D1 precision | Reject unsafe JavaScript integers and invalid metadata instead of silently rounding; preserve ordinary numbers and offer exact text. The old host decoded 9,007,199,254,740,993 as 9,007,199,254,740,992. |
| RW02: public D1 API | Reuse the ABI codec from a Ruby client and the Rails adapter. New opt-in wire modes return per-statement metadata; legacy modes keep the same successful frame. Submit batches once, without assuming interrupted writes failed. |
| RW03: bindings | Configure immutable named clients, resolve only the requested Worker binding, and reject cross-binding batches before dispatch. The reading-list and inventory examples use the same API with unrelated data. |
| RW04: HTTP | Keep the isolate mutex and Rust guard while preserving Rack body cleanup, HEAD and bodyless statuses, separate cookies, binary data, configurable body bounds, and outbound deadlines. Streaming through the Ruby runtime is not implemented. |
| RW05: background | Default to explicit queue bindings, acknowledge only successful jobs, and separate scheduled events from broker payloads. In-memory capture requires explicit local settings. |
| RW06: crypto | Use the platform Web Crypto provider and native OS entropy; refuse application entropy during snapshot. Test known answers and preserve the existing Wasm crypto ABI. |
| RW07: telemetry | Optional per-host sink with allowlisted outcomes and counters; no bodies, queries, identifiers or error text. Document pairing requirements and rollback. |

## Evidence

- Rust workspace: **40 passed**. TypeScript workspace and generated ABI checks passed. Locked-toolchain JavaScript suite: **23 passed**. Ruby numeric/frame regressions, **6 HTTP tests**, **4 background tests**, and touched Ruby syntax checks passed.
- Fresh Cloudflare-target Wasm build, build hygiene with dummy secret canaries, and full local workerd integration passed. The cross-binding test returned **12/12** exact responses on the same isolate after a failing batch rolled back; mixed D1/PostgreSQL JSPI tests returned **10/10**. Local D1 is Miniflare-backed; PostgreSQL, MongoDB and Firebase upstreams are simulated. Queue ack/retry and rejection of the public queue route passed. Dedicated fresh HTTP smoke also passed.
- `railwork doctor` passed with the known transitive Nokogiri warning. The two standalone app examples have valid Ruby syntax; the integrated fixture exercises both domains through the public API, not separate deployments.
- Wasm SHA-256: `838e5ed9e06684d7a83d0ba0d8cbbccdce126e38e9a31419f39c3e6a38efb70b`.

| Local workerd gate | Verified v0.2 reference | Candidate | Ceiling |
| --- | ---: | ---: | ---: |
| Pruned Wasm | 11.00 MiB | 11.02 MiB | <25 MiB |
| Median isolate cold startup | 12 ms | 12 ms (13/9/12 ms) | <25 ms |
| Estimated linear memory plus JS heap | 19.99 MB | 20.14 MB | <128 MB |

The startup probe measures isolate initialization, not client time-to-first-byte; the estimate does not include the entire workerd process. See [D1](d1.md), [HTTP](http.md), [background](background.md), [crypto](cryptography.md), [telemetry](observability.md), and [upgrade/rollback](upgrading.md).

## Release judgment

Treat this as a later minor prerelease candidate, separate from 0.2.1. Error handling and required queue bindings change intentionally, and the new public D1 modes require a matching host. Local fixture success does not certify arbitrary Rails apps, production traffic, remote database latency or live Cron/DLQ delivery. Queue jobs remain at-least-once. Track load latency independently of the cold-start budget before promotion.

## Concurrent-request latency

Four sequential local runs, with order reversed on the second pair. Each run used one warmed isolate, 18 rounds, 12 followers per mixed burst, and an injected 100 ms delay in a D1 call. All **1,800** measured responses passed. Peak overlap was 13 HTTP requests and one active D1 call per isolate.

| p95 for followers behind slow D1 | Pair 1: v0.2 → candidate | Pair 2: candidate → v0.2 |
| --- | ---: | ---: |
| Health | 142.72 → 236.28 ms | 192.25 → 238.35 ms |
| D1 read | 140.09 → 229.83 ms | 185.61 → 235.63 ms |

The second run in each pair had worse tail latency. The direction flipped when order changed, so these results do not isolate a performance regression or prove parity. Both builds still serialize work behind slower D1 calls. See the [full percentiles and artifact hashes](benchmarks/hardening-workerd.json). This is a local contention test, not production latency.
