# Railwork v0.4.0 Release Notes & Architecture Decision Records

> **Status:** Local release candidate on branch `hardening/enterprise-serverless` (base `35bf4e26196b4b42ceb7b37cf3e99a79a5065b31`, `v0.3.1`). **Not published, tagged, or deployed.**
>
> **Recommended version:** `v0.4.0` (minor bump; introduces explicit fail-closed configuration and structured error semantics).

## Architecture Decision Records (ADRs)

### ADR-A — Preserve Ruby source encoding and explicit D1 text/binary boundaries
- **Root cause:** `Railwork::VFS.read` returns raw `ASCII-8BIT` bytes. Previously `Railwork::RackBridge.load_config_ru` and `read_app_file` passed those raw bytes straight to `eval`, causing Ruby string literals to carry `ASCII-8BIT` encoding, which `railwork-d1` encoded as SQL `BLOB` (wire tag `4`).
- **Decision:** Keep `Railwork::VFS.read` and Rack headers/bodies as raw `ASCII-8BIT` bytes. Restore Ruby source-encoding rules (UTF-8 default, magic comments including Emacs `-*- coding: ... -*-`, line-2 after shebang, UTF-8 BOM stripping, explicit errors on unknown/conflicting encodings) in `Railwork::RackBridge.decode_ruby_source` / `read_ruby_source` for `.rb` and `.ru` files (including Wizer preload). Add explicit `Railwork::D1.text(str)` and `Railwork::D1.blob(str)` helpers; reject invalid UTF-8 with `Railwork::D1::EncodingError` / `ValidationError` before dispatch.

### ADR-B — Unambiguous write outcomes without prose parsing or hidden retries
- **Root cause:** Both pre-dispatch parameter validation and post-execution response decoding raised `Railwork::D1::PrecisionError`, discarding whether D1 had already executed the write. Post-dispatch failures also included vendor error text (`RW_D1_OUTCOME_UNKNOWN: <provider prose>`).
- **Decision:** Extend the D1 wire ABI (`protocol/abi.toml`) with `D1StructuredErrorFrame` (`ok = 2`) carrying numeric `phase` and `cause` enums plus static allowlisted `code` and safe `message`.
  - Phases: `before_dispatch` (1), `confirmed_rollback` (2), `outcome_unknown` (3), `result_unavailable` (4).
  - Causes: `binding`, `validation`, `precision`, `constraint`, `result_limit`, `protocol`, `provider`, `cancelled`, `unknown`.
  - Real Cloudflare D1 / Miniflare thrown errors expose only prose (`D1_ERROR: ...`) with no structured `rolledBack` boolean; Railwork **never** branches on vendor prose and conservatively emits `outcome_unknown` (`cause_category: :provider`). `confirmed_rollback` (`Railwork::D1::RollbackError`) is emitted only when a provider supplies an explicit non-prose rollback signal (`err.rolledBack === true`, `err.railworkOutcome === "confirmed_rollback"`, or all batch results have `rolledBack === true`).
  - Zero hidden retries anywhere in JS or Ruby.

### ADR-C — Complete D1 batch rowsets and bounded serialization
- **Decision:** Add mode `11` (`batch_results` / `batch(..., results: true)`) returning ordered `D1StatementRowset` entries plus per-statement metadata in ONE native `db.batch` call. Keep `batch(...)` metadata-only by default. Validate all statements and bindings before dispatch. Bound response serialization via `RAILWORK_MAX_D1_RESPONSE_BYTES` (default 8 MiB, max 32 MiB); exceeding it after execution succeeds raises `Railwork::D1::ResultUnavailable` with `cause_category: :result_limit` (`execution_confirmed? == true`).
- **Known platform caveat:** D1 returns no column names for empty resultsets, so `StatementResult#columns` is `[]` when zero rows are returned.

### ADR-D — Explicit storage and delivery configuration (no silent fallbacks)
- **Root cause:** `packages/host-wintercg/src/index.ts`, `crates/railwork-core/src/ext/edge.rs`, and `crates/railwork-core/src/host_stubs.rs` previously fell back to implicit per-isolate in-memory KV maps (`memKv` / `MEM_KV` / `STUB_KV`).
- **Decision:** Remove all implicit in-memory KV stores. Introduce `packages/host-wintercg/src/kv.ts` (`workerKvOptions`, `workerD1Options`, `createKvBridge`).
  - Non-KV and non-D1 apps boot cleanly when those bindings are omitted.
  - Declared `RAILWORK_KV_BINDING`, `RAILWORK_D1_BINDINGS`, or `RAILWORK_QUEUES` missing or invalid at startup fail closed immediately.
  - Unconfigured `Railwork::KV` raises `Railwork::KV::ConfigurationError` (never a miss, never memory).
  - Remote KV outages raise `Railwork::KV::ProviderError` with sanitized text and never fall back to memory.
  - `ActiveSupport::Cache::RailworkStore` propagates `ConfigurationError` and `ProviderError` instead of converting them into cache misses.
  - Local/unit tests may explicitly opt into bounded `localKv: { maxEntries, maxValueBytes, clock }` (off by default, never used on remote provider outage).

