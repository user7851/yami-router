# Live F control repair and rerun

Status: complete. The isolated Python harness repair is pinned at
`a5bcaa14fabc662bd6bbb33efd522060d1d3a9d5`; all three fresh Windows controls
passed their repaired diagnostic assertions. The prior execution outputs under
`E:\yami-side-work\next-live-f-causal-control-evidence` were not modified.

## Scope and repair

The prior run was treated as setup failure, as required. The isolated repair
started from `e3b8fb88bd1c7cc9234a848ac3d15aa67b7c05be` and changed only
`development/tooling/check_next_transfer_gate.py`:

- The snapshot Connect now performs an idempotent second subscription before
  the read, so request 3 is actually the fixture-targeted read. The valid
  `CHANGE_STATUS_NO_CHANGE` response is accepted for that idempotent request.
- Negative mode branches before publication and waits for the server
  `barrier-entered` mark, then verifies a bounded no-response hold. Connect
  cancellation is cleanup only after the evidence is recorded.
- Timeout mode starts the upload timeout before any seed/readback operation,
  then seeds and verifies hash A only after `TransferTimeout`. This avoids
  applying the short deadline during setup.
- A trace wait fails fast when the required server barrier mark is absent.

The prior hashed binary was reused; no Rust build was necessary. Therefore no
new Rust target/cache was created. The prior build cache was already removed,
and the new task scratch contains only Python temp directories.

## Pinned artifacts

- Reused binary: `E:\yami-side-work\next-live-f-causal-control-evidence\binaries\yami-router-live-f-fixture.exe`
- Binary SHA-256: `E0A199AD32B69B4DFC4642DB0D751661BD7CF65DEF19FDC044B70BDC2FCDC958`
- Corpus manifest SHA-256: `DF73674C4EB1D020C666D8D16D2DC4CAA1857B4B3FF02D30A3C1166437204615`
- Repair scratch: `E:\yami-side-work\next-live-f-causal-control-repair-scratch`
- Repair evidence: `E:\yami-side-work\next-live-f-causal-control-repair-evidence`
- Python: `3.14.7`; isolated checkout was clean after commit.

All reruns used the existing command shape with fresh processes:

```powershell
py -3.14 -B development/tooling/check_next_transfer_gate.py `
  E:\yami-side-work\next-live-f-causal-control-evidence\binaries\yami-router-live-f-fixture.exe `
  f --scratch-parent E:\yami-side-work\next-live-f-causal-control-repair-scratch `
  --corpus E:\yami-side-work\next-live-f-causal-control-evidence\corpus `
  --profile M --part-bytes 8388608 --timeout 120
```

## Results

### Positive M/8 — PASS

Evidence: `positive-2.server.jsonl`, `positive-2.client.jsonl`,
`logs/positive-2.log`.

The server trace has the required order, with the read request consistently
correlated to request 3:

```text
final-ready -> barrier-entered -> publish-received -> delivery-enqueued
-> final-selected -> final-handoff
```

The client trace records request 3 `part-0-observed`, publication request 4
`publish-write-return`, then request 3 `delivery-observed` before
`final-result-observed` for part 1. The harness also reports the expected
upload pause/publication/hash-A and resumed commit/hash-B observations.

### No-publication — PASS

Evidence: `negative-2.server.jsonl`, `negative-2.client.jsonl`,
`logs/negative-2.log`.

The server trace contains only `final-ready` and `barrier-entered`, both for
read request 3. It contains no `publish-received`, `delivery-enqueued`,
`final-selected`, or `final-handoff`. The client records request 3
`part-0-observed` and `negative-hold-observed`; the bounded wait saw no response
before cleanup. The process exited 0 with:
`F negative control: barrier held without publication; no final handoff`.

This is now an actual bounded server-hold observation, not merely a harness
observation. Cleanup cancellation happened only after the hold evidence.

### Independent server idle timeout — PASS at 5,000 ms

Evidence: `timeout-5s.client.jsonl`, `logs/timeout-5s.log`.

The client trace records `timeout-control-start` followed by
`server-transfer-timeout`, both for upload request 1. The process exited 0
with `F timeout control: server idle TransferTimeout without Cancel; hash A
unchanged`. The post-timeout seed/readback verified that the timed-out upload
did not commit.

The original requested 300 ms value was also tried and is preserved in
`logs/timeout.log`; it failed because the M fixture's seed write/read setup
itself exceeded the 300 ms router idle and returned `ERROR_CODE_TRANSFER_TIMEOUT`
on request 2. The defensible repaired control therefore uses 5,000 ms: setup
completes, while the intended upload remains server-idle and receives
`TransferTimeout` without client Cancel. No server JSONL is expected for this
control because it does not enter the held-final causal path.

## Final boundaries

Stock source, stock gate criteria, first-run evidence, and historical results
remain unchanged. No Linux access or push occurred. The isolated repair
worktree is clean at `a5bcaa14fabc662bd6bbb33efd522060d1d3a9`.
