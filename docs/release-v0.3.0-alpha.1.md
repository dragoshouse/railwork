# Railwork v0.3.0-alpha.1

This is a source prerelease for local evaluation, not a production release. It is separate from the planned Rails-compatibility work on v0.2.1.

- D1 rejects unsafe JavaScript integers instead of silently rounding them. Use explicit text for arbitrary precision and preserved decimal scale. The Ruby D1 client adds parameterized queries, prepared statements, metadata, atomic batches, and explicit named bindings.
- HTTP dispatch preserves separate Set-Cookie values, binary bodies, and HEAD/bodyless statuses. Body limits and outbound deadlines protect the shared isolate. The isolate still serializes Ruby requests.
- Queue producers now require configured bindings. The runtime separates scheduled events from queue messages and keeps per-message acknowledge/retry behavior. Development-only in-memory queues require opt-in.
- Crypto requests use secure runtime randomness and fail explicitly during Wizer preload. Optional host telemetry reports allowlisted fields without SQL parameters, request bodies, or secrets.

## Validation and limits

See [the verification report](https://github.com/dragoshouse/railwork/blob/v0.3.0-alpha.1/docs/hardening-verification.md), [D1 guide](https://github.com/dragoshouse/railwork/blob/v0.3.0-alpha.1/docs/d1.md), and [upgrade and rollback notes](https://github.com/dragoshouse/railwork/blob/v0.3.0-alpha.1/docs/upgrading.md). Build the CLI, host, and Wasm from this tag and upgrade them together; new D1 modes require a matching host. Review the new queue configuration before upgrading.

Only source archives are published here, not RubyGems, crates.io or npm packages. Full Rails 8 boot and real Cloudflare Cron/dead-letter behavior are not certified. Other deployment platforms remain experimental.
