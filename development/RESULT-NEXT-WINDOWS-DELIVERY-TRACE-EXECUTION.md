# Windows router delivery trace execution

## Result

**Unscored diagnostic falsification:** the router-owned `Publish handler -> recipient enqueue/send return` interval is not the source of the observed RWP/L delivery tail.

The final bounded-trace run measured 4,000 paired recipient intervals in P0/S and 2,723 in the failing RWP/L cell. The distributions were low and similar:

| Cell | Pairs | Median | P95 | P99 | Maximum |
|---|---:|---:|---:|---:|---:|
| 64 KiB P0/S | 4,000 | 16.5 µs | 26.0 µs | 29.8 µs | 92.7 µs |
| 8 MiB RWP/L | 2,723 | 11.1 µs | 24.4 µs | 41.4 µs | 655.0 µs |

The RWP/L cell still failed on the known client-side workload boundary, despite the small router interval: 475 measured ACK/delivery successes, 1,248 ACK/delivery timeouts, and 1,277 not-sent outcomes. P0 completed 3,000/3,000 measured ACKs and deliveries. This distinguishes router send return from client delivery and does not measure or claim native CQ behavior.

## Implementation

- Base: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Isolated tree: `E:\yami-side-work\windows-delivery-trace-exec-20261216\src`.
- Diagnostic feature: `yami-router --features delivery-trace`; stock builds remain feature-off.
- Trace records are correlation-keyed JSONL with monotonic nanoseconds and queue outcome. The writer runs asynchronously through a 65,536-entry bounded channel using non-blocking `try_send`; no synchronous file I/O is performed by the publish loop. Saturation can drop diagnostic records and is visible through coverage, but did not prevent the recorded pairs here.
- The marks are in the `next_connect` path actually used by this benchmark, with one handler-entry/send-return pair per eligible recipient.
- Isolated runner: `E:\yami-side-work\windows-delivery-trace-exec-20261216\runner\run_pinned_pair.py`. It replaces the historical revision whitelist with explicit commit, binary, wheel, corpus, runtime, seed, and cell provenance fields.

## Execution and provenance

- Official wheel: `yami-0.1.1-py3-none-any.whl`, SHA-256 `dbf2a50c3b16c70c989fd3d5b07a7e61dafba7ff6d1067852de27cc90b54fa9c`.
- Runtime: CPython 3.14.7, grpcio 1.81.1, protobuf 6.33.5; the wheel provenance is preserved from the pinned official artifact.
- Seed: 42. Explicit cells: 64 KiB P0/S separate and 8 MiB RWP/L separate. Official wheel, corpus, timeout/scoring behavior, warmup, and measured target were held constant between stock and diagnostic arms.
- Stock arm: P0 completed 3,000/3,000; RWP/L reproduced the failure with 53 measured successes, 705 ACK timeouts, 809 delivery timeouts, and 334 not-sent outcomes.
- Final bounded-trace arm: P0 completed 3,000/3,000; RWP/L produced the counts stated above and 2,723 paired trace intervals.
- Diagnostic binary hash: retained in `diagnostic-binary-next.sha256`; per-run manifests contain router, wheel, corpus, runtime, seed, and cell provenance.

## Raw evidence and failed attempts

All artifacts are retained under `E:\yami-side-work\windows-delivery-trace-exec-20261216`:

- `stock-run/`: stock/control raw logs, status, router journal, metrics, and manifest.
- `trace-run-bounded/`: final bounded trace-enabled raw logs, `router.delivery-trace.jsonl`, status, metrics, manifest, and SHA-256 inventory.
- `trace-run-next/`: prior unbounded-channel trace run, retained as superseded diagnostic evidence.
- `trace-run/`: earlier non-result attempt. Its trace files are empty because the first marks were placed in the legacy router path rather than `next_connect`; it is retained and not used for attribution.
- `diagnostic-build-next.txt`, `diagnostic-binary-next.sha256`, `trace-run-next-sha256.txt`, and `final-cleanup.txt`.

The first build wrapper failure was PowerShell native-stderr handling; the subsequent build succeeded. The first diagnostic binary built and ran but generated no usable trace, so it was superseded by the corrected `next_connect` build and final pair.

## Scope and cleanup

This is diagnostic evidence only: no release score, gate, product threshold, native CQ readiness, or pre-GIL claim follows from it. The candidate worktree and stock artifacts were preserved. Task-owned Rust targets and Python/task temporary scratch were removed after the final execution, and no push was made.
