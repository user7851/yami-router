# Linux shared Connect: capped 4:1 FIFO diagnostic

## Scope and method

On `17b62e4c6d4e537010812a4cb5d8dce0151d15d5`, compare the unchanged shared writer's one FIFO command per upload turn with up to four FIFO commands per upload turn. When both queues are nonempty, the fourth command makes the next upload turn mandatory; when there are no commands, uploads proceed without waiting for more. Commands and upload parts retain their existing FIFO and round-robin ordering respectively. Only the benchmark process substitutes the scheduling condition in memory. The installed wheel, release router and repository Python sources are identical for both arms. Pending limits, the reserved cancel slot, `started`, drop handling and transport error handling are untouched; the workload does not exercise cancellation or induce transport failures.

One 10 s warmup and 30 s timed window per cell at 100 publication slots/s, with the stock corpus preparation, readback, unpaced RWP/L state work, UDS and fresh router. Run order: 64 KiB P0, 1:1, 4:1; then 1 MiB P0, 4:1, 1:1. P0 is the stock paired P0 topology without concurrent state load. All six cells use the same small in-memory trace of submit return and write entry; it does not instrument the gRPC completion path. These windows are diagnostics and do not count toward the release gate.

Publication p99 uses the stock nearest rank across successful observations. To explain the tails, match each ACK or Delivery `seq` to its publish request ID, then calculate submit-return→write-entry for that very row. The saved summary also takes the elapsed-tail slot IDs from each arm and looks them up in all three windows. Cross-window slot IDs align the publication schedule, not the timing of unpaced state operations.

To check state progress, count completed reads and writes, match each successful multipart write back to its header and contiguous part indices, and measure the longest header→first part or part→next part interval on the timed slots. Separately check the command streak when an upload was already queued, command request ID order, and sampled pending-plus-decoding depth. This distinguishes an enforced turn quota from observed wall-clock service, which still depends on the loop and transport.

The earlier shared trace on `442745d` found a separate delay at `seq 1270`: after the multipart ended, the previous publish's gRPC Future completed in 0.19 ms, then its writer took 338.26 ms to resume. A synchronous state-write submit occupied 337.89 ms of that interval. Raising the command quota cannot remove that loop delay. The Windows loop investigation is separate; this comparison does not alter that path.

## Result

**Keep 1:1.** In this diagnostic, 4:1 reduced 1 MiB Delivery p99 by 43%, with a shorter submit→write tail and slightly more completed state writes. It increased 64 KiB Delivery p99 by 33% and reduced both state completion rates. Both 4:1 windows still had Delivery p99 more than 45× the reference computed from their paired P0 (`max(2 × P0, P0 + 5 ms)`: 9.405 ms at 64 KiB and 9.410 ms at 1 MiB). This is one window per arm in a variable, unpaced workload; there is no basis here for a production change or a larger burst.

| Size | Arm | ACK / Delivery p99 (ms) | Submit→write p99 (ms) | Mean submit→write on same slowest 30 ACK / Delivery seq (ms) | Read / write completions (ops/s) |
| --- | --- | ---: | ---: | ---: | ---: |
| 64 KiB | P0 | 4.44 / 4.41 | 0.14 | 0.09 / 0.08 | — |
| 64 KiB | 1:1 | 361.82 / 321.81 | 193.06 | 3.85 / 15.52 | 31 / 31 (1.03 / 1.03) |
| 64 KiB | 4:1 | 454.82 / 426.58 | 282.75 | 20.26 / 94.90 | 25 / 24 (0.83 / 0.80) |
| 1 MiB | P0 | 4.44 / 4.41 | 0.09 | 0.06 / 0.06 | — |
| 1 MiB | 1:1 | 783.76 / 781.93 | 714.15 | 599.86 / 618.13 | 27 / 37 (0.90 / 1.23) |
| 1 MiB | 4:1 | 445.52 / 442.44 | 368.97 | 241.16 / 244.44 | 38 / 39 (1.27 / 1.30) |

The submit→write p99 uses all publications; the adjacent means use the exact top-30 end-to-end rows per endpoint and arm. No p99 values are subtracted. Looking up the **same scheduled slots** across arms also shows why fixed slot IDs alone do not establish the effect:

- **1 MiB:** On the 30 stock Delivery-tail slots, submit→write averaged 618.13 ms in stock versus 54.67 ms in 4:1 (0.035 ms in P0). On the 30 **4:1** Delivery-tail slots, the same comparison is 265.34 versus 244.44 ms (0.035 ms in P0); mean slot→call on those slots rose from 72.31 to 178.23 ms. For example, stock's slowest Delivery, `seq 3720`, waited 494.22 ms for write entry versus 47.70 ms in 4:1 and 0.030 ms in P0.
- **64 KiB:** On the stock Delivery-tail slots, submit→write averaged 15.52 ms in stock versus 16.89 ms in 4:1 (0.046 ms in P0); stock's mean slot→call was already 304.87 ms on those rows. On the 4:1 Delivery-tail slots, submit→write increased from 15.46 to 94.90 ms (0.049 ms in P0), with 266.81 ms before the call in 4:1.

## Failures and state progress

First failure: **none** in any preparation, warmup or timed window. Each cell completed 1,000 warmup and 3,000 timed ACKs and deliveries, with zero unmatched deliveries and zero trace omissions. The live ELF, wheel and unmodified source hashes were consistent across arms.

No state starvation was observed in these windows. The longest run of commands while an upload was already pending was exactly one in stock and four in 4:1 at both sizes. Every timed state write completed and matched a multipart trace with contiguous part indices; shared command IDs remained in order. The maximum pending-plus-decoding count sampled at write entry was 91 (configured ordinary cap: 1,028). The worst timed header→first part or inter-part gap at 64 KiB increased from 221.13 to 311.99 ms and the longest gap between completed writes increased from 1,349.72 to 1,682.11 ms. At 1 MiB those pairs were 259.06→224.71 ms and 1,050.60→1,098.53 ms. The mandatory turn bounds command count, not wall-clock delay. In particular, the 64 KiB throughput regression matters even though the writer kept granting upload turns.

## Evidence and replay

Raw rows, hashes and replay scripts are under `E:/yami-side-work/next-bench-evidence/linux-fifo-17b62e4/`. `tooling/yami_fifo_summary.py` takes the evidence directory and writes the grouped and per-sequence results as JSON; `tooling/yami_peak_manifest.py <evidence-directory> --verify` checks the bundle. Bulk state contents are not copied into the trace. `vm-cleanup.log` records removal of `/tmp/yr.P9OhCWaz` after checking for live processes and UDS.
