# HTTP behavior on WinterCG

Railwork uses a single Ruby VM per isolate and keeps each dispatch under the isolate mutex until its linear-memory buffers have been released. A queued request whose signal is already aborted is not dispatched. An in-flight Ruby call is not preempted; cancellation must not permit a second call to overlap an active Ruby VM. Outbound HTTP uses the request signal when available. An injected host fetch should honor the signal. D1, KV, and native sockets have separate platform semantics; these HTTP settings do not impose a deadline on those operations.

| Setting (string Worker binding) | Host option | Default | Allowed |
| --- | --- | ---: | ---: |
| `RAILWORK_MAX_REQUEST_BODY_BYTES` | `maxRequestBodyBytes` | 8 MiB | 1–33,554,432 bytes |
| `RAILWORK_MAX_RESPONSE_BODY_BYTES` | `maxResponseBodyBytes` | 8 MiB | 1–33,554,432 bytes |
| `RAILWORK_MAX_OUTBOUND_BODY_BYTES` | `maxOutboundBodyBytes` | 8 MiB | 1–33,554,432 bytes |
| `RAILWORK_OUTBOUND_TIMEOUT_MS` | `outboundTimeoutMs` | 30,000 ms | 1–120,000 ms |

Use integer byte values such as `"1048576"` (1 MiB). Invalid values are rejected when initializing the host. Inbound bodies exceeding the limit receive HTTP 413 before Ruby runs. A Rack response over the limit is closed and replaced with HTTP 502, without sending a partial body. Outbound fetch timeouts, cancellations and oversized responses surface to Ruby as `IOError`, as with other failures of the host HTTP bridge. The outbound deadline covers the fetch and reading its response body, not the application request as a whole.

The ABI still requires buffered bodies. The host reads inbound and outbound responses in bounded chunks and stops reading above the configured cap. Rack bodies are accumulated as binary bytes, with byte counts checked before append, and a body exposing `close` is closed after dispatch. There is no client-to-Ruby streaming, Rack hijack, WebSocket upgrade, or incremental response delivery. The caps bound an individual message, not aggregate traffic or app-internal allocations. An application that handles large transfers should have the Worker route them directly to object storage without passing through Railwork.

`HEAD`, `204`, `205`, and `304` do not enumerate a Rack body. `HEAD` and `304` may retain a supplied representation length; `204` removes content length and transfer encoding. To emit several cookies, return an array of values for the `set-cookie` header. Each value remains separate, including cookies containing a comma in their expiry date.

## Local check

From the repository root, build the WinterCG host and then a dedicated HTTP example. It uses only fake data and does not require a database or external credentials.

```sh
pnpm install --frozen-lockfile
pnpm --filter @railwork/host-wintercg build
cargo run --locked -p railwork-cli -- build --app examples/http-compat --out dist/http-compat
node examples/http-compat/verify.mjs dist/http-compat
ruby gems/railwork/test/rack_bridge_http_test.rb
node --test packages/host-wintercg/test/http.test.mjs
```
