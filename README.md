# Railwork

**Run Ruby APIs on V8 isolates.** Railwork compiles CRuby 3.3 to `wasm32-wasip1`, snapshots it with Wizer, and runs Rack and compatible Rails 8 APIs inside Cloudflare Workers. Write your application in Ruby; you do not need to write Rust.

**Release: v0.4.0.** Cloudflare Workers with D1 or PostgreSQL is the primary supported target. Vercel, Netlify, and AWS Amplify emitters are **experimental**, as are the MongoDB adapter, Firebase adapter, and the [optional 2-VM read lane](docs/benchmarks/http-vm-contention.md) (off by default). See [v0.4.0 release notes](docs/release-v0.4.0.md) for breaking changes, ADRs, compatibility, and upgrade/rollback instructions.

## Who it is for and what makes it different

Railwork is for teams that want to serve small-to-medium Ruby HTTP APIs on Cloudflare Workers without running long-lived Ruby servers. Unlike naive Wasm ports, v0.4.0 builds explicit reliability boundaries into the D1, KV, Queue, and HTTP ABI:

- **One native `db.batch` round-trip with ordered rowsets (`batch_results`):** run multiple statements and read every statement's rows and metadata without extra network trips.
- **Unambiguous D1 write outcomes, zero hidden retries:** errors carry structured phases (`before_dispatch`, `confirmed_rollback`, `outcome_unknown`, `result_unavailable`) plus `safe_to_retry?` and `execution_confirmed?`. Railwork never branches on vendor error prose and never retries mutations implicitly.
- **Explicit text vs. binary boundaries in D1:** Ruby `.rb`/`.ru` sources default to UTF-8 encoding, while `Railwork::D1.text(str)` and `Railwork::D1.blob(str)` control SQL `TEXT` vs. `BLOB` explicitly.
- **Fail-closed bindings (no silent memory fallbacks):** declared `RAILWORK_D1_BINDINGS`, `RAILWORK_KV_BINDING`, or `RAILWORK_QUEUES` fail startup immediately when missing or invalid. Implicit in-memory KV and Queue fallbacks have been removed.
- **Sanitized errors at the source:** D1, KV, Queue, boot, malformed-frame, and unhandled Rack 500 errors emit only static allowlisted codes and safe messages—never SQL text, bound parameters, vendor prose, or stack traces.

### Multiple statements with rowsets in one trip (`batch_results`)

```ruby
db = Railwork::D1.connect("DB")
batch = db.batch_results(
  db.prepare("INSERT INTO orders (id, status) VALUES (?, ?) RETURNING id, status").bind(1, "paid"),
  db.prepare("UPDATE inventory SET qty = qty - ? WHERE sku = ? AND qty >= ? RETURNING qty").bind(1, "pen", 1)
)
order_row = batch.results[0].rows.first # => [1, "paid"]
qty_left  = batch.results[1].rows.first # => [9]
```

### Handling an uncertain D1 write without blind retries

```ruby
def create_order_idempotently(db, key, payload)
  hash = Digest::SHA256.hexdigest(payload)
  receipt_json = JSON.generate({ "id" => key, "status" => "paid" })
  db.batch_results(
    db.prepare("INSERT INTO orders (idem_key, payload) VALUES (?, ?)").bind(key, payload),
    db.prepare("INSERT INTO receipts (idem_key, payload_hash, response_json) VALUES (?, ?, ?)").bind(key, hash, receipt_json)
  )
  { status: 201, body: JSON.parse(receipt_json) }
rescue Railwork::D1::Error => err
  raise err if err.safe_to_retry? && err.before_dispatch?

  # Never blindly retry OutcomeUnknown or ResultUnavailable. Reconcile via receipt.
  row = db.query("SELECT payload_hash, response_json FROM receipts WHERE idem_key = ?", key).rows.first
  return { status: 500, body: { "error" => "write_not_confirmed", "phase" => err.phase.to_s, "code" => err.code } } unless row
  return { status: 409, body: { "error" => "idempotency_conflict" } } unless row[0] == hash

  { status: 200, body: JSON.parse(row[1]).merge("replayed" => true) }
end
```

## Prerequisites and installation

