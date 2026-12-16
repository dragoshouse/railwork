# Railwork

Railwork is a systems-level WebAssembly runtime for Ruby on Rails and Rack
applications on V8 isolates (Cloudflare Workers / `workerd`, Vercel Edge,
Netlify Edge, AWS Amplify). CRuby (`libruby.a`) is statically linked into a
single `wasm32-wasip1` binary together with a Rust core. There is no
JavaScript Ruby shim, no browser WASI shim, and no JSON round-trip between
JavaScript and Ruby.

## Architecture

```text
V8 isolate (workerd / Vercel Edge / Node)
  |
  |  WinterCG Request / Response, WebAssembly.instantiate, crypto.getRandomValues
  v
packages/host-wintercg (< 45 lines)  -- binds extern "C" host imports only
  |
  |  railwork_alloc / railwork_dispatch / railwork_dealloc  (C ABI, binary frames)
  v
crates/railwork-core (Rust + CRuby C-API)
  |-- ruby_ffi.rs    CRuby C-API bindings, VALUE pinning, rb_protect trampolines
  |-- binary_abi.rs  zero-JSON little-endian HTTP wire format in linear memory
  |-- vfs.rs         read-only in-memory filesystem embedded in .rodata
  |-- ext/crypto.rs  Railwork::Crypto  -> host_crypto_digest / host_crypto_random
  `-- ext/socket.rs  Railwork::Socket  -> host_tcp_connect/send/recv/close
  |
  v
