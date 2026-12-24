# Railwork

**Run Ruby APIs on V8 isolates.** Railwork targets Rails 8 and Rack on CRuby 3.3 compiled to `wasm32-wasip1`. Write your application in Ruby; you don't need to write Rust.

**Status: v0.4.0 release candidate (local, unpublished).** Cloudflare Workers with D1 or PostgreSQL is the primary supported target. Vercel, Netlify, and AWS Amplify emitters are experimental, as are the MongoDB and Firebase adapters. A standard Rails app may need changes to its dependencies and boot path. The [optional Cloudflare read lane](docs/benchmarks/http-vm-contention.md) is experimental and off by default. See [v0.4.0 release notes](docs/release-v0.4.0.md) for ADRs, breaking changes, and upgrade/rollback checklists.

## Prerequisites and installation

Use Git, Ruby **3.3.3 or newer**, Bundler **2.5.22** (the example lockfile version), Node.js **22.23.1**, and `curl` and `tar` on PATH. You'll also need Rust with the WASI target to **build** from this source release, and a Cloudflare account only when you're ready to deploy. The commands below use a POSIX shell (Git Bash on Windows is fine; the managed installer uses the Windows system `tar.exe` for ZIP extraction).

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

Put Cargo's bin directory on PATH if `railwork` isn't found. Keep the checkout: the CLI uses the runtime source and compiled JS host from it. The locked JS dependencies include Miniflare and workerd for the verification harness; Wrangler runs local Workers and deploys.

On the first `railwork build`, the CLI downloads prebuilt `libruby`, `wasm-opt` (Binaryen), and `wizer`, compares their SHA-256 digests against pinned values, and extracts them under `~/.railwork/toolchains/`. This avoids building those dependencies from source, **not** installing Rust: the CLI still invokes Cargo to compile Railwork. Set `RAILWORK_HOME` to move the cache, or see the [quickstart notes](docs/quickstart.md) for explicit tool overrides.

## Quickstart: a D1 API from the Rails 8 scaffold

The scaffold produces Rails 8 source files. **For the end-to-end smoke deployment below, use the small Rack API**: a stock Rails 8 dependency graph includes native Nokogiri, and v0.2 does not automatically install or stage a Wasm-compatible Rails stack. The Rails model and controller are shown separately for apps that can already boot their Rails dependencies in Wasm.

### 1. Generate the app

From the checkout root:

```sh
railwork new railwork-tasks --db d1
cd railwork-tasks
```

To generate the optional Svelte 5 frontend too, use `railwork new railwork-tasks --db d1 --frontend svelte` **instead of** the first command. See [Svelte and Inertia](docs/svelte-inertia.md) for the frontend build.

### 2. Check the generated files

The scaffold produces `config.ru`, `config/application.rb`, `config/environment.rb`, `config/routes.rb` and a Gemfile like this. From an in-repo app directory, these relative paths are equivalent to the local paths emitted by the CLI:

```ruby
source "https://rubygems.org"

gem "rails", "~> 8.0.0"
gem "railwork", path: "../gems/railwork"
gem "railwork-d1", path: "../gems/railwork-d1", require: "railwork_d1"
```

Generate and commit `Gemfile.lock` so the packer knows to include `railwork-d1`:

```sh
bundle _2.5.22_ lock --add-platform ruby
```

In `config/database.yml`, replace the database name with `railwork-tasks`. The local smoke test can use the placeholder ID; replace it with a real ID before remote use.

```yaml
production:
  adapter: railwork_d1
  binding: DB
  database_name: railwork-tasks
  database_id: 00000000-0000-0000-0000-000000000001
```

The **built** `dist/wrangler.toml` has the following shape (the app-root scaffold config is not the one to deploy):

```toml
name = "railwork-tasks"
main = "worker.js"
compatibility_date = "2026-07-01"

[[d1_databases]]
binding = "DB"
database_name = "railwork-tasks"
database_id = "00000000-0000-0000-0000-000000000001"
```

The CLI adds the Wasm module rule and writes this file on each build. Make durable D1 changes in `config/database.yml`.

### 3. Create the table and add endpoints

