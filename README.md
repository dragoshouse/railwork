# Railwork

Railwork is a systems-level WebAssembly runtime for Ruby on Rails and Rack
applications on V8 isolates. The supported production target is Cloudflare
Workers with D1 and PostgreSQL. Vercel, Netlify and AWS Amplify emitters are
experimental and have not been verified on live staging. CRuby (`libruby.a`) is statically linked into a
single `wasm32-wasip1` binary together with a Rust core. There is no
JavaScript Ruby shim, no browser WASI shim, and no JSON round-trip between
JavaScript and Ruby.

## Architecture

```text
V8 isolate (workerd / Vercel Edge / Node)
  |
  |  WinterCG Request / Response, WebAssembly.instantiate, crypto.getRandomValues
  v
packages/host-wintercg (< 130 lines)  -- binds extern "C" host imports only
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

Railwork uses a binary HTTP ABI instead of driving Ruby from JavaScript
through proxy objects. CRuby calls host imports directly, and Wizer can
pre-initialize the interpreter:
| Export | Signature | Purpose |
| --- | --- | --- |
| `railwork_alloc` | `(len: usize) -> *mut u8` | allocate a linear-memory request buffer |
| `railwork_dealloc` | `(ptr: *mut u8, len: usize)` | free a buffer from `railwork_alloc` |
| `railwork_dispatch` | `(ptr: *const u8, len: usize) -> u64` | run one HTTP request; returns `(ptr << 32) \| len` of the response frame |
| `railwork_set_env` | `(ptr, len) -> i32` | initialize runtime strings before application boot |
| `railwork_dispatch_queue` | `(ptr, len) -> u64` | run one internal queue message and return a status frame |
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
returns a fresh allocation). Each VM processes a single dispatch at a time:
the host holds a per-VM promise mutex through response-buffer release, and the
Rust dispatcher returns 503 on re-entry.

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

The VFS omits non-runtime directories, dotenv variants and Rails credentials
keys. A plain `.env` or unexpected `*.key` fails the build; a secret-free
`.env.example` is allowed. Don't put literal credentials into tracked app config.

Set `RAILS_MASTER_KEY` and `DATABASE_URL` as Cloudflare runtime bindings.
Only string bindings are imported into Ruby `ENV` before application startup;
D1, KV and Queue objects stay on the host. Wizer warms the interpreter without running config.ru or taking a snapshot
of secrets. An app can optionally preload deterministic Ruby in
config/railwork.preload.rb. Config.ru still runs after ENV injection unless
the preload explicitly registers a fully constructed app with Railwork.run
(the self-contained example does). Only do that when Rack construction needs
no runtime bindings; read credentials and open clients in the runtime.


Cloudflare queue events use a separate internal Wasm entrypoint rather than
a public HTTP route. Jobs are individually acknowledged or retried; consumers
should make their work idempotent because messages can be redelivered.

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
  Backed by `host_tcp_*` imports. The Cloudflare emitter connects via `cloudflare:sockets`; JSPI suspends Ruby while the network operation completes.

## Production envelope (Cloudflare Workers target)

| Budget | Limit | Target |
| --- | --- | --- |
| Isolate RAM | < 128 MB | 30-65 MB base footprint |
| Median runtime cold start, local | < 25 ms | < 15 ms with a precompiled isolate |
| `.wasm` size | < 25 MiB release gate | < 20 MiB after stdlib pruning |
| Threads / FS / `fork` / `.so` | none | single-threaded `wasm32-wasip1`, VFS only |

## Building

Prerequisites: Rust with the `wasm32-wasip1` target, Node 20+ with pnpm 9,
Binaryen `wasm-opt`, Wizer, and a prebuilt static CRuby. Set
`RAILWORK_LIBRUBY_DIR` to the archive's `usr/local/lib` before building.

```sh
rustup target add wasm32-wasip1
pnpm install --frozen-lockfile
pnpm --filter @railwork/host-wintercg run build
cargo run --locked -p railwork-cli -- build --app examples/rails-api-full --out dist/rails-api-full
node examples/rails-api-full/verify.mjs --dist dist/rails-api-full
```

Pass `--wasm-opt` and `--wizer` if the executables are not on PATH.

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

The archive contains `usr/local/lib/libruby-static.a` and the Ruby stdlib
under `usr/local/lib/ruby/3.3.0/`. The CLI links the archive and discovers
the sibling stdlib automatically, or accepts an explicit `--stdlib` path.

## Asyncify and release checks

The Rust CLI applies Binaryen's Asyncify pass before Wizer. Cloudflare uses
JSPI for suspending I/O and the resulting binary needs no Asyncify imports.
Verify the full bundle with `node examples/rails-api-full/verify.mjs --dist dist/rails-api-full`.
Pass `--build-hygiene` to compile an isolated synthetic app fixture and verify
that private canaries are absent and a safe template survived packing.
The local suite uses workerd, real local D1 and simulated PostgreSQL, MongoDB
and Firebase. Its timings are not production measurements.

## Repository layout

```text
crates/railwork-core/   Rust/C core: C-ABI exports, CRuby FFI, binary ABI, VFS, extensions
gems/railwork/          Rack 3 bridge (lib/railwork/rack_bridge.rb)
packages/host-wintercg/ <130-line WinterCG host loader + host-import binder
crates/railwork-cli/    supported build pipeline: VFS, linking, Asyncify, Wizer
examples/v8-hello-rack/ minimal Rack app, wrangler.toml, cold-start benchmark
```

## License

MIT. See `LICENSE`.
