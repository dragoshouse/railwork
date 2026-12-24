# D1 acknowledgment boundary: local verification

Baseline enterprise commit d1ae2e9044e235e2138c74b1015e8f88691a6510;
compatibility reference 35bf4e26196b4b42ceb7b37cf3e99a5065b31.
Provider fault shapes are synthetic, not claims about production D1.

## Original behavior reproduced on emitted Worker

Baseline Wasm SHA-256: D1AAEB5A91494C4EF46945E1B3A2B91DDF4A27D922F1F6975A8A1341C9123265.
Every case calls the mutation batch once. Effects are independent D1 counts
of business effects, outbox entries, and receipts.

| Synthetic response | Old HTTP status/result | Old D1 effects |
| --- | --- | --- |
| Valid positive batch | 200 applied, not replayed | 1 / 1 / 1 |
| Missing success, no change | 200 applied, not replayed | 0 / 0 / 0 |
| String "false", no change | 200 applied, not replayed | 0 / 0 / 0 |
| Missing middle acknowledgment, no change | 200 applied, not replayed | 0 / 0 / 0 |
| Missing success after real commit | 200 applied, not replayed | 1 / 1 / 1 |
| Wrong cardinality after real commit | 200 applied, replayed | 1 / 1 / 1 |
| Throw after real commit | 200 applied, replayed | 1 / 1 / 1 |
| Explicit complete rollback | 500 write_outcome_unknown, no phase | 0 / 0 / 0 |

Three cases acknowledged writes despite no receipt, order, or stock change.
An independent receipt read, not repeating the mutation, resolves an ambiguous commit.

## Local verification

- Locked ABI codegen check, TypeScript typecheck and Rust workspace: pass, 41 Rust tests.
- Emitted host suite: 40 tests passed before replacing the old static compatibility
  check. The new pinned historical-host compatibility passed its targeted six-test run.
- Ruby syntax, D1 ABI compatibility (7 checks), D1 outcomes (8 tests, 73
  assertions), precision, and result boundary (4 tests, 24 assertions): pass.
- Real Active Record 8.0.5.1: 3 tests, 22 assertions; valid
  StatementInvalid#cause and direct typed commit error. This is a local native adapter
  test, not a claim that the example's 8.1.4.1 lock starts in the Wasm runtime.
- The pinned historical host runs from local Git objects. It refuses modes 8–11
  before calling D1 and preserves legacy 1–6 frame bytes. No fallback reissues a mutation.
- Doctor: existing Wasm passes the size limit; existing Nokogiri warning remains visible.

The separately named acceptance-kit files were not available in the workspace
or Library. This branch adds independent fixtures, not the originally named files.
Full candidate acceptance requires fresh build, both runtime modes, the paired
cold trials, and matched enterprise/HTTP compatibility checks; those gates remain pending.

## Interim corrected artifact: emitted Worker + workerd

Wasm SHA-256 C5CCA7049B19B67575A59D7B570188A0D2DA034FBA7939E54EC821A4FEB43FD1.
It includes the inert probe file in the VFS; the final build keeps it outside.
The following results are evidence for this artifact, not final build acceptance.

| Synthetic response | Corrected HTTP status/result | Corrected D1 effects |
| --- | --- | --- |
| Valid positive batch | 200 applied, not replayed | 1 / 1 / 1 |
| Missing success, no change | 500 write_not_confirmed, outcome_unknown/protocol | 0 / 0 / 0 |
| String "false", no change | 500 write_not_confirmed, outcome_unknown/protocol | 0 / 0 / 0 |
| Missing middle acknowledgment, no change | 500 write_not_confirmed, outcome_unknown/protocol | 0 / 0 / 0 |
| Missing success after real commit | 200 applied from receipt, replayed | 1 / 1 / 1 |
| Wrong cardinality after real commit | 200 applied from receipt, replayed | 1 / 1 / 1 |
| Throw after real commit | 200 applied from receipt, replayed | 1 / 1 / 1 |
| Explicit complete rollback | 500 write_not_confirmed, confirmed_rollback/provider | 0 / 0 / 0 |

8/8 cases, exactly one mutating batch in every case. The explicit rollback
marker belongs to the synthetic adapter contract; the Cloudflare D1Result
documentation does not advertise it.

