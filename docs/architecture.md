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

`protocol/abi.toml` is canonical for field widths and scalar representations. `xtask codegen --check` verifies the committed Rust, Ruby and TypeScript layout metadata. V0.2 preserves wire compatibility with v0.1. Queue payloads are JSON in the remainder of a dedicated buffer, never an HTTP request.

The OS-facing VFS applies the same exclusion policy as staging. Only Worker string bindings are written into Ruby ENV. Plain config.ru starts after hydration. Wizer can preload a secret-independent app, but not configuration that needs the runtime environment or network.

Per-isolate promise serialization covers input and output buffer lifetimes even across JSPI suspension. Rust rejects re-entry with 503. The internal queue handler independent of Fetch acknowledges success and retries failure. Cloudflare is the primary target; other emitters do not have verified equivalent queue integrations.

The checked-in CRuby declarations are the default. With `RAILWORK_LIBRUBY_HEADERS` set, bindgen-cli validates header-derived types on target Wasm; set `RAILWORK_LIBRUBY_ARCH_HEADERS` for arch-specific Ruby headers. This requires libclang with the WASI headers available.

On Cloudflare, the default is one Ruby VM. The [experimental read lane](benchmarks/http-vm-contention.md) can put explicit, short GET/HEAD paths on an independent guest; it keeps the primary guest for PostgreSQL/TCP, writes and background handlers. This trades extra memory for isolation from slow I/O, not faster Ruby execution.