Railwork is distributed from source (not yet published to RubyGems or npm). Use Git, Ruby **3.3.3 or newer**, Bundler **2.5.22** (the example lockfile version), Node.js **22.23.1**, Rust with the `wasm32-wasip1` target, and `curl` and `tar` on PATH. You need a Cloudflare account only when you are ready to deploy.

```sh
git clone https://github.com/dragoshouse/railwork.git
cd railwork
rustup toolchain install 1.98.1 --profile minimal --target wasm32-wasip1
rustup override set 1.98.1
gem install bundler -v 2.5.22
npm install --global pnpm@9.9.0 wrangler@4.107.0
pnpm install --frozen-lockfile
pnpm --filter @railwork/host-wintercg run build
cargo install --locked --path crates/railwork-cli
railwork --help
```

Keep the checkout: the CLI uses the runtime source and compiled JS host from it. On the first `railwork build`, the CLI downloads pinned `libruby`, `wasm-opt` (Binaryen), and `wizer` archives, verifies their SHA-256 digests, and extracts them under `~/.railwork/toolchains/`. Set `RAILWORK_HOME` to move the cache, or see [quickstart notes](docs/quickstart.md) for explicit tool overrides.

## Quickstart: a D1 API

### 1. Generate the app

From the checkout root:

```sh
railwork new railwork-tasks --db d1
cd railwork-tasks
```

Use `railwork new railwork-tasks --db d1 --frontend svelte` to include the optional Svelte 5 frontend build (see [Svelte and Inertia](docs/svelte-inertia.md)).

### 2. Configure dependencies and D1

The scaffold produces `config.ru`, `config/application.rb`, `config/environment.rb`, `config/routes.rb`, and a `Gemfile`:

```ruby
source "https://rubygems.org"

gem "rails", "~> 8.0.0"
gem "railwork", path: "../gems/railwork"
gem "railwork-d1", path: "../gems/railwork-d1", require: "railwork_d1"
```

Generate and commit `Gemfile.lock` so the packer includes `railwork-d1`:

```sh
bundle _2.5.22_ lock --add-platform ruby
```

In `config/database.yml`, set `database_name` to `railwork-tasks` (keep the placeholder ID for local smoke testing; replace it before deploying remotely):

```yaml
production:
  adapter: railwork_d1
  binding: DB
  database_name: railwork-tasks
  database_id: 00000000-0000-0000-0000-000000000001
```

### 3. Create the schema and endpoint

Save `db/001_create_tasks.sql`:

```sql
CREATE TABLE IF NOT EXISTS tasks (
  id INTEGER PRIMARY KEY,
  title TEXT NOT NULL
);
```

For this quickstart smoke test, replace the scaffolded `config.ru` with the lightweight Rack app below (stock Rails 8 includes native `nokogiri`, which cannot run in Wasm):

```ruby
require "railwork_d1"
require "json"

DB = Railwork::D1.connect("DB")

run lambda { |env|
  headers = { "content-type" => "application/json", "cache-control" => "no-store" }
  case [env["REQUEST_METHOD"], env["PATH_INFO"]]
  when ["GET", "/health"]
    [200, headers, ['{"status":"ok"}']]
  when ["GET", "/tasks"]
    rows = DB.query("SELECT id, title FROM tasks ORDER BY id DESC LIMIT 100").rows
    body = rows.map { |id, title| { "id" => id, "title" => title } }
    [200, headers, [JSON.generate(body)]]
  when ["POST", "/tasks"]
    begin
      parsed = JSON.parse(env.fetch("rack.input").read(4097).to_s)
      title = parsed.is_a?(Hash) ? parsed["title"] : nil
    rescue JSON::ParserError
      title = nil
    end
    if title.is_a?(String) && !title.strip.empty? && title.bytesize <= 200
      res = DB.batch_results(
        DB.prepare("INSERT INTO tasks (title) VALUES (?) RETURNING id, title").bind(Railwork::D1.text(title))
      )
      id, stored_title = res.results[0].rows.first
      [201, headers, [JSON.generate({ "id" => id, "title" => stored_title })]]
    else
      [400, headers, ['{"error":"title must be a nonempty string up to 200 bytes"}']]
    end
  else
    [404, headers, ['{"error":"not found"}']]
  end
}
```

