# Live F stock reproduction — fresh Windows M/8 and control

Status: complete. A fresh unmodified stock live run at the exact SHA reproduces
the M/8 failure while the matched small-part control passes. No gate or stock
source was changed.

## Provenance and evidence

- Exact source SHA: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Clean checkout: `E:/yami-side-work/next-live-f-stock-cause-clean`.
- Fresh stock release binary: `E:/yami-side-work/next-live-f-stock-reproduction-20261216/evidence/yami-router-stock-15a84c4.exe`.
- Binary SHA-256: `D0A17748DB75463508F3EEB7E548B99D382735282A84CFF1975FA132C6174BFC`.
- Pinned corpus: `E:/yami-side-work/next-live-f-causal-control-evidence/corpus`.
- Corpus manifest SHA-256: `DF73674C4EB1D020C666D8D16D2DC4CAA1857B4B3FF02D30A3C1166437204615`.
- M/A and M/B corpus hashes matched the pinned manifest (`1522ECB3...4EBF6CF4` and `27133C5F...8D5467D`).
- Raw harness output and exit codes: `E:/yami-side-work/next-live-f-stock-reproduction-20261216/evidence/run-M8/` and `run-M64K/`.
- Windows only; no Linux slot, push, commit, or remote write.

The existing stock harness was run unmodified from the clean pinned checkout,
with fresh router and Connect processes per case:

```powershell
py -3.14 -B development/tooling/check_next_transfer_gate.py `
  E:\yami-side-work\next-live-f-stock-reproduction-20261216\evidence\yami-router-stock-15a84c4.exe `
  f --scratch-parent <case-scratch> `
  --corpus E:\yami-side-work\next-live-f-causal-control-evidence\corpus `
  --profile M --part-bytes <case-size> --timeout 120
```

## Fresh outcomes

### M/8 MiB target — FAIL, exit code 1

The run printed the normal abort/commit setup observations: upload paused
after part 0, publication was delivered, EOF preserved hash A, then upload
resumed and commit installed hash B. It then failed at the unchanged stock
assertion:

`AssertionError: final ResultPart arrived before same-Connect Delivery`

The fresh process therefore reproduces the target gate failure. The failure is
not a setup timeout, missing corpus, stale binary, or unit-test result.

### M/64 KiB control — PASS, exit code 0

The same fresh-process command and corpus, with only `--part-bytes 65536`,
completed the same abort/commit setup and printed:

`same-Connect Delivery before last ResultPart; held read returned B, new read returned A`

This is a valid passing control: delivery preceded the final result part and
the held/new snapshot hashes behaved as expected.

## Diagnosis and boundary

The fresh pair establishes a size-sensitive live behavior under the stock
contract: M/8 fails at the observed application frame-order assertion, while
M/64 KiB passes. It does not by itself prove that a ready Delivery was bypassed
by the server scheduler. The stock harness pauses application consumption, and
the transport may buffer frames; the prior diagnostic trace remains the only
server-timestamp evidence and showed final selection/handoff before Publish
receipt. The fresh run is intentionally recorded as stock reproduction, not as
a timing-independent causal trace.

No source or harness fix is justified, and no gate relaxation is proposed. A
timing-independent product guarantee would require an explicit decision between:

1. Preserve current streaming semantics: a result already selected/handed off
   may complete before a publication sent after that selection. This keeps
   latency and existing scheduler behavior, but the M/8 observed-order gate
   remains a real failure.
2. Add a live-read ordering barrier that delays final-result selection until the
   same-Connect publication is accepted (or a bounded deadline expires). This
   could satisfy the desired order, but adds latency/backpressure and requires a
   new wire/runtime semantic plus timeout behavior; it cannot be inferred as a
   safe stock scheduler tweak.

The unchanged stock gate therefore remains FAIL for M/8 and PASS for this
M/64 KiB control.

## Build cleanup

The release build used task-owned E: `CARGO_TARGET_DIR`, `TEMP`, and `TMP` under
`E:/yami-side-work/next-live-f-stock-reproduction-20261216/build-scratch`.
The hashed executable was copied to the evidence directory before cleanup.
The task-owned Rust target was removed immediately after the build; only empty
scratch parent/temp directories remain. The live-case scratch directories were
also removed after each fresh process.
