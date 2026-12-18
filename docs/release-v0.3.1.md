# Railwork v0.3.1

This source release is a technical preview. Cloudflare Workers with D1 or PostgreSQL remains the primary target. It does not establish compatibility with an unmodified Rails application.

- **Fewer copies for large requests.** The host writes the HTTP request frame directly into guest memory when the VM is free. Queued requests still own their bytes until execution. In the local 2 MiB echo fixture, the median moved from 52.48 to 50.16 ms; p95 moved from 73.38 to 81.02 ms. This is not a general tail-latency improvement.
- **Experimental Cloudflare read lane, off by default.** A second isolated Ruby VM can serve allowlisted GET/HEAD endpoints while the primary VM waits on I/O. Other requests, PostgreSQL/TCP, writes, queues and scheduled jobs remain on the primary VM. Use only short, stateless endpoints and ensure app startup is safe to repeat. In the local slow-D1 fixture, short-read p95 moved from 186.01 to 95.40 ms; the fixture's Wasm linear memory moved from 15 to 30 MiB. This does not make D1 run queries in parallel and has not been tested on remote Cloudflare.
- **Clearer deployment-size guidance.** The quickstart separates the 25 MiB Railwork Wasm budget from Cloudflare's 64 MiB uncompressed Worker bundle limit.

Build the CLI, host and Wasm together from this version. No feature flag or configuration change is needed for the request copy optimization. To try the second VM in staging, follow the [read-lane guide](https://github.com/dragoshouse/railwork/blob/v0.3.1/docs/benchmarks/http-vm-contention.md). To return to one VM, remove both lane variables or set `RAILWORK_HTTP_VMS = "1"`.

## Verification

Local workerd on the same 10.95 MiB Wasm (11,485,912 bytes): one VM 14 ms median cold start and 20.14 MB estimated isolate memory; with the experimental lane 15 ms and 35.08 MB. The verifier passed with one and two VMs, including D1 and PostgreSQL, private queue dispatch, and runtime secret isolation. Rust (40 tests), host (28 tests), Ruby and TypeScript checks passed. Local fixture results are not production measurements.
