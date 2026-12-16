# Quickstart

Use a Railwork source checkout, Rust with the wasm32-wasip1 target, Node 22 and pnpm. The locked workspace install supplies Miniflare and workerd for verification; Wrangler is only needed for railwork dev. The managed installer uses curl and tar; Windows uses curl.exe and the OS bsdtar. Build the host once: `pnpm install --frozen-lockfile && pnpm --filter @railwork/host-wintercg build`.

From the workspace root:

```sh
cargo run -p railwork-cli -- doctor --app examples/rails-api-full --json
cargo run -p railwork-cli -- build --app examples/rails-api-full --target cloudflare --out dist/rails-api-full
node examples/rails-api-full/verify.mjs --dist dist/rails-api-full
```

The CLI checks explicit `RAILWORK_LIBRUBY_DIR`, `WASM_OPT_BIN` and `WIZER_BIN` first, then installs pinned archives under `~/.railwork/toolchains/`. Set `RAILWORK_HOME` to use a different cache. Downloads are verified with the SHA-256 digests in the [ruby.wasm](https://github.com/ruby/ruby.wasm/releases/expanded_assets/2.8.1), [Binaryen](https://github.com/WebAssembly/binaryen/releases/expanded_assets/version_132), and [Wizer](https://github.com/bytecodealliance/wizer/releases/expanded_assets/v11.0.3) release listings before extraction. Use explicit overrides on unsupported hosts. The CLI does not automatically install the Rust target or JS tooling.

`railwork new my-app --db d1` creates a Rails 8 starter. Resolve your Gemfile using released gems or paths to this checkout, commit Gemfile.lock, and configure runtime bindings. The standalone example uses a lightweight Rack fallback when Rails gems are not staged; it does not certify full Rails compatibility. Review native-gem findings before staging third-party dependencies. The CLI does not run Bundler or ship external gems by default.
