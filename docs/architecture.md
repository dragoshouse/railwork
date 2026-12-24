# Architecture

```text
Cloudflare fetch / queue
    -> WinterCG host (single isolate mutex)
    -> generated little-endian ABI metadata + codecs
    -> railwork-core (Ruby lifecycle, Asyncify, dispatch, native bridges)
       -> railwork-cruby-sys (CRuby 3.3 FFI and GC/encoding helpers)
       -> railwork-vfs (read-only embedded VFS and WASI hooks)
    -> railwork core gem + only locked adapter gems
```

`protocol/abi.toml` is canonical for field widths and scalar representations. `xtask codegen --check` verifies the committed Rust, Ruby and TypeScript layout metadata. V0.4 extends D1 with modes `8..11` (structured error frame `ok = 2` and mode `11` ordered batch rowsets) while preserving v0.1/v0.2/v0.3.1/v0.3.2 wire compatibility for legacy modes `1..6`. Queue payloads are JSON in the remainder of a dedicated buffer, never an HTTP request.

Error frames across D1, KV, Queue, boot errors, malformed frames, and unhandled Rack 500s emit static allowlisted codes and bounded safe messages. No provider error prose, SQL text, bound parameters, or credentials cross the error boundary.

Storage and delivery bindings (`D1`, `KV`, `Queue`) are explicit and fail closed: no implicit in-memory KV or Queue fallback exists in the host or Wasm core. Non-KV and non-D1 apps boot cleanly without declaring unused bindings.

The OS-facing VFS applies the same exclusion policy as staging. Only Worker string bindings are written into Ruby ENV. Plain config.ru starts after hydration. Wizer can preload a secret-independent app, but not configuration that needs the runtime environment or network.

Per-isolate promise serialization covers input and output buffer lifetimes even across JSPI suspension. Rust rejects re-entry with 503. The internal queue handler independent of Fetch acknowledges success and retries failure. Cloudflare is the primary target; other emitters do not have verified equivalent queue integrations.

The checked-in CRuby declarations are the default. With `RAILWORK_LIBRUBY_HEADERS` set, bindgen-cli validates header-derived types on target Wasm; set `RAILWORK_LIBRUBY_ARCH_HEADERS` for arch-specific Ruby headers. This requires libclang with the WASI headers available.

On Cloudflare, the default is one Ruby VM. The [experimental read lane](benchmarks/http-vm-contention.md) can put explicit, short GET/HEAD paths on an independent guest; it keeps the primary guest for PostgreSQL/TCP, writes and background handlers. This trades extra memory for isolation from slow I/O, not faster Ruby execution.

Runtime stdlib boundaries: `libruby-static.a` does not link `date_core`, so `require "date"` and `require "time"` raise `LoadError` (use built-in `Time`). Dummy encodings (`UTF-16BE`, `UTF-16LE`, `UTF-32BE`, `UTF-32LE`, `GB18030`) and aliases (`UCS-2BE`, `UCS-4BE`) are registered so `String#unicode_normalize` works for `UTF-8` and `US-ASCII`. For reported intermittent `Enumerator#next` / `Fiber` issues under concurrent requests on one VM, prefer block iteration until a minimal reproducer is isolated.