gems/railwork (Rack 3 bridge invoked via rb_funcallv)
```

### Why not `@ruby/wasm-wasi`?

The `@ruby/wasm-wasi` npm package drives Ruby from JavaScript (`vm.eval`,
proxy objects, `JS.global`). That adds a JS<->Ruby serialization tax on every
call, prevents Wizer snapshotting of a warmed-up interpreter, and cannot run
unchanged on edge runtimes that lack Node APIs. Railwork instead exports three
C functions from the Wasm module and lets CRuby call host imports directly:

| Export | Signature | Purpose |
| --- | --- | --- |
| `railwork_alloc` | `(len: usize) -> *mut u8` | allocate a linear-memory request buffer |
| `railwork_dealloc` | `(ptr: *mut u8, len: usize)` | free a buffer from `railwork_alloc` |
| `railwork_dispatch` | `(ptr: *const u8, len: usize) -> u64` | run one HTTP request; returns `(ptr << 32) \| len` of the response frame |
| `wizer.initialize` | `() -> ()` | build-time boot: `ruby_init`, register extensions, `rb_gc_compact()` |

## Binary ABI

All integers are little-endian. There is no JSON anywhere on the hot path.

Request frame (JS writes it into `railwork_alloc(len)`):

```text
[method_len: u8][method bytes]
[path_len: u16][path bytes]
[query_len: u16][query bytes]            (without '?')
[header_count: u16]([key_len: u16][key bytes][val_len: u16][val bytes])*
[body_len: u32][body bytes]
```

Response frame (packed `(ptr << 32) | len` returned by `railwork_dispatch`):

```text
[status: u16][header_count: u16]([key_len: u16][key bytes][val_len: u16][val bytes])*
[body_len: u32][body bytes]
```

Response buffers are owned by the Wasm module; free them with
`railwork_dealloc(ptr, len)` after copying the bytes out (`railwork_dispatch`
always returns a fresh allocation, so concurrent frames are safe).

## Virtual filesystem

`build.rs` walks `$RAILWORK_VFS_DIR` (the CLI packs the pruned CRuby stdlib,
`gems/railwork/lib`, and your `/app` tree there) and generates a static table
shipped in `.rodata`. `Railwork::VFS.read(path)`, `Railwork::VFS.exist?(path)`
and `Railwork::VFS.entries(dir)` expose it to Ruby so `require`, Zeitwerk and
`config.ru` loading read from linear memory without touching a host FS.

CRuby's own C-level file IO (`open`/`read`/`readdir` during boot and
`require`) is served by `crates/railwork-core/src/wasi_fs.rs`: the
`wasi_snapshot_preview1` entry points are intercepted in Rust (`--wrap`)
and backed by the same VFS table, with preopen fd 3 as `/` and the
compile-time exec prefix (`/usr/local/lib/ruby/...`) mapped to `/stdlib/...`.
The VFS is read-only (`EROFS` on mutation). Anonymous `mmap` is likewise
implemented in Rust over the global allocator (`libc_stubs.rs`) because
CRuby's shape tree requires a working `mmap` (`HAVE_MMAP` in the
ruby.wasm build).

## Native extensions

Ruby-visible modules registered at boot (`rb_define_module_function`):

- `Railwork::Crypto.digest("SHA256", data) -> String` (binary),
  `Railwork::Crypto.hexdigest(...)`, `Railwork::Crypto.random_bytes(n)`.
  Backed by the synchronous host imports `host_crypto_digest` /
  `host_crypto_random`. SHA-256 is computed synchronously in the JS host
  (WinterCG `crypto.subtle` is async-only and cannot be awaited from a
  synchronous Wasm import); randomness uses `crypto.getRandomValues`.
- `Railwork::Socket.connect(host, port) -> Integer fd`,
  `Railwork::Socket.send(fd, string) -> Integer`,
  `Railwork::Socket.recv(fd, maxlen) -> String`,
  `Railwork::Socket.close(fd) -> nil`.
  Backed by `host_tcp_*` imports. Edge runtimes expose TCP only through the
  async WinterCG `connect()` streams API, which cannot be driven from a
  synchronous import; the host therefore accepts a caller-supplied
  synchronous `socketFactory` (used by Node tests and local `workerd`
  harnesses) and returns `ENOSYS (-2)` when none is provided. Async stream
  sockets are out of scope for the Phase 1 synchronous ABI.

## Production envelope (Cloudflare Workers target)

| Budget | Limit | Target |
| --- | --- | --- |
| Isolate RAM | < 128 MB | 30-65 MB base footprint |
| Cold start | < 10 ms | Wizer snapshot, warmed interpreter + compacted GC heap |
| `.wasm` size | < 64 MiB | < 20 MB after stdlib pruning |
| Threads / FS / `fork` / `.so` | none | single-threaded `wasm32-wasip1`, VFS only |

## Building

Prerequisites: Rust (`wasm32-wasip1` target), Node 20+ with pnpm 9, Wizer,
and a prebuilt static CRuby for `wasm32-wasip1` (see "Prebuilt libruby"
below).

```powershell
# 1. Fetch prebuilt libruby-static.a (ruby.wasm release, wasm32-wasip1)
#    -> $env:RAILWORK_LIBRUBY_DIR = "C:\tools\ruby-wasm\usr\local\lib"
#    -> $env:RAILWORK_WASI_SYSROOT = "C:\tools\ruby-wasm\usr\local\share\wasi-sysroot" (if present)

# 2. Build the core crate
cargo build --target wasm32-wasip1 --release -p railwork-core

# 3. Freeze a warmed-up snapshot with Wizer (snapshot builds need the
#    host-stubs feature so wasmtime can instantiate without JS imports)
cargo build --target wasm32-wasip1 --release -p railwork-core --features host-stubs
wizer target\wasm32-wasip1\release\railwork_core.wasm `
  -o dist\railwork.wasm --allow-wasi

# 4. Or drive the whole pipeline (stdlib pruning + VFS packing + cargo + wizer):
pnpm install
pnpm --filter @railwork/cli run build -- --app examples/v8-hello-rack

# 5. Benchmark cold starts under Node (workerd: wrangler dev / workerd serve)
pnpm run benchmark
```

Environment variables understood by `crates/railwork-core/build.rs`:

| Variable | Meaning |
| --- | --- |
| `RAILWORK_LIBRUBY_DIR` | directory containing `libruby.a` / `libruby-static.a` |
| `RAILWORK_VFS_DIR` | directory packed into the in-memory VFS at compile time |
| `RAILWORK_WASI_SYSROOT` | WASI sysroot used to link hash/algorithm objects shipped with ruby.wasm (informational) |

### Prebuilt libruby

The ruby.wasm project publishes static CRuby archives per release. Example
(3.3.x line, `wasm32-wasip1`):

