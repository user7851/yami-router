# Live F causal and timeout execution

Status: complete as a diagnostic execution; all three controls ran and failed
their acceptance criteria. Stock source, stock gate criteria, and historical
results were not changed.

## Pinned environment and artifacts

- Isolated checkout: `E:/yami-side-work/next-live-f-causal-control`
- Commit: `e3b8fb88bd1c7cc9234a848ac3d15aa67b7c05be`
- Python: `3.14.7`; Cargo: `1.100.1`; rustc: `1.100.1`
- E: free before build: approximately `6.98 GB`; after execution: approximately `6.85 GB`
- Task scratch: `E:/yami-side-work/next-live-f-causal-control-scratch`
- Evidence: `E:/yami-side-work/next-live-f-causal-control-evidence`
- Fixture binary: `binaries/yami-router-live-f-fixture.exe`, 6,364,672 bytes
- Binary SHA-256: `E0A199AD32B69B4DFC4642DB0D751661BD7CF65DEF19FDC044B70BDC2FCDC958`
- Corpus manifest SHA-256: `DF73674C4EB1D020C666D8D16D2DC4CAA1857B4B3FF02D30A3C1166437204615`
- `history-M-A.json` SHA-256: `1522ECB3F2E96DA72841343CFC2D984B3B5AD61582E07B07B8B6B8164EBF6CF4`
- `history-M-B.json` SHA-256: `27133C5F797BE04E73A52EF68EF2D2B3BDB807C9650ACD2CC77354F498D5467D`
- Fixture request ID: `3`; causal state-read request observed by the client: `2`; publication request observed by the client: `3`.

## Build and cleanup

The pinned command was run from the isolated checkout with task-owned
`CARGO_TARGET_DIR`, `TEMP`, and `TMP` on E:

```powershell
$env:CARGO_TARGET_DIR = 'E:\yami-side-work\next-live-f-causal-control-scratch\target'
$env:TEMP = 'E:\yami-side-work\next-live-f-causal-control-scratch\temp'
$env:TMP = 'E:\yami-side-work\next-live-f-causal-control-scratch\tmp'
cargo build --locked -p yami-router --features live-f-fixture
```

Build passed in 49.96 seconds. The executable was copied to the evidence
directory and hashed before the task-owned target was removed. The build log
ends with `CACHE_CLEANUP_TARGET=removed`; only the scratch `temp` and `tmp`
directories remain.

## Exact controls and outcomes

Each control used:

```powershell
py -3.14 -B development/tooling/check_next_transfer_gate.py `
  E:\yami-side-work\next-live-f-causal-control-evidence\binaries\yami-router-live-f-fixture.exe `
  f --scratch-parent E:\yami-side-work\next-live-f-causal-control-scratch `
  --corpus E:\yami-side-work\next-live-f-causal-control-evidence\corpus `
  --profile M --part-bytes 8388608 --timeout 120
```

Positive M/8 (`positive.server.jsonl`, `positive.client.jsonl`): **FAIL**.
The harness logged upload paused after part 0, publication delivered, EOF kept
hash A, then upload resumed and commit installed hash B. The client trace has
`part-0-observed` for request 2 and `publish-write-return` for request 3, but
the assertion failed: `final ResultPart arrived before same-Connect Delivery`.
No server trace marks were emitted. This does not satisfy the required causal
order.

No-publication (`YAMI_LIVE_F_NEGATIVE=1`, `negative.server.jsonl`,
`negative.client.jsonl`): **FAIL / invalid bounded-behavior observation**.
It produced the same causal assertion before the intended no-publication hold
could be observed. The server trace is empty; the client only records
`part-0-observed` and `publish-write-return`. Therefore this run does not prove
bounded server behavior and is not a no-publication pass. The harness also
printed the upload pause/publication/resume/hash-B messages, so the intended
negative interleaving was not established.

Independent server idle-timeout (`YAMI_LIVE_F_TIMEOUT=1`,
`YAMI_LIVE_F_IDLE_MS=300`, `timeout.server.jsonl`, `timeout.client.jsonl`):
**FAIL**. The run rejected the initial seed read with
`ERROR_CODE_TRANSFER_TIMEOUT` at `readback(..., seed=True)` before any trace
event was emitted. There is no evidence of the required no-Cancel sequence,
`TransferTimeout` causal mark, unchanged hash A, or absence of commit/read
effect. This is a harness/control failure, not evidence of a passing server
idle-timeout control.

## Interpretation and preserved failures

The positive result reproduces the stock causal failure: final ResultPart can
arrive before same-Connect Delivery. The negative control cannot be classified
as a bounded server observation because it fails at the same assertion and has
no server JSONL. The timeout control fails during setup under the 300 ms
diagnostic override. No diagnostic source correction was warranted from these
runs, and no new commit was made. The isolated checkout remains clean at the
pinned commit. No Linux slot or remote access was used, and no push occurred.

All logs, failed client traces, corpus, binary, and hash records are retained
under `E:/yami-side-work/next-live-f-causal-control-evidence`.
