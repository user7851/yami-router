# Linux shared StateWrite: matched state rate

Router peak-minus-idle moved in opposite directions at matched offered rate: **+44.71 MiB** for `cec128d` in the forward pair and **−171.05 MiB** in reverse. Completed state counts and wire volumes matched through drain in both pairs. The reverse baseline finished one read and one write after the timed deadline and had substantially more read/write overlap. The earlier unpaced RSS increase did not reproduce consistently; these windows cannot assign it to throughput alone or establish a fixed-work RSS effect.

## Method

The previous unpaced fast-path comparison saw router peak-minus-idle increase from 469.41 to 578.73 MiB while completed state work also increased. This diagnostic fixes the offered read and write schedules to see whether the large RSS increase persists at matched work.

The exact `cec128d5f2d49e5125dd887ba363b1bc510a69e7` installed client passed 20 Peer tests and 3 wire tests on Linux before the comparison. The baseline loads exact `e9851c3abdb909c37026de36a7ad253354edf368` client source into a separate driver process; all other modules, corpus and dependency versions (Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5) are shared. Both arms use a fresh router/UDS and the same release router ELF, verified on the live process (SHA-256 `27e0c5e6b9e9b6c08ad8f6be442d17267af8b545ffba4633b0f2cb71aa413be0`).

In shared RWP/L with 1 MiB parts, warmup is 10 s and measurement is 30 s. Publications use the stock 100/s slots and stock ACK/Delivery verification. Reads and writes each run at 0.8/s, with offsets of 150 ms and 650 ms, respectively, into each 1.25 s period, aligned to the publication window. Each role performs at most one outstanding operation, with the same alternating write revisions and stock state checks. This schedules 8 reads and 8 writes per warmup and 24 of each per measurement. The trace captures scheduled and actual start and finish times; the stock rows record serialized request and result bytes. Router and client excess are the stock sampled peak (including drain) minus seeded idle.

The first launcher attempt failed in warmup in both arms due to a diagnostic list/dictionary error; no timed window was produced. The failed artifacts were retained and the corrected scheduler ran the same forward order, baseline then integrated. No product code was edited.

## Forward pair

All planned state operations and publications completed in both arms. Timed reads and writes matched exactly in count, request/result frame counts and request/result protobuf byte totals; the warmup totals matched as well. There were no state completions after the timed deadline and no previous operation overran the next slot of the same role. Per arm, 24 reads sent 2,160 request bytes in 24 frames and received 805,317,480 result bytes in 792 frames; 24 writes sent 805,319,208 request bytes in 816 frames and received 912 result bytes in 24 frames.

| Metric | `e9851c3` baseline | `cec128d` integrated |
| --- | ---: | ---: |
| ACK / Delivery p99 (ms) | 360.85 / 360.74 | 349.74 / 349.76 |
| State read / write p99 (ms) | 374.43 / 499.33 | 352.31 / 460.01 |
| State read / write throughput (ops/s) | 0.80 / 0.80 | 0.80 / 0.80 |
| Router RSS idle / peak / excess (MiB) | 94.87 / 399.39 / 304.52 | 98.69 / 447.92 / 349.23 |
| Client RSS idle / peak / excess (MiB) | 250.26 / 447.13 / 196.86 | 249.61 / 496.52 / 246.90 |

Router excess was **44.71 MiB higher** at identical completed work. This was smaller than the earlier unpaced difference (**109.32 MiB**), yet nonzero; one peak per arm was insufficient to separate a client effect from run order and peak variability. One reverse-order pair was therefore run with the same schedule.

## Reverse pair

| Metric | `e9851c3` baseline (second) | `cec128d` integrated (first) |
| --- | ---: | ---: |
| ACK / Delivery p99 (ms) | 1,098.29 / 1,088.96 | 476.83 / 477.43 |
| State read / write p99 (ms) | 1,094.47 / 1,126.38 | 780.79 / 624.78 |
| State read / write throughput by the 30 s deadline (ops/s) | 0.77 / 0.77 | 0.80 / 0.80 |
| Router RSS idle / peak / excess (MiB) | 98.24 / 534.05 / 435.81 | 92.59 / 357.34 / 264.75 |
| Client RSS idle / peak / excess (MiB) | 249.66 / 523.80 / 274.14 | 249.32 / 504.70 / 255.38 |

The reverse pair matched the forward pair's scheduled slots, counts, frames and protobuf bytes through drain. The reverse baseline finished its 24th read and write 257 and 346 ms after the deadline, respectively. For operations completed by the deadline it received 771,762,585 read result bytes and sent 771,764,241 write request bytes, versus 805,317,480 and 805,319,208 for the integrated arm. Five reads and one write in that baseline started after the previous operation of the same role had crossed the next planned slot. Measured read/write overlap was 15.67 s for reverse baseline versus 2.85 s for reverse integrated (1.22 s versus 1.34 s forward). All four router peak samples occurred within their timed windows.

## Conclusion

No operation failed in the valid windows. Each completed 1,000 warmup and 3,000 timed ACKs and deliveries with no unmatched deliveries; driver and router exited cleanly. Integrated Delivery p99 was lower in both orders, with very different magnitudes. Equal offered state rate and equal final byte totals still allowed different timing and overlap; the sign reversal in RSS leaves the cause of the earlier unpaced increase unresolved. The bounded diagnostic is neither a scored profile nor evidence for selecting a default.

Raw rows, schedule traces, logs, stock and joined summaries, and the diagnostic tooling are in `E:/yami-side-work/next-bench-evidence/linux-rate-cec128d/`. Cleanup verified there were no processes or Unix sockets using `/tmp/yr.HpUFbrHj` and that the scratch directory was removed.
