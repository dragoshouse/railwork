# Railwork v0.2 (alpha)

Railwork runs Rails and Rack code inside a Wasm isolate instead of a long-lived Ruby server. Its primary target is Cloudflare Workers with D1 or PostgreSQL. Vercel, Netlify and AWS Amplify emitters are experimental, as are the MongoDB and Firebase adapters. This is not a guarantee that arbitrary Rails apps or native gems run unmodified.

```text
Worker Fetch / Queue -> WinterCG JSPI host -> Railwork core + CRuby 3.3
                                                      |
                             embedded VFS -> Rack bridge + locked adapters
```

## Three-command verification

From the workspace root, after [installing the build prerequisites](docs/quickstart.md):

```sh
cargo run -p railwork-cli -- doctor --app examples/rails-api-full --json
cargo run -p railwork-cli -- build --app examples/rails-api-full --target cloudflare --out dist/rails-api-full
node examples/rails-api-full/verify.mjs --dist dist/rails-api-full
```

Create and audit your own app with the CLI:

```sh
railwork new demo --db d1
railwork doctor --app demo --json
```

See the [v0.2 announcement](docs/launch-v0.2.md) for scope and benchmark context.

## Local verification

The [v0.2 verification run](examples/rails-api-full/verify-v0.2-workerd.log) passed the full gate on workerd:
**11.00 MiB** Wasm, **12 ms** median startup, and **19.99 MB** estimated isolate memory.

### v0.1 reference

The [v0.1 verification log](examples/rails-api-full/verify-v0.1-baseline.log) records **10.89 MiB** Wasm, **8 ms** median cold startup (three local workerd isolates) and **19.79 MB** estimated isolate RAM. These are fixture measurements, not production guarantees. The local harness uses D1 with Miniflare and simulated PostgreSQL, MongoDB, and Firebase upstreams.

## Contributing

See the [architecture guide](docs/architecture.md), [contributor constraints](AGENTS.md) and the [guide index](llms.txt). Keep secrets in runtime bindings, keep public HTTP separate from queues, and run the full local health gate when changing the Wasm host ABI.
