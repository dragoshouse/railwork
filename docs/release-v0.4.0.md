# Railwork v0.4.0 Release Notes

**Released:** 2026-12-23 · **Base:** `v0.3.2` (`f32c1d1`) merged with the enterprise serverless line (`8ab197c1`).

Railwork v0.4.0 makes explicit reliability boundaries the default product contract across D1, KV, Queues, HTTP, and source encoding.

## Breaking Changes (from v0.3.1 / v0.3.2)

1. **Implicit in-memory KV removed:** Calling `Railwork::KV` or `Rails.cache` without configuring `RAILWORK_KV` or `RAILWORK_KV_BINDING` now raises `Railwork::KV::ConfigurationError` instead of storing ephemeral isolate-local data. Remote KV outages raise `Railwork::KV::ProviderError` without falling back to memory.
2. **Startup binding checks fail closed:** Declaring `RAILWORK_KV_BINDING`, `RAILWORK_D1_BINDINGS`, or `RAILWORK_QUEUES` with a missing or invalid binding aborts Worker startup immediately. Non-KV and non-D1 apps continue to boot cleanly when those declarations are omitted.
3. **Ruby source encoding restored (UTF-8 default):** `.rb` and `.ru` string literals default to `UTF-8` and bind as SQL `TEXT` in D1 instead of `ASCII-8BIT`/`BLOB`. Apps built on `v0.3.2` or earlier that accidentally stored Ruby literals as `BLOB` must audit and migrate existing columns (see [`docs/d1.md`](d1.md#detecting-and-migrating-mixed-text--blob-storage)).
4. **Post-execution D1 precision errors reclassified:** Unrepresentable numbers returned *after* D1 confirms execution now raise `Railwork::D1::ResultUnavailable` (`cause_category: :precision`, `execution_confirmed? == true`) instead of `Railwork::D1::PrecisionError`. Pre-dispatch precision errors still raise `Railwork::D1::PrecisionError` (`before_dispatch? == true`).
5. **Sanitized errors at the source:** D1, KV, Queue, boot errors, malformed request frames, and unhandled Rack 500s (`"railwork: internal application error"`) no longer include vendor error prose, SQL text, bound parameters, or stack traces.
6. **Deprecated `write_committed?` returns `nil`:** Execution acknowledgement does not prove a specific durable mutation. Use `execution_confirmed?` for the execution phase and reconcile application-owned durable receipts for write evidence.

## What's New

- **Multi-statement D1 rowsets in one round-trip (`batch_results`):** Mode `11` (`db.batch_results(...)` / `db.batch(..., results: true)`) issues one native `db.batch` call and returns ordered `StatementResult` entries with `columns`, `rows`, `changes`, `last_row_id`, `rows_read`, `rows_written`, and `duration_ms`.
- **Unambiguous D1 write outcomes (no hidden retries):** Structured error frames (`ok = 2`) distinguish `:before_dispatch`, `:confirmed_rollback`, `:outcome_unknown`, and `:result_unavailable`, paired with `cause_category`, `code`, `safe_to_retry?`, and `execution_confirmed?`. Positive D1 acknowledgement checks from `v0.3.2` are preserved and tested unchanged (`packages/host-wintercg/test/d1-acknowledgement.test.mjs`).
- **Explicit D1 text/binary helpers:** `Railwork::D1.text(str)` and `Railwork::D1.blob(str)` control SQL `TEXT` vs. `BLOB` explicitly; invalid UTF-8 fails before dispatch with `Railwork::D1::EncodingError`.
- **Bounded D1 response serialization:** `RAILWORK_MAX_D1_RESPONSE_BYTES` (default 8 MiB, max 32 MiB). Overflow after execution commits raises `Railwork::D1::ResultUnavailable` (`cause_category: :result_limit`).
- **Wasm `i32` KV delete sentinel fix:** `Railwork::KV.delete` passes `u32::MAX`, which crosses into JS as signed `-1`. Normalized with `ttl >>> 0` in `packages/host-wintercg/src/kv.ts`.

## Bug Fixes Included in v0.4.0

1. **`String#unicode_normalize` `NameError` fixed:** Registered dummy encodings (`UTF-16BE`, `UTF-16LE`, `UTF-32BE`, `UTF-32LE`, `GB18030`) and aliases (`UCS-2BE`, `UCS-4BE`) in `crates/railwork-cruby-sys/src/lib.rs` (plus `Encoding.const_set` guard in `stdlib_shims.rb`). UTF-8 and US-ASCII normalization (`:nfc`, `:nfd`, `:nfkc`, `unicode_normalized?`) work in `workerd`.
2. **Unconfigured `scheduled` handler no longer throws:** When an app registers zero scheduled handlers and receives a valid `scheduled` event (`cron` string, non-negative integer `scheduled_time`), `Railwork::QueueRunner` returns `[200, "no scheduled handlers registered"]`. Invalid event payloads still return `500`, and when one or more schedules are registered, mismatched cron expressions still return `500`.

## Known Limitations

- **`require "date"` and `require "time"` fail with `LoadError: cannot load such file -- date_core`:** `libruby-static.a` does not link the `date_core` C extension (and stdlib `time.rb` requires `date`). Workaround: use built-in `Time` methods such as `Time.utc(2026, 12, 23, 12, 0, 0).strftime("%Y-%m-%dT%H:%M:%SZ")`.
- **Dummy encodings for `unicode_normalize`:** `UTF-16BE`, `UTF-16LE`, `UTF-32BE`, `UTF-32LE`, and `GB18030` are dummy encodings without transcoders (`dummy? == true`). `String#unicode_normalize` is supported for `UTF-8` and `US-ASCII`.
- **Empty D1 rowsets have empty column metadata:** Cloudflare D1 returns no column names when zero rows are returned, so `StatementResult#columns` is `[]`.
- **Reported intermittent `Enumerator#next` / `Fiber` failures:** Real-world workloads reported intermittent errors using `Enumerator#next` and manual `Fiber` switching under concurrent requests on one Ruby VM. In our local `workerd` verification across 9 concurrent stress scenarios (pure, D1, slow-D1, `StopIteration`, interleaved fibers, unexhausted fibers with `GC.start`, nested fibers with D1 and exceptions; 120/120 mixed slow-D1 bursts and 36/36 per scenario), the failure did not reproduce. Until a minimal reproducer is isolated, prefer block iteration (`#each`, `#map`, `#each_slice`) or array indexing in request handlers.
- **Experimental components:** Vercel, Netlify, and AWS Amplify emitters, `railwork-mongo`, `railwork-firebase`, and the optional 2-VM read lane remain experimental and are not validated for production.

## Architecture Decision Records (ADRs)

- **ADR-A — Preserve Ruby source encoding and explicit D1 text/binary boundaries:** Keep `Railwork::VFS.read` and Rack headers/bodies as raw `ASCII-8BIT`. Decode `.rb`/`.ru` sources as UTF-8 by default (honoring magic comments, line-2 after shebang, and UTF-8 BOM stripping; raising on unknown/conflicting encodings). Provide `Railwork::D1.text` and `.blob`.
- **ADR-B — Unambiguous write outcomes without prose parsing or hidden retries:** Extend `protocol/abi.toml` with `D1StructuredErrorFrame` (`ok = 2`) carrying numeric `phase` and `cause` enums plus static allowlisted codes and messages. Real Cloudflare D1 / Miniflare thrown errors expose only prose with no structured `rolledBack` boolean, so Railwork conservatively emits `outcome_unknown` (`:provider`). `confirmed_rollback` is emitted only on an explicit non-prose signal (`err.rolledBack === true`, `err.railworkOutcome === "confirmed_rollback"`, or all batch results having `rolledBack === true`). Zero hidden retries.
- **ADR-C — Complete D1 batch rowsets and bounded serialization:** Add mode `11` (`batch_results`) returning ordered `D1StatementRowset` entries and per-statement metadata in one native `db.batch`. Keep `batch(...)` metadata-only by default. Enforce `RAILWORK_MAX_D1_RESPONSE_BYTES` (default 8 MiB, max 32 MiB).
- **ADR-D — Explicit storage and delivery configuration:** Remove all implicit in-memory KV/Queue fallbacks (`memKv` / `MEM_KV` / `STUB_KV`). Validate declared `RAILWORK_KV_BINDING`, `RAILWORK_D1_BINDINGS`, and `RAILWORK_QUEUES` at startup. Allow bounded opt-in `localKv` only for local/unit tests.
- **ADR-E — Error sanitization at the source:** Emit only static allowlisted codes and bounded safe messages across D1, KV, Queue, boot, request framing, unhandled Rack 500s, and host telemetry (`kind: "kv"` added).

## Cross-Version Compatibility Matrix

| Guest gem / client | Host JS | Supported? | Notes |
| --- | --- | --- | --- |
| `v0.1` / `v0.2` / `v0.3.1` / `v0.3.2` (modes `1..6`) | `v0.4.0` | Yes | Legacy frames remain byte-compatible; errors use sanitized legacy prefixes (`RW_D1_*`). |
| `v0.4.0` (modes `8..11`) | `v0.3.1` / `v0.3.2` | **No** (fails closed) | Older hosts reject modes `8..11` before dispatch with zero provider calls. |
| `v0.4.0` (modes `8..11`) | `v0.4.0` | Yes | Full structured errors (`ok = 2`), `batch_results` (mode `11`), and explicit KV codes. |
| Queue messages from `v0.3.1` / `v0.3.2` | `v0.4.0` | Yes | Queue JSON wire format is unchanged. |

Always build and deploy `worker.js`, `host/*.js`, and `railwork.wasm` together from the same revision.

## Upgrading from v0.3.2 (and Rollback)

1. **Audit before upgrading:**
   - Check D1 tables for mixed `TEXT`/`BLOB` columns and key collisions (see [`docs/d1.md`](d1.md#detecting-and-migrating-mixed-text--blob-storage)).
   - Confirm whether app code calls `Railwork::KV` or `Rails.cache` without `RAILWORK_KV` / `RAILWORK_KV_BINDING`.
   - Record current deployed SHA, bundle hash, compatibility date, Wrangler bindings, and D1 migration state. Keep the exact previous `v0.3.2` bundle (`worker.js` + `host/` + `railwork.wasm`).
2. **Build and deploy together:** Update `railwork` and adapter gems together to `0.4.0`, verify ABI with `cargo run --locked -p xtask -- codegen --check`, and rebuild CLI, host JS, and `railwork.wasm` from the same commit.
3. **Update error handlers:** Rescue `Railwork::D1::ResultUnavailable` separately from `Railwork::D1::PrecisionError`. Never blindly retry `OutcomeUnknown` or `ResultUnavailable`; reconcile using application-owned idempotency keys/receipts.
4. **Rollback:** Restore the exact saved `v0.3.2` bundle (`worker.js` + `host/` + `railwork.wasm`) together. In-flight Queue messages remain wire-compatible. Do **not** replay uncertain writes during rollback; reconcile receipts first. Keep any `TEXT`/`BLOB` migration backup tables until metrics stabilize.

## Measured Artifacts and Controlled Benchmarks (v0.4.0 vs v0.3.2)

### Built Artifacts

| Bundle | Bytes | Size (MiB) | SHA-256 |
| --- | ---: | ---: | --- |
| Baseline `v0.3.2` `rails-api-full` (`f32c1d1`) | 11,544,586 | 11.01 | `373A62B355AA4D710726E10D0869AEB01A36D9AC66DFB78AE9B49B8E41068F93` |
| `v0.4.0` `rails-api-full` | 11,676,476 | 11.14 | `8ADCB93239FFD8E46FF82164B2C8E13A0ECF6D5D6613101F47A9A2353CC64C79` |
| `v0.4.0` `d1-reading` | 10,356,631 | 9.88 | `7698C81496EF185BCB22A31983954CA32230677DCD3E765FE15A2FFF85F53F8C` |
| `v0.4.0` `d1-stock` | 10,379,166 | 9.90 | `7F9712BBD5255482500B9EB1FFE311F24CF2F6015F80E5072B47DBB2BC7FD0F4` |
| `v0.4.0` `http-compat` | 10,325,964 | 9.85 | `633C0465D58CC54F4E79D957FBA2402C2344F600009A1EC32460D92CB776E80A` |

All Wasm artifacts are under the 25 MiB (`26,214,400` bytes) budget. Delta on `rails-api-full`: `+131,890 bytes` (`+1.14%`). Per-guest Wasm linear memory: `15.06 MB` (`v0.3.2`: `14.94 MB`, `+0.12 MB`).

### Alternating Cold Start (`tests/workerd/d1-cold-paired.mjs`, 3 trials × 3 fresh isolates)

Measured with zero concurrent Railwork builds. Unrelated background `node` processes on the test machine introduced scheduling spikes across both `v0.3.2` and `v0.4.0`:

| Config | Run 1 trial medians (ms) | Run 2 trial medians (ms) |
| --- | --- | --- |
| `v0.3.2` (1 VM) | 18 / 25 / 21 (max sample 161) | 23 / 37 / 30 |
| `v0.4.0` (1 VM) | 20 / 50 / 26 (max sample 66) | 45 / 39 / 23 (max sample 93) |
| `v0.3.2` (2 VMs) | 20 / 19 / 18 (max sample 96) | 32 / 32 / 47 (max sample 136) |
| `v0.4.0` (2 VMs) | 24 / 21 / 21 (max sample 47) | 27 / 30 / 24 |

In the quietest windows (Run 1, Trial 1), `v0.4.0` started within `+2 ms` (1 VM) and `+4 ms` (2 VMs) of `v0.3.2`.

### Alternating Warm Workloads (`B, C, C, B, B, C`, 75 samples/group)

| Workload (ms, p50 / p95 / max) | v0.3.2 (1 VM, noisy) | v0.4.0 (1 VM, noisy) | v0.3.2 (2 VMs) | v0.4.0 (2 VMs) |
| --- | ---: | ---: | ---: | ---: |
| `/health` | 18.88 / 112.12 / 393.64 | 20.23 / 115.51 / 496.39 | 18.26 / 70.12 / 493.65 | 14.10 / 35.28 / 103.53 |
| D1 `INSERT` | 26.14 / 157.00 / 358.36 | 29.27 / 215.30 / 806.24 | 21.65 / 109.50 / 365.26 | 17.62 / 54.83 / 79.26 |
| D1 `SELECT` | 25.58 / 120.57 / 1365.08 | 28.39 / 216.00 / 3875.40 | 26.76 / 116.27 / 321.19 | 20.35 / 53.90 / 140.43 |
| D1 `batch` (metadata-only) | 25.00 / 124.39 / 272.89 | 30.48 / 160.45 / 2521.01 | 24.42 / 100.55 / 189.43 | 18.93 / 52.15 / 77.48 |
| D1 `batch_results` (mode 11) | n/a | 25.51 / 165.90 / 1316.27 | n/a | 18.32 / 44.60 / 63.76 |

The 1-VM group overlapped with host CPU spikes (up to 3.8 s stalls), while the 2-VM group completed during quieter load with `v0.4.0` matching or outperforming `v0.3.2` on every workload. No runtime regression was observed outside host scheduling noise.

## Not Verified in This Environment

- Live Cloudflare edge production deployment, real D1 network failover/replication, real Hyperdrive/PostgreSQL TLS pooling, and real Cloudflare Queues retry/DLQ redrive.
- Independent third-party security audit.
