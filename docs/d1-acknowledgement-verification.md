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
