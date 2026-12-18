# Railwork contributor guide

- Railwork is a technical alpha: CRuby 3.3.3 statically linked for wasm32-wasip1, one VM per WinterCG JSPI isolate by default. The optional Cloudflare read lane is experimental.
- Cloudflare Workers with D1/PostgreSQL is the primary target. Vercel, Netlify and Amplify emitters are experimental; MongoDB and Firebase adapters are experimental.
- Keep the isolate promise mutex and Rust dispatch guard. Never dispatch queue jobs over public HTTP. Ack only successful jobs.
- Do not put credentials in builds, test logs or fixtures. Use runtime Worker string bindings, not Wasm/D1/KV/Queue binding objects, for Ruby ENV.
- Wizer preload must be secret-independent; runtime ENV injection precedes normal config.ru.
- Don't change generated ABI files directly. Edit protocol/abi.toml and run `cargo run -p xtask -- codegen` and `cargo run -p xtask -- codegen --check`.
- `cargo test --workspace`, `pnpm -r run typecheck`, and `ruby -c` for touched Ruby entry points.
- `railwork doctor --json` before `railwork build` or `railwork dev`. Use `--app` when running from the workspace.
- Keep `packages/host-wintercg/src/index.ts` under 130 lines, with no external runtime dependencies.
- Add only the needed adapter gems and commit the app's Gemfile.lock. D1 reads cannot see buffered writes; commit submits one atomic batch.
- Do not load C-extension gems `pg`, `sqlite3`, `nokogiri`, `grpc`, `vips`, `puma` in Wasm. A native gem in the host lockfile isn't evidence it can run in the Worker.
- Do not use TODO, FIXME, unimplemented!, vm.eval(), or -Wl, flags in new implementation.
- Build the example and run `node examples/rails-api-full/verify.mjs --dist dist/rails-api-full`. Use `--build-hygiene` to test fresh secret canaries.
- Gates: Wasm <25 MiB; median cold start <25 ms from three fresh isolates; estimated isolate memory <128 MB. The v0.1 baseline log is historical evidence, not a substitute for a new run.
- See [llms.txt](llms.txt) for focused guides. Develop on a branch; do not deploy or change main as part of local verification.