Create the `db/` directory and save this as `db/001_create_tasks.sql`. D1 schema changes in this guide use Wrangler, not `rails db:migrate`.

```sql
CREATE TABLE IF NOT EXISTS tasks (
  id INTEGER PRIMARY KEY,
  title TEXT NOT NULL
);
```

For a Rails app that already boots with a compatible, staged gem set, these are the corresponding model, migration, controller, and route. The migration describes the same table as the SQL above; don't run both against the same database.

```ruby
# db/migrate/20261216000000_create_tasks.rb
class CreateTasks < ActiveRecord::Migration[8.0]
  def change
    create_table :tasks do |t|
      t.string :title, null: false
    end
  end
end

# app/models/task.rb
class Task < ActiveRecord::Base
  validates :title, presence: true, length: { maximum: 200 }
end

# app/controllers/tasks_controller.rb
class TasksController < ActionController::API
  def index
    render json: Task.order(id: :desc).limit(100)
  end

  def create
    task = Task.new(params.require(:task).permit(:title))
    if task.save
      render json: task, status: :created
    else
      render json: { errors: task.errors.full_messages }, status: :unprocessable_entity
    end
  end
end

# Inside Rails.application.routes.draw in config/routes.rb:
resources :tasks, only: %i[index create]
```

**For this smoke test**, replace the scaffold's `config.ru` with the following Rack app. It uses Railwork's D1 bridge directly, with fixed SQL and a bound parameter for the title. It doesn't load Rails or Nokogiri. Its POST accepts a top-level `title` rather than the Rails controller's nested `task`.

```ruby
require "railwork_d1"
require "json"
require "stringio"

def d1(sql, title: nil)
  mode = title ? 2 : 1 # D1 run for INSERT, all for SELECT
  request = [2].pack("C") + "DB".b + [mode, 1, sql.bytesize].pack("CvV") + sql.b
  request << [title ? 1 : 0].pack("v")
  request << [3, title.bytesize].pack("CV") << title.b if title
  bytes = Railwork::D1.exec_frame(request)
  raise "D1 request failed" unless bytes && bytes.getbyte(0) == 1

  result = StringIO.new(bytes)
  result.read(1)
  _changes, id, columns = result.read(14).unpack("Vq<v")
  return id if title

  # The SELECT below returns a single text column and one row.
  columns.times { result.read(result.read(2).unpack1("v")) }
  raise "Unexpected D1 result" unless result.read(4).unpack1("V") == 1
  tag, length = result.read(5).unpack("CV")
  raise "Expected D1 text" unless tag == 3
  result.read(length)
end

run lambda { |env|
  headers = { "content-type" => "application/json", "cache-control" => "no-store" }
  case [env["REQUEST_METHOD"], env["PATH_INFO"]]
  when ["GET", "/health"]
    [200, headers, ['{"status":"ok"}']]
  when ["GET", "/tasks"]
    sql = "SELECT json_group_array(json_object('id', id, 'title', title)) AS body FROM (SELECT id, title FROM tasks ORDER BY id DESC LIMIT 100)"
    [200, headers, [d1(sql)]]
  when ["POST", "/tasks"]
    begin
      body = JSON.parse(env.fetch("rack.input").read(4097).to_s)
      title = body.is_a?(Hash) ? body["title"] : nil
    rescue JSON::ParserError
      title = nil
    end
    if title.is_a?(String) && !title.strip.empty? && title.bytesize <= 200
      id = d1("INSERT INTO tasks (title) VALUES (?)", title: title)
      [201, headers, [JSON.generate({ "id" => id, "title" => title })]]
    else
      [400, headers, ['{"error":"title must be a nonempty string up to 200 bytes"}']]
    end
  else
    [404, headers, ['{"error":"not found"}']]
  end
}
```

### 4. Run locally and try it

From `railwork-tasks/`, build once to generate the local D1 binding, then initialize its local schema. `railwork dev` rebuilds and runs Wrangler from `dist/`, where Wrangler keeps the local database state.

```sh
railwork build --target cloudflare
(cd dist && wrangler d1 execute DB --local --file ../db/001_create_tasks.sql)
railwork dev --port 8787
```