### 4. Run locally and validate

```sh
railwork build --target cloudflare
(cd dist && wrangler d1 execute DB --local --file ../db/001_create_tasks.sql)
railwork dev --port 8787
```

In another terminal:

```sh
curl -fsS http://localhost:8787/health
curl -fsS http://localhost:8787/tasks \
  -H 'Content-Type: application/json' -d '{"title":"Try Railwork"}'
curl -fsS http://localhost:8787/tasks
```

Expect HTTP `200`, `201`, and `200` with the created task. Validate the bundle before deploying:

```sh
railwork doctor --json --wasm dist/railwork.wasm
(cd dist && wrangler deploy --dry-run)
```

Compare Wrangler's uncompressed `Total Upload` with the [64 MiB Worker bundle limit](https://developers.cloudflare.com/workers/platform/limits/#worker-size). This is separate from Railwork's 25 MiB Wasm budget.

### 5. Deploy to Cloudflare

```sh
wrangler login
wrangler d1 create railwork-tasks
```

Update `database_id` in `config/database.yml`, then:

```sh
railwork build --target cloudflare
cd dist
wrangler d1 execute DB --remote --file ../db/001_create_tasks.sql
wrangler deploy
```

Protect mutating endpoints before exposing a Worker publicly. Pass secrets via `wrangler secret put`—never commit `.env` or `*.key` files into the app directory.

## Practical recipes

- **Cloudflare D1 (`railwork-d1`):** [D1 guide](docs/d1.md) — `batch_results`, `text`/`blob`/`exact_text`, atomic SQL guards, structured error phases, and migrating mixed `TEXT`/`BLOB` columns from v0.3.2 or earlier.
- **PostgreSQL (`railwork-pg`):** [PostgreSQL guide](docs/postgres.md) — `DATABASE_URL` secret and `Railwork::Postgres::WireClient` over TLS sockets. Hyperdrive object bindings are not auto-wired by the emitted Worker.
- **KV cache and background queues (`railwork`):** [Background guide](docs/background.md) — configure `RAILWORK_KV_BINDING`, `RAILWORK_D1_BINDINGS`, and `RAILWORK_QUEUES`. No implicit in-memory KV or Queue fallback exists.
- **MongoDB (`railwork-mongo`, experimental):** [MongoDB guide](docs/mongodb.md) — lightweight Mongoid compatibility over stateless OP_MSG; not validated for production.
- **Firebase (`railwork-firebase`, experimental):** [Firebase guide](docs/firebase.md) — REST clients and RS256 ID-token verifier; not validated for production.
- **Other emitters (experimental):** Vercel, Netlify, and AWS Amplify emitters are experimental and not validated in live staging.

## Compatibility and known limitations

| Supported | Known limitations / not supported |
| --- | --- |
| Rack APIs; compatible Rails 8 components and ActiveRecord adapters (`railwork-d1`, `railwork-pg`) | Arbitrary Rails Gemfiles. Native OS gems (`nokogiri`, `sqlite3`, `pg`, `grpc`, `vips`, `puma`) cannot run in Wasm. |
| Pure-Ruby gems staged via `railwork build --gems <dir>` | Automatic Bundler install for Wasm or compatibility guarantees for all pure-Ruby gems. |
| D1, PostgreSQL, KV, Queues, and Cron Triggers | Persistent writable disk across requests (embedded VFS is read-only). ActionCable WebSockets and delayed Active Job `enqueue_at` are not supported. |
| `String#unicode_normalize` for UTF-8 and US-ASCII (fixed in v0.4.0) | `UTF-16BE`, `UTF-16LE`, `UTF-32BE`, `UTF-32LE`, and `GB18030` are registered as dummy encodings (`UCS-2BE`/`UCS-4BE` aliases) without transcoders. |
| Built-in `Time` (e.g. `Time.utc(2026, 12, 23, 12, 0, 0).strftime("%Y-%m-%dT%H:%M:%SZ")`) | **`require "date"` and `require "time"` fail** with `LoadError: cannot load such file -- date_core` (`date_core` C extension is not linked in `libruby-static.a`). |
| Valid `scheduled` events with zero registered handlers return `200` (fixed in v0.4.0) | When one or more schedules are registered, mismatched cron expressions still return `500`. Invalid event payloads always return `500`. |
| Block iteration (`#each`, `#map`, `#each_slice`) | **`Enumerator#next` / manual `Fiber` switching:** reported intermittent failures under concurrent requests on one Ruby VM. Not reproduced in our local `workerd` stress tests (36/36 across pure, D1, `StopIteration`, interleaved, GC, and nested-fiber cases, plus 120/120 mixed slow-D1 bursts). Prefer block iteration until a minimal repro is isolated. |

