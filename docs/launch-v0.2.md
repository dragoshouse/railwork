# Railwork v0.2 alpha

Railwork runs Rack apps and supported Rails components in a Wasm isolate on Cloudflare Workers. Version 0.2 separates the runtime, embedded filesystem and database adapters. D1 and PostgreSQL are the primary targets.

The local [workerd verification](../examples/rails-api-full/verify-v0.2-workerd.log) measured **11.00 MiB** of Wasm, **12 ms** median cold start across three fresh isolates, and **19.99 MB** of estimated isolate memory. These are measurements of the example, not a production latency promise. D1 ran in Miniflare; the PostgreSQL, MongoDB and Firebase upstreams were simulated.

To start with D1, follow the [quickstart](quickstart.md) and try:

```sh
railwork new demo --db d1
railwork doctor --app demo --json
```

MongoDB and Firebase adapters and the Vercel, Netlify and Amplify emitters remain experimental.