```bash
# Verified asset (HTTP 302 to release-assets, tarball inspected):
curl -L "https://github.com/ruby/ruby.wasm/releases/download/2.8.1/ruby-3.3-wasm32-unknown-wasip1-full.tar.gz" \
  -o ruby-wasm.tar.gz
mkdir -p /opt/ruby-wasm && tar -xzf ruby-wasm.tar.gz -C /opt/ruby-wasm
export RAILWORK_LIBRUBY_DIR=/opt/ruby-wasm/ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib
export RAILWORK_STDLIB_DIR=/opt/ruby-wasm/ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib/ruby
rustup target add wasm32-wasip1
cargo install wizer --locked   # or download a bytecodealliance/wizer release binary
```

The archive contains `usr/local/lib/libruby-static.a` (21 MiB, CRuby 3.3.3)
and the stdlib under `usr/local/lib/ruby/3.3.0/`. `build.rs` links either
`libruby.a` or `libruby-static.a`. The resulting `railwork.wasm` is then
frozen with Wizer as shown above. For an end-to-end build with your
application packed into the VFS, use the CLI instead of invoking cargo by hand:

```bash
RAILWORK_LIBRUBY_DIR=/opt/ruby-wasm/ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib \
pnpm --filter @railwork/cli run build -- --app ./my-rails-app --stdlib /opt/ruby-wasm/ruby-3.3-wasm32-unknown-wasip1-full/usr/local/lib/ruby
```

## Known limitation: asyncify (exception unwinding)

CRuby's wasm build implements `setjmp`/`longjmp` on top of Binaryen-style
**asyncify** (`wasm/setjmp.c` in CRuby): capturing or restoring an execution
context unwinds/rewinds the whole wasm stack through the entry point. The
official `ruby.wasm` binary is linked with `--asyncify` for this reason and
its runtime loop lives in the binary; hosts either provide the asyncify
import functions (wasmtime does) or a JS asyncify runtime (the
`@ruby/wasm-wasi` package does this in browsers/Node).

Railwork's Phase 1 binary is linked **without** `--asyncify` and the
WinterCG host stubs the asyncify imports as no-ops. Consequences, verified
empirically against the ruby.wasm 3.3 `libruby-static.a`:

- Instantiation and the C ABI work; the module links cleanly (~12 MiB with
  stdlib embedded).
- If any CRuby initializer raises during `ruby_init_loadpath`, exception
  unwinding across C frames cannot complete under a plain JS host and boot
  traps in the shape/id-table machinery. (With no-op asyncify stubs,
  `ruby_init`'s tag handler cannot resume properly.)
- Running the same binary under wasmtime (which implements the asyncify
  host functions for wasi-libc) is the supported path for snapshot tests;
  the `host-stubs` cargo feature (`crates/railwork-core/src/host_stubs.rs`)
  defines the `env.host_*` imports in Rust via WASI so the module can be
  instantiated by wasmtime/Wizer, which cannot provide custom JS imports.

Next step for full workerd support: link with `--asyncify` and implement
the asyncify entry-loop runtime in the JS host (as `@ruby/wasm-wasi` does),
or deploy the Wizer-snapshotted artifact to a runtime with native asyncify
support. Until then, treat exception-heavy workloads as requiring the
wasmtime path.

Verified locally (Windows, Node 22, wasmtime 24):
`cargo test` 12/12, `cargo check --target wasm32-wasip1`, `pnpm -r typecheck`,
host Ruby bridge dispatch (200/echo/404), CLI stdlib pruning (996 `.rb`
files), full `wasm32-wasip1` release link against the real
`libruby-static.a` (11.96 MiB), JS SHA-256 known-answer vectors.

## Repository layout

```text
crates/railwork-core/   Rust/C core: C-ABI exports, CRuby FFI, binary ABI, VFS, extensions
gems/railwork/          Rack 3 bridge (lib/railwork/rack_bridge.rb)
packages/host-wintercg/ <45-line WinterCG host loader + host-import binder
packages/cli/           build pipeline: prune stdlib, pack VFS, cargo build, wizer
examples/v8-hello-rack/ minimal Rack app, wrangler.toml, cold-start benchmark
```

## License

MIT. See `LICENSE`.