## Measured artifacts and performance (v0.4.0 vs v0.3.2)

All numbers below were measured on this v0.4.0 revision against `v0.3.2` (`f32c1d1`) using local `workerd` / Miniflare (zero concurrent builds).

| Artifact | Bytes | Size (MiB) | SHA-256 |
| --- | ---: | ---: | --- |
| `v0.3.2` `rails-api-full` (`f32c1d1`) | 11,544,586 | 11.01 | `373A62B355AA4D710726E10D0869AEB01A36D9AC66DFB78AE9B49B8E41068F93` |
| `v0.4.0` `rails-api-full` | 11,676,476 | 11.14 | `8ADCB93239FFD8E46FF82164B2C8E13A0ECF6D5D6613101F47A9A2353CC64C79` |
| `v0.4.0` `d1-reading` | 10,356,631 | 9.88 | `7698C81496EF185BCB22A31983954CA32230677DCD3E765FE15A2FFF85F53F8C` |
| `v0.4.0` `d1-stock` | 10,379,166 | 9.90 | `7F9712BBD5255482500B9EB1FFE311F24CF2F6015F80E5072B47DBB2BC7FD0F4` |
| `v0.4.0` `http-compat` | 10,325,964 | 9.85 | `633C0465D58CC54F4E79D957FBA2402C2344F600009A1EC32460D92CB776E80A` |

Delta on `rails-api-full`: `+131,890 bytes` (`+1.14%`), well below the 25 MiB (`26,214,400` bytes) Wasm budget. Per-guest Wasm linear memory is `15.06 MB` (`v0.3.2`: `14.94 MB`, `+0.12 MB`).

| Warm workload (ms, p50 / p95 / max, 75 samples/group) | v0.3.2 (2 VMs) | v0.4.0 (2 VMs) |
| --- | ---: | ---: |
| `/health` | 18.26 / 70.12 / 493.65 | 14.10 / 35.28 / 103.53 |
| D1 `INSERT` | 21.65 / 109.50 / 365.26 | 17.62 / 54.83 / 79.26 |
| D1 `SELECT` | 26.76 / 116.27 / 321.19 | 20.35 / 53.90 / 140.43 |
| D1 `batch` (metadata-only) | 24.42 / 100.55 / 189.43 | 18.93 / 52.15 / 77.48 |
| D1 `batch_results` (mode 11 rowsets) | n/a | 18.32 / 44.60 / 63.76 |

Full cold-start trial data and 1-VM noisy-host notes are recorded in [v0.4.0 release notes](docs/release-v0.4.0.md).

## Documentation map

- [Release v0.4.0](docs/release-v0.4.0.md) — breaking changes, fixes, ADRs, compatibility, upgrade/rollback, benchmarks
- [Quickstart](docs/quickstart.md) — toolchain cache, CLI, verification
- [Architecture](docs/architecture.md) — Rust crates, ABI, ENV, concurrency, runtime limits
- [D1](docs/d1.md) — text/blob/exact_text, `batch_results`, outcome phases, migration
- [Background](docs/background.md) — named queues, cron, explicit bindings
- [Observability](docs/observability.md) — allowlisted host telemetry
- [Upgrading](docs/upgrading.md) — upgrade and rollback checklist
- [PostgreSQL](docs/postgres.md), [MongoDB](docs/mongodb.md) (experimental), [Firebase](docs/firebase.md) (experimental), [Svelte and Inertia](docs/svelte-inertia.md)
- [AGENTS.md](AGENTS.md) and [llms.txt](llms.txt)