Full emitted E2E suite passed in one and two VM modes, including 12/12 named
D1 requests and 10/10 consecutive JSPI payloads, secret hygiene and ENV,
queue retry/ack and public route exclusion, and adapter smoke. Wasm was 11.15 MiB.
One VM: cold samples 22/20/23 ms (median 22), estimated memory 20.41 MB.
Two VMs: cold samples 22/19/13 ms (median 19), estimated memory 35.47 MB.
The 25 ms median ceiling passed in these intermediate runs; they missed the
aspirational 15 ms target and are not the matched 3-trial comparison.

The current committed host passes 40/40 including the pinned historical host
and the rejection of an explicitly undefined requested rowset.

## Final emitted API verification

Code SHA: af721a45d7169aeb68ce20a8ab6d742ecbcd640f (later commits contain
verification notes). API artifact SHA-256:
597AB34D0A5CF8ACA687CB826F0579288244D756D1133DFD4A53697FD9DC083C.
Wasm is 11,704,340 bytes (11.16 MiB), below the 25 MiB ceiling, with
18 imports and no Asyncify imports. The same eight assertions and per-table
counts in the corrected table above passed on this final artifact (exit 0).

The main gates below ran from the repository root. A zero exit reports a local
success; the native-extension advisory from doctor is not removed.

| Command | Exit / result |
| --- | --- |
| cargo run --locked -p xtask -- codegen --check | 0 |
| cargo test --workspace --locked | 0, 41 tests |
| pnpm -r run typecheck | 0 |
| pnpm --filter @railwork/host-wintercg run build | 0 |
| node --test packages/host-wintercg/test/*.test.mjs | 0, 40 tests |
| ruby -c (modified Ruby sources and tests) | 0 |
| ruby gems/railwork-d1/test/native-active-record-ack.rb | 0, 3 tests/22 assertions |
| cargo run --locked -p railwork-cli -- doctor --app examples/rails-api-full --json | 0 |
| node examples/rails-api-full/verify.mjs --dist dist/rails-api-full-d1-final --build-hygiene | 0, one VM |
| node examples/rails-api-full/verify.mjs --dist dist/rails-api-full-d1-final --hygiene-fixture --http-vms 2 | 0, two VM |
| node tests/workerd/d1-acknowledgements.mjs dist/rails-api-full-d1-final | 0, 8 cases |
| cargo run --locked -p railwork-cli -- doctor --app examples/rails-api-full --wasm dist/rails-api-full-d1-final/railwork.wasm --json | 0 |
| node tests/workerd/d1-cold-paired.mjs dist/rails-api-full dist/rails-api-full-d1-final | 0, 36 isolates |
| node examples/rails-api-full/verify-enterprise.mjs dist/rails-api-full-d1-final dist | 0, final API + existing auxiliary artifacts |

Full one- and two-VM gate cold samples: 11/11/12 ms (median 11) and
12/11/15 ms (median 12). Estimated memory: 20.41 MB and 35.47 MB,
respectively, below the 128 MB ceiling. Both passed the secret-handling,
queue, adapter, and concurrency checks. Enterprise observed one effect,
one outbox row, one receipt over 12 concurrent requests split across two
Workers, then HTTP 409 for a conflicting payload without another mutation.

### Matched cold control, all samples in milliseconds

Measurement starts when the route first needs its guest and ends when the
guest is constructed; it is not full request latency. It measures first
boot in each configured mode, not the sum of two lazy guest startups.
Both artifacts use the same local workerd harness, alternating order on
trial 2. The auxiliary builds began only after the timed trials finished.

| Trial | VMs | Control samples | Final samples | Control median | Final median |
| --- | ---: | --- | --- | ---: | ---: |
| 1 | 1 | 18/11/16 | 14/15/12 | 16 | 14 |
| 1 | 2 | 19/13/14 | 16/13/13 | 14 | 13 |
| 2 | 1 | 11/12/11 | 13/17/11 | 11 | 13 |
| 2 | 2 | 13/11/18 | 12/12/11 | 13 | 12 |
| 3 | 1 | 11/12/11 | 11/14/11 | 11 | 11 |
| 3 | 2 | 12/14/12 | 13/13/16 | 12 | 13 |

12/12 medians meet the 25 ms ceiling. Two candidate medians rose by 2 ms
and 1 ms; these short local runs do not establish a performance gain.
The interim runs above are retained rather than merged into the timed set.
Fresh auxiliary bundle builds and their reruns are tracked separately; the known
API fault proof and measurements are not contingent on their completion.
