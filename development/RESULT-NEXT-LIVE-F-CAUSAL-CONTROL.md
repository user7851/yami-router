# Live F causal and timeout controls

Status: source-only implementation prepared; live validation remains pending
while Windows/Linux build slots are occupied. The stock candidate, verified
fixture worktree, historical reports, and existing dirty work were preserved.

## Pinned implementation

- Verified fixture base: `a41aad991edb246abe8cfa37635ae07e6d8c654c`
- Isolated worktree: `E:/yami-side-work/next-live-f-causal-control`
- Isolated commit: `e3b8fb8` (`Add isolated live F causal and timeout controls`)
- Changed files: `crates/yami-router/src/next_connect.rs`,
  `crates/yami-router/src/next_connect/connection.rs`,
  `development/tooling/check_next_transfer_gate.py`
- No commit, merge, push, or source edit was made in the candidate worktree.

The Rust changes are compiled only with `live-f-fixture`. Stock builds have no
trace file I/O, no diagnostic idle override, and retain the 30-second transfer
idle. The fixture trace is JSONL with one monotonic server clock and events
`final-ready`, `barrier-entered`, `publish-received`, `delivery-enqueued`,
`final-selected`, `final-handoff`, and `transfer-timeout`. The client trace is
JSONL keyed by request ID and part index with `part-0-observed`,
`publish-write-return`, `delivery-observed`, `final-result-observed`,
`timeout-control-start`, and `server-transfer-timeout`.

## Exact pending validation

Run from `E:/yami-side-work/next-live-f-causal-control` on Windows only after
the assigned build slot is released. Keep all build/temp state task-owned and
remove the Rust target/cache after the run:

```powershell
$scratch = 'E:\yami-side-work\next-live-f-causal-control-scratch'
$evidence = 'E:\yami-side-work\next-live-f-causal-control-evidence'
$env:CARGO_TARGET_DIR = "$scratch\target"
$env:TEMP = "$scratch\temp"
$env:TMP = "$scratch\tmp"
cargo build --locked -p yami-router --features live-f-fixture
py -3.14 -B development/tooling/generate_next_bench_corpus.py --output-dir "$evidence\corpus"
$env:PYTHONPATH = 'E:\yami-side-work\next-live-f-causal-control\python'
$env:YAMI_LIVE_F_FIXTURE_REQUEST_ID = '3'
$env:YAMI_LIVE_F_TRACE = "$evidence\positive.server.jsonl"
$env:YAMI_LIVE_F_CLIENT_TRACE = "$evidence\positive.client.jsonl"
py -3.14 -B development/tooling/check_next_transfer_gate.py "$scratch\target\debug\yami-router.exe" f --scratch-parent $scratch --corpus "$evidence\corpus" --profile M --part-bytes 8388608 --timeout 120
$env:YAMI_LIVE_F_NEGATIVE = '1'
$env:YAMI_LIVE_F_TRACE = "$evidence\negative.server.jsonl"
$env:YAMI_LIVE_F_CLIENT_TRACE = "$evidence\negative.client.jsonl"
py -3.14 -B development/tooling/check_next_transfer_gate.py "$scratch\target\debug\yami-router.exe" f --scratch-parent $scratch --corpus "$evidence\corpus" --profile M --part-bytes 8388608 --timeout 120
$env:YAMI_LIVE_F_NEGATIVE = $null
$env:YAMI_LIVE_F_TIMEOUT = '1'
$env:YAMI_LIVE_F_IDLE_MS = '300'
$env:YAMI_LIVE_F_TRACE = "$evidence\timeout.server.jsonl"
$env:YAMI_LIVE_F_CLIENT_TRACE = "$evidence\timeout.client.jsonl"
py -3.14 -B development/tooling/check_next_transfer_gate.py "$scratch\target\debug\yami-router.exe" f --scratch-parent $scratch --corpus "$evidence\corpus" --profile M --part-bytes 8388608 --timeout 120
```

The three runs are diagnostic, not stock gate results. Positive acceptance
requires the causal marks to show `final-ready`, `barrier-entered`,
`publish-received`, `delivery-enqueued`, `final-selected`, `final-handoff`,
with client Delivery before final result on the same generation/request. The
negative run must show the hold through the bounded harness observation and no
final handoff; cancellation is only cleanup. The timeout run must show
`TransferTimeout` after approximately the diagnostic 300 ms router idle, with
no Cancel frame, no commit, and hash A unchanged. The fixture hold deadline
(five seconds in the existing harness) and overall harness timeout (120 s) are
separate from the router idle override.

Failure conditions: missing or misordered server marks, mismatched request or
generation, premature final handoff, timeout without `TransferTimeout`, any
state change after timeout, or a timeout caused by client cancellation. These
invalidate the diagnostic run and do not alter the stock gate or historical
results.

## Lightweight verification completed

- `cargo fmt --all -- --check` passed.
- `py -3.14 -m py_compile development/tooling/check_next_transfer_gate.py` passed.
- `git diff --check` passed before the isolated commit.
- No Rust build, router launch, stock workload, Linux access, or remote write
  was performed. Any future Linux execution must use `vmssh` exclusively.
