# Background execution on Workers

Use Cloudflare bindings for named durable queues. This example maps an Active Job queue named `imports` to the `IMPORT_QUEUE` binding; the queue resource is `catalog-imports`. Add these declarations to the Wrangler configuration you deploy with the emitted Worker.

```toml
[vars]
RAILWORK_QUEUES = "imports=IMPORT_QUEUE"

[[queues.producers]]
binding = "IMPORT_QUEUE"
queue = "catalog-imports"

[[queues.consumers]]
queue = "catalog-imports"
max_retries = 5
dead_letter_queue = "catalog-imports-failed"

[triggers]
crons = ["0 0 * * *"]
```

Multiple aliases are comma-separated. Declared bindings must exist and be queue producers. The old `RAILWORK_QUEUE` binding still maps to the `default` queue unless you explicitly map `default`. A job's queue name is an alias, not a resource name or tenant selector. No unknown alias falls back to another binding. Use separate producer and consumer configurations if you split Workers.

```ruby
class CatalogImportJob < ActiveJob::Base
  queue_as :imports

  def perform(import_id)
    CatalogImporter.run(import_id)
  end
end

Railwork::QueueRunner.register_schedule("0 0 * * *") do |event|
  NightlyCatalogRefresh.run(event.fetch(:scheduled_time))
end
```

Register cron handlers during app boot. Cron expressions must match the configured expression exactly; Cloudflare schedules use UTC. The handler receives a fresh, frozen hash with the cron expression and the scheduled UNIX time in milliseconds. Cron dispatch uses only the Worker's native `scheduled` handler. A broker message cannot invoke a cron handler in its payload. When an app registers **zero** scheduled handlers, a valid `scheduled` event returns `200` as a clean no-op so Cloudflare does not mark it as a failed run; once at least one schedule is registered, mismatched cron expressions still return `500`, and invalid event payloads always return `500`. Cron is distinct from delayed Active Job publishing: `enqueue_at` currently raises `NotImplementedError` rather than incorrectly delivering immediately. Configure cron in the provider, not via a public HTTP endpoint.

The host awaits each publish. `Railwork::Queue.send(alias, json_payload)` returns `false` if it cannot confirm acceptance. The Active Job adapter raises `Railwork::Queue::EnqueueError` in that case. A publish error can be ambiguous, so Railwork does not retry sends automatically. Treat consumers as idempotent and use your application's own deduplication keys. A native queue consumer acknowledges each successful job and requests broker retry for a failed one. A custom consumer should raise on failure. Retry counts and delivery to a dead-letter queue are controlled by [Cloudflare Queues](https://developers.cloudflare.com/queues/configuration/configure-queues/). Review and redrive dead-letter messages deliberately; do not assume exactly-once effects.

No automatic in-memory queue or KV store is used for production, snapshot initialization, or missing WASM bindings. Local integration tests should use Miniflare's queue and KV integrations. Custom host-only tests can explicitly opt into `{ localQueueBindings: ["test"] }` (captures up to 1,024 sends in that isolate, no delivery durability) or `{ localKv: { maxEntries: 1024, maxValueBytes: 1048576 } }` (bounded in-isolate map, never used as a fallback when a remote KV binding fails). Unconfigured `Railwork::KV` raises `Railwork::KV::ConfigurationError`; remote KV outages raise `Railwork::KV::ProviderError` without leaking provider text. Duplicate aliases and unknown names fail closed. `/_railwork/queue` remains unavailable over HTTP.
To validate required bindings at Worker startup, set `RAILWORK_KV_BINDING` (single KV binding name), `RAILWORK_D1_BINDINGS` (comma-separated D1 binding names), and `RAILWORK_QUEUES` (`alias=BINDING,...`). Non-KV and non-D1 apps start cleanly when those declarations are omitted.
Upgrade the generated Worker, host modules and Wasm together; mixing artifacts can break internal event dispatch. Broker job payloads written by the previous producer remain readable.