If you are not changing Ruby files and want to reuse the existing build, run `(cd dist && wrangler dev --port 8787)` instead of `railwork dev --port 8787`. In another terminal:

```sh
curl -fsS http://localhost:8787/health
curl -fsS http://localhost:8787/tasks \
  -H 'Content-Type: application/json' -d '{"title":"Try Railwork"}'
curl -fsS http://localhost:8787/tasks
```

Expect a health response, a created task with an ID, then an array containing that task. This sequence was exercised against local D1, with HTTP 200 / 201 / 200.

### 5. Validate and build for Cloudflare

Stop the local server before rebuilding. `doctor` reports unsupported dependencies, risky input files, and the artifact size when available. It isn't a full test of Rails boot. A transitive Nokogiri warning is expected with the generated Rails Gemfile; the Rack app above doesn't load it.

```sh
railwork doctor --json
railwork build --target cloudflare
railwork doctor --json --wasm dist/railwork.wasm
(cd dist && wrangler deploy --dry-run)
```

Compare Wrangler’s uncompressed `Total Upload` with the [64 MiB Worker bundle limit](https://developers.cloudflare.com/workers/platform/limits/#worker-size), which applies to both Free and Paid. The gzip number is informational. This limit is separate from Railwork’s 25 MiB Wasm budget. A dry run checks packaging, not deployment or Rails boot.

### 6. Create the remote database and deploy

Use a test account or an isolated D1 database. The sample write endpoint is unauthenticated: protect the Worker before exposing it to other people.

```sh
wrangler login
wrangler d1 create railwork-tasks
```

Copy the returned database UUID into `config/database.yml`. From `railwork-tasks/`:

```sh
railwork build --target cloudflare
cd dist
wrangler d1 execute DB --remote --file ../db/001_create_tasks.sql
wrangler deploy
```

Use the Worker URL printed by Wrangler in place of `http://localhost:8787` to check `/health` and, in your protected test environment, the task endpoints.

The D1 smoke app doesn't need secrets. For a Rails app that uses encrypted credentials or a PostgreSQL app that reads its URL from the environment, set the applicable [Worker secrets](https://developers.cloudflare.com/workers/configuration/secrets/) on that Worker before sending it traffic. Run these in `dist/`:

```sh
wrangler secret put RAILS_MASTER_KEY
wrangler secret put SECRET_KEY_BASE
wrangler secret put DATABASE_URL
```

Provide only what your app uses. The scaffold's Rails boot reads `SECRET_KEY_BASE`, and D1 itself needs neither `DATABASE_URL` nor a Rails master key. Worker string bindings reach Ruby `ENV` before normal Rack boot. A plain `.env` or unexpected `*.key` makes the build fail; the packer excludes Rails key files and private `.env.*` variants, leaving `.env.example` eligible. Keep **other** secrets out of the app input too: those filename rules don't cover every credential file.

## Practical recipes

Declare the adapter gem in the app's Gemfile and regenerate `Gemfile.lock` before rebuilding. The CLI selects bundled Railwork adapters from that lockfile. The following integrations are independent; you don't need all of them in one Worker.

### Cloudflare D1: `railwork-d1`

Load `railwork_d1` and use the D1 `database.yml` shown above. With a booting Rails stack and the model/table in place:

```ruby
ActiveRecord::Base.transaction do
  Task.connection.execute("INSERT INTO tasks (title) VALUES ('First task')")
  Task.connection.execute("INSERT INTO tasks (title) VALUES ('Second task')")
end
```

Buffered writes are submitted together in an atomic `db.batch`. Avoid reads after buffered writes and nested transactions; the adapter can raise `Railwork::D1BatchIsolationError`. Test application operations that issue implicit reads (for example, some validations) before relying on a buffered transaction.

### PostgreSQL: `railwork-pg`

Load `railwork_pg`. Rails-style connection config, with `DATABASE_URL` set as a Worker secret:

```yaml
production:
  adapter: railwork_postgresql
  url: <%= ENV.fetch("DATABASE_URL") %>
  sslmode: require
```

In Ruby with Rails booted, `ActiveRecord::Base.connection.select_value("SELECT 1")` checks the connection. In a Rack app without Rails you can use `Railwork::Postgres::WireClient`:

```ruby
require "railwork_pg"
require "uri"

url = URI.parse(ENV.fetch("DATABASE_URL"))
client = Railwork::Postgres::WireClient.new(
  host: url.host, port: url.port || 5432, database: url.path.delete_prefix("/"),
  username: URI.decode_www_form_component(url.user),
  password: URI.decode_www_form_component(url.password),
  sslmode: "require"
)
begin
  result = client.exec("SELECT 1")
  puts result.rows.inspect
ensure
  client.disconnect!
end
```

Use a reachable TLS endpoint and a restricted database role. For [Hyperdrive](https://developers.cloudflare.com/hyperdrive/get-started/), the generated Worker does **not** wire or convert the object binding. A custom Worker host would have to take the binding's `connectionString` and pass it as string `env.DATABASE_URL` at runtime. Validate that connection and its TLS settings on your target; the published local benchmark used a simulated PostgreSQL peer, not Hyperdrive.

### MongoDB: `railwork-mongo` (experimental)

Load `railwork_mongo` rather than adding the upstream Mongoid gem for this example. Supply a runtime `MONGODB_URI` for a reachable MongoDB host, using a single-host `mongodb://` URI.

```ruby
require "railwork_mongo"

Mongoid.load_configuration(
  "clients" => { "default" => { "uri" => ENV.fetch("MONGODB_URI") } }
)

class Note
  include Mongoid::Document
  field :title, type: String
end

note = Note.create!(title: "From Railwork")
puts Note.find(note.id).title
```

This is Railwork's lightweight Mongoid compatibility layer over stateless OP_MSG and native BSON, not full Mongoid support.

### Firebase: `railwork-firebase` (experimental)

Load `railwork_firebase`. Give the clients a valid access token with the required permissions (or a `Railwork::Firebase::ServiceAccount` instance). Verify any separate client-provided ID token against the expected project before trusting its claims.

```ruby
require "railwork_firebase"

project = ENV.fetch("FIREBASE_PROJECT_ID")
token = ENV.fetch("FIREBASE_ACCESS_TOKEN")

firestore = Railwork::Firebase::Firestore.new(project_id: project, auth_token: token)
firestore.set_document("notes/demo", { "title" => "Railwork" })

rtdb = Railwork::Firebase::RTDB.new(
  database_url: ENV.fetch("FIREBASE_DATABASE_URL"), auth_token: token
)
rtdb.set("notes/demo", { "title" => "Railwork" })

# In a request handler, supply the raw ID token, not the "Bearer " prefix.
def firebase_claims(id_token)
  Railwork::Firebase::Auth.new(project_id: ENV.fetch("FIREBASE_PROJECT_ID"))
    .verify_id_token(id_token)
end
```

The clients use REST. The verifier checks RS256 against trusted Firebase signing material and validates project claims. Put OAuth credentials in runtime secrets, not in the snapshot.

### Cache and jobs: `railwork`

Add bindings to your deployment Wrangler config after the build (or keep and pass your own config so regeneration doesn't overwrite them). Use the IDs and names of resources you've created in your account:

```toml
[[kv_namespaces]]
binding = "RAILWORK_KV"
id = "YOUR_KV_NAMESPACE_ID"

[[queues.producers]]
binding = "RAILWORK_QUEUE"
queue = "railwork-jobs"

[[queues.consumers]]
queue = "railwork-jobs"
```

With Rails and Active Job loaded and the Railwork Railtie installed:

```ruby
Rails.cache.write("greeting", "hello", expires_in: 120)
Rails.cache.read("greeting") # => "hello"

class AuditJob < ActiveJob::Base
  queue_as :default

  def perform(task_id)
    Rails.logger.info("Processed task #{task_id}")
  end
end

AuditJob.perform_later(1)
```

The generated Worker maps `RAILWORK_QUEUE` to the `default` queue and validates any explicitly declared `RAILWORK_KV_BINDING`, `RAILWORK_D1_BINDINGS`, or `RAILWORK_QUEUES` at startup. There is **no** implicit in-memory KV or Queue fallback: calling `Railwork::KV` or `Rails.cache` without a configured KV binding raises `Railwork::KV::ConfigurationError`, and remote KV outages raise `Railwork::KV::ProviderError` without turning into misses or leaking provider text. Non-KV and non-D1 apps start cleanly when those bindings are omitted. Cloudflare calls the dedicated `queue(batch, env, ctx)` handler, which acknowledges each successful message and retries each failure. There is no public queue HTTP route. Make jobs idempotent. To configure multiple named queues or Cron Triggers, see [Background execution](docs/background.md). Delayed Active Job enqueue is not supported; it raises rather than publishing immediately.

## Compatibility and runtime guardrails

| What works or is available | Not supported or not a drop-in replacement |
| --- | --- |
| Rack APIs; Rails 8 components, ActiveRecord adapters and ActiveJob integration with a compatible gem set | Arbitrary Rails bundles. Native OS gems such as `nokogiri`, `sqlite3`, `pg`, `grpc`, `vips` and `puma` should not be loaded. |
| Pure-Ruby gems whose Wasm dependencies and runtime APIs are supported; stage unpacked external gem `lib/` trees with `railwork build --gems <directory>` | Automatic Bundler install or a guarantee that all pure-Ruby gems work. |
| D1, PostgreSQL, KV and Queues for persistent application state | Persistent disk writes, including across requests. The embedded VFS is read-only; don't assume a writable `/tmp` inside the Worker. |
| Svelte 5 static asset build; a separately configured CDN or a separately validated Inertia frontend | A generated Inertia integration or ActionCable WebSocket support in the Worker emitter. |

Only use Wizer preload for code that can initialize without runtime secrets or network access. Keep those operations in normal boot or in request handling.

## Architecture, benchmarks, and agent docs

```text
protocol/abi.toml -> generated Rust / Ruby / TypeScript ABI
app + locked adapters -> Rust / CRuby wasm32-wasip1 -> in-binary Asyncify
  -> Wizer snapshot -> WinterCG JSPI host -> Worker fetch and queue
```

The [v0.4.0 release notes](docs/release-v0.4.0.md) record controlled alternating (`B, C, C, B, B, C`) local `workerd` measurements for the `rails-api-full` verification fixture (`hardening/enterprise-serverless` vs base `35bf4e2`), using local D1 with Miniflare and simulated PostgreSQL, MongoDB, and Firebase upstreams.

| Check | Verified result (v0.4.0 RC, 1 VM) |
| --- | ---: |
| Pruned Wasm (`rails-api-full`) | 11.15 MiB (`11,692,573 bytes`, budget `< 25 MiB`) |
| Cold start, pooled median across 3×3 fresh isolates | 14.0 ms (baseline `35bf4e2`: 14.0 ms; budget `< 25 ms`) |
| Estimated isolate memory | 20.40 MB (2 VMs: 35.46 MB) vs. the [128 MB Workers limit](https://developers.cloudflare.com/workers/platform/limits/#memory) |
| Rust workspace tests | 41/41 |
| WinterCG JS host tests | 38/38 |
| Ruby unit & ABI tests | All passing (D1 text/binary, outcomes, ABI v0.1–v0.4, source encoding, KV store) |
| Enterprise `workerd` E2E (`verify-enterprise.mjs`) | 10/10 groups passing (incl. 2-Worker 12× concurrent idempotency + 409 conflict) |

The memory estimate combines Wasm linear memory with a JS heap probe; it is not the workerd process working set or a production guarantee.

For deeper guidance, start with [quickstart](docs/quickstart.md), [architecture](docs/architecture.md), [D1](docs/d1.md), [background](docs/background.md), [observability](docs/observability.md), [upgrading](docs/upgrading.md), [release v0.4.0](docs/release-v0.4.0.md), [PostgreSQL](docs/postgres.md), [MongoDB](docs/mongodb.md), [Firebase](docs/firebase.md), or [Svelte and Inertia](docs/svelte-inertia.md). [AGENTS.md](AGENTS.md) and [llms.txt](llms.txt) provide the contributor constraints and a compact reading map for AI coding agents.