### ADR-E — Error sanitization at the source
- **Decision:** Emit only static allowlisted codes and bounded safe messages across D1 (`SAFE_ERRORS`), KV (numeric wire codes `0/2/3/4` and `0/-2/-3/-4`), Queue, boot errors, malformed request frames, unhandled Rack 500s (`"railwork: internal application error"`), and host telemetry (`kind: "kv"` added with strict allowlist).

## Breaking / Behavioral Changes from v0.3.1

1. **Implicit in-memory KV removed:** Apps calling `Railwork::KV` or `Rails.cache` without configuring `RAILWORK_KV` or `RAILWORK_KV_BINDING` now raise `Railwork::KV::ConfigurationError` instead of silently storing ephemeral isolate-local data.
2. **Ruby source encoding restored:** `.rb`/`.ru` string literals default to `UTF-8` and bind as SQL `TEXT` instead of `BLOB`. Apps that previously relied on accidental `BLOB` storage in D1 must audit and migrate existing rows (see [`docs/d1.md`](d1.md#detecting-and-migrating-mixed-text--blob-storage)).
3. **Post-execution precision errors reclassified:** Unrepresentable numbers returned *after* execution succeeds now raise `Railwork::D1::ResultUnavailable` (`cause_category: :precision`, `execution_confirmed? == true`) instead of `Railwork::D1::PrecisionError`. Pre-dispatch precision errors still raise `Railwork::D1::PrecisionError` (`before_dispatch? == true`).
4. **Sanitized errors:** Uncaught Rack 500s, boot errors, malformed frames, D1 errors, and KV errors no longer include vendor prose, SQL text, bound parameters, or stack traces.
5. **Startup binding checks:** Setting `RAILWORK_KV_BINDING` or `RAILWORK_D1_BINDINGS` causes Worker startup to fail immediately if any declared binding is missing or malformed.

## Cross-Version Compatibility Matrix

| Guest gem / client | Host JS | Supported? | Notes |
| --- | --- | --- | --- |
| `v0.1` / `v0.2` / `v0.3.1` (modes `1..6`) | `v0.4.0` | Yes | Legacy request frames remain byte-compatible. Errors are returned using sanitized legacy prefixes (`RW_D1_*`). |
| `v0.4.0` (modes `8..11`) | `v0.3.1` | **No** (fails closed) | `v0.3.1` rejects modes `8..11` before dispatch with an error; never silently misinterprets them. |
| `v0.4.0` (modes `8..11`) | `v0.4.0` | Yes | Full structured errors (`ok = 2`), batch rowsets (mode `11`), and explicit KV status codes. |
| Queue messages from `v0.3.1` | `v0.4.0` | Yes | Queue dispatch JSON wire format is unchanged; in-flight jobs remain readable across upgrade/rollback. |

Always build and deploy the Worker entry (`worker.js`), host JS modules (`host/*.js`), and `railwork.wasm` together from the same revision.

## Upgrade & Rollback Checklist

1. **Pre-upgrade audit:**
   - Check D1 tables for mixed `TEXT`/`BLOB` columns and key collisions (see [`docs/d1.md`](d1.md)).
   - Verify whether any app code calls `Railwork::KV` or `Rails.cache` without a declared `RAILWORK_KV` / `RAILWORK_KV_BINDING`.
   - Record current deployed revision, bundle hash, compatibility date, Wrangler bindings, and D1 migration state.
2. **Deploy together:** Build CLI, host JS, and `railwork.wasm` from the same commit; regenerate/verify ABI with `cargo run --locked -p xtask -- codegen --check`.
3. **Update error handlers:** Rescue `Railwork::D1::ResultUnavailable` separately from `Railwork::D1::PrecisionError`; never blindly retry `OutcomeUnknown` or `ResultUnavailable`.
4. **Rollback safety:**
   - Restoring the exact previous `v0.3.1` bundle (`worker.js` + `host/` + `railwork.wasm`) is wire-compatible with in-flight Queue jobs.
   - Do **not** replay uncertain writes during rollback; reconcile them via application-owned idempotency keys/receipts first.
   - Keep any `TEXT`/`BLOB` migration backup tables until production metrics stabilize.

## Verification Summary & Controlled Performance Results

### Built Artifacts & SHA-256 Digests

| Bundle | Bytes | Size (MiB) | SHA-256 |
| --- | ---: | ---: | --- |
| Baseline `rails-api-full` (`35bf4e2`) | 11,512,251 | 10.98 | `1C03100C4BCDAC25C0265E37936DC23724B17FAB977A50FE34B1404918D93656` |
| Candidate `rails-api-full` | 11,692,573 | 11.15 | `D1AAEB5A91494C4EF46945E1B3A2B91DDF4A27D922F1F6975A8A1341C9123265` |
| Candidate `d1-reading` | 10,372,819 | 9.89 | `FB619F3B7DB0EAF7173A4C7AF0514D804EFD7E3FCE8FFC5570DE3913AF20D72E` |
| Candidate `d1-stock` | 10,366,167 | 9.89 | `EF898D70819D3E6D361EDD2E15F042BE6829B8798F1A422F9F46D4CA23F7BE80` |
| Candidate `http-compat` | 10,300,991 | 9.82 | `9465A863EC863E51D60E2843BF576D07357C29E04D9F84ADBA667886B4C17FFF` |

All Wasm artifacts are under the 25 MiB (`26,214,400` bytes) budget. Delta on `rails-api-full` is `+180,322` bytes (`+1.57%`), including the new structured ABI, batch rowsets, explicit KV bridge, source-encoding decoder, and `enterprise_controller.rb` fixture.

### Controlled Alternating Performance (`B, C, C, B, B, C`)

Both binaries were built before starting timed runs. Zero concurrent builds ran during timing.

#### Cold Start & Estimated Isolate Memory (`verify.mjs`, 3 trials × 3 fresh isolates per config)

| Config | Per-trial cold start medians (ms) | Pooled median (ms) | Est. isolate memory (MB) | `workerd.exe` WS / Peak (MB, info) |
| --- | --- | ---: | ---: | --- |
| Baseline `35bf4e2` (1 VM) | 17.0 / 14.0 / 14.0 | 14.0 | 20.14 (14.94 Wasm + 5.20 JS) | 120.94–121.41 / 145.73–150.04 |
| Candidate (1 VM) | 14.0 / 13.0 / 14.0 | 14.0 | 20.40 (15.06 Wasm + 5.34 JS) | 121.41–122.68 / 144.84–147.22 |
| Baseline `35bf4e2` (2 VMs) | 12.0 / 15.0 / 15.0 | 15.0 | 35.08 (29.88 Wasm + 5.20 JS) | 127.66–128.13 / 150.04–151.42 |
| Candidate (2 VMs) | 12.0 / 11.0 / 16.0 | 14.0 | 35.46 (30.13 Wasm + 5.34 JS) | 128.50–129.11 / 152.47–157.02 |

All cold start medians pass `< 25 ms`; all isolate memory estimates pass `< 128 MB`.

#### Warm Workloads (`bench-warm.mjs`, pooled 75 samples/group; contention 15 rounds)

| Workload (ms, p50 / p95 / max) | B (1 VM) | C (1 VM) | B (2 VMs) | C (2 VMs) |
| --- | ---: | ---: | ---: | ---: |
| `/health` | 13.68 / 30.67 / 40.51 | 12.98 / 34.82 / 63.78 | 13.52 / 37.23 / 65.78 | 13.23 / 27.25 / 86.70 |
| D1 `SELECT` | 14.40 / 30.29 / 48.95 | 14.71 / 34.41 / 46.33 | 14.95 / 30.73 / 50.00 | 15.82 / 33.29 / 52.53 |
| D1 `INSERT` | 12.31 / 16.80 / 19.72 | 12.91 / 17.01 / 20.28 | 14.58 / 18.57 / 19.96 | 13.80 / 19.55 / 22.47 |
| D1 batch (metadata-only) | 11.35 / 14.66 / 16.34 | 12.10 / 16.19 / 19.19 | 13.89 / 18.21 / 21.09 | 13.68 / 24.49 / 30.25 |
| D1 batch (mode 11 rowset) | n/a | 11.81 / 17.27 / 22.54 | n/a | 12.48 / 16.51 / 30.32 |
| Contention `/health` max | 32.96 / 41.52 / 41.52 | 28.10 / 51.60 / 51.60 | 32.98 / 49.77 / 49.77 | 37.15 / 60.66 / 60.66 |
| Contention wall time | 81.89 / 100.08 / 100.08 | 76.07 / 104.48 / 104.48 | 85.60 / 105.68 / 105.68 | 83.91 / 101.80 / 101.80 |

### Latent Bug Caught & Fixed During Enterprise E2E

- **Wasm `i32` delete sentinel in `Railwork::KV.delete`:** `crates/railwork-core/src/ext/edge.rs` passes `u32::MAX` (`0xffffffff`) to `host_kv_put`, which crosses into JS as signed `i32` `-1`. Previously `ttl === 0xffffffff` never matched, causing deletes to overwrite keys with empty bytes `""`. Fixed with `const ttlU32 = ttl >>> 0` in `packages/host-wintercg/src/kv.ts` and verified in both `kv.test.mjs` and real `workerd` cross-Worker KV tests.

### Not Yet Verified in This Environment

- Real Cloudflare edge production deployment and remote GitHub Actions CI run.
- Real Cloudflare D1 network latency, failover, and regional replication semantics.
- Real Hyperdrive / PostgreSQL TLS connection pooling.
- Real Cloudflare Queues retry / DLQ redrive behavior.
- Independent third-party security and architecture review (this release candidate underwent self-audit only).

Provider acknowledgements must now be complete and positive before result conversion. Malformed or missing replies after dispatch raise `OutcomeUnknown`, with no implied rollback or mutation retry. The deprecated `write_committed?` returns `nil`; use `execution_confirmed?` for execution state and reconcile an application-owned receipt for evidence of a particular write.
