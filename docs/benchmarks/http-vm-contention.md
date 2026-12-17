# Experimental Cloudflare read lane

Railwork uses one Ruby VM by default. An opt-in second VM can keep selected short reads moving while the primary VM waits for slow I/O. The two VMs share the compiled Wasm module but not Ruby globals, mutable cache, linear memory, or socket state. Each still serializes calls through its existing JSPI guard. This isolates waiting on I/O; it does not parallelize Ruby CPU work.

For a stateless Cloudflare app with short D1 reads, start by enabling only measured endpoints:

```toml
[vars]
RAILWORK_HTTP_VMS = "2"
RAILWORK_HTTP_VM_ROUTES = "GET /health,GET /tasks"
```

Routes are exact request method and URL pathname, not patterns. Non-allowlisted endpoints, all writes, queues and cron keep using the primary VM. Do not list a PostgreSQL or other TCP-dependent route: the read guest has no TCP adapter. Only list short endpoints that do not mutate local state, and keep mutable state or shared cache in external bindings. Both guests may boot application code, so startup must be safe to repeat and must not perform side effects. This has not been validated on remote Cloudflare. Return to one VM by removing both variables or setting `RAILWORK_HTTP_VMS = "1"`.

The fixture uses one isolate, an injected 100 ms D1 delay, short follow-up requests with response verification, and the same Wasm in both modes. It pins the synthetic slow read to the primary lane and sends short reads through the read lane. It is not a PostgreSQL throughput benchmark or a production latency estimate. A second VM doubles the fixture's measured Wasm linear memory (15 to 30 MiB); Cloudflare's [isolate limit](https://developers.cloudflare.com/workers/platform/limits/#memory) also counts JS heap and other Wasm allocations. Measure the real app in staging before enabling this.

```sh
node docs/benchmarks/http-vm-contention.mjs --dist dist/rails-api-full --vms 1 --rounds 20
node docs/benchmarks/http-vm-contention.mjs --dist dist/rails-api-full --vms 2 --rounds 20
node examples/rails-api-full/verify.mjs --dist dist/rails-api-full --http-vms 2
```

[Raw local results](http-vm-contention-workerd.json): three paired runs, alternating execution order, 3000 verified responses. Median of the three run p95s while the lane was contended:

- Health: 193.47 → 100.13 ms.
- Short D1 reads: 186.01 → 95.4 ms.

Both configurations passed the workerd fixture's D1/PG mixed workload, queue acknowledgments and protected HTTP queue route. A generic shared pool was not used: a mixed D1/PostgreSQL test did not complete reliably under that design. The committed implementation reserves the original lane for PostgreSQL and all other non-selected work.
