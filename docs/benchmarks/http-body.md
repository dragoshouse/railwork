# HTTP body copy benchmark

In a single isolate, the Ruby VM remains serialized. For an idle VM the candidate copies the HTTP frame directly into the guest allocation rather than allocating and copying a complete intermediate JavaScript frame. Requests that must wait still own their bytes before the first suspension. The response owns a copy of the guest bytes as before.

Build `examples/v8-hello-rack` once via `railwork build --app examples/v8-hello-rack --target cloudflare --out dist/perf-echo`. Prepare two copies of the distribution, keeping `railwork.wasm` and `worker.js` identical. In each copy, replace `host/*.js` with the output of `pnpm --filter @railwork/host-wintercg build` on the corresponding Git revision. Run:

```sh
node docs/benchmarks/http-body.mjs dist/perf-before dist/perf-after
```

The benchmark compares 160 warm local workerd requests per variant and body size, after 20 warmups per case. It reads and checks each full echo, alternates the order of the variants, and reports p50/p95/p99. This measures a sequential HTTP workload, not Rails boot, database latency or production traffic.

For a second workload using the prebuilt `examples/rails-api-full` verification Wasm, pass `--discard`. It posts synthetic bodies to an unmatched route and checks the complete JSON 404 in both variants. The guest receives the request but the application neither parses nor echoes its body. [Raw timings](http-body-workerd.json) are a single local run; the 256 KiB p95 worsened, so the results do not establish a general tail-latency improvement. The 2 MiB case showed a lower median and p95.

The [echo timings](http-body-echo-workerd.json) also cover 160 samples per variant and size. At 2 MiB the median was 52.48 → 50.16 ms, but p95 increased from 73.38 to 81.02 ms. The 1 KiB median was effectively flat. Taken together, these runs support a small large-body median gain, not an improvement in p95 across workloads.
