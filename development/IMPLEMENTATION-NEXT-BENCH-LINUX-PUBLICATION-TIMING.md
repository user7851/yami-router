# Linux RWP/L: publication timing by sequence

This report reuses the six stock Linux release cells from `2580697e3adcea400df44aec336e1c1e5bbbe212`. The candidate at `54a092f989d6cda71d6a373941aba40cfe4ce4c9` differs only by the integrated release report. The opt-in control below is on `54a092f` and is separate from the stock release assessment.

## Stock windows: before and after the publish call

All 3,000 timed ACK and Delivery rows per cell joined one-to-one by `seq` (1000–3999). All statuses were `ok`; each endpoint sustained 100/s. The paired rows have exactly the same scheduled `at_ns` and `send_ns`. The driver samples the latter just before calling `Peer.publish` (after constructing the benchmark payload and immediately before local admission, `Slot` creation and API call). It **does not** mark gRPC submission or network transmission. For each matching row, call→observation is `elapsed_ns − send_ns`. ACK observation is after awaiting `ticket.result()`; Delivery observation is in the subscriber coroutine after parsing the envelope's small JSON payload. Both include application scheduling; neither is a wire timestamp.

**Marginal nearest-rank p99, ms.** The last two columns are percentiles of per-row differences; the columns need not add up.

| Size / cell | Slot→call | Slot→ACK | Slot→Delivery | Call→ACK | Call→Delivery |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64 KiB P0 | 2.20 | 5.36 | 5.30 | 3.93 | 3.81 |
| 64 KiB separate | 439.80 | 527.83 | 525.79 | 289.90 | 289.99 |
| 64 KiB shared | 443.44 | 585.75 | 569.49 | 494.82 | 410.07 |
| 1 MiB P0 | 12.22 | 30.99 | 30.10 | 25.35 | 24.63 |
| 1 MiB separate | 315.57 | 441.09 | 441.05 | 351.90 | 340.99 |
| 1 MiB shared | 496.64 | 1,172.41 | 1,172.28 | 1,096.98 | 1,096.29 |

**Same-event breakdown of each tail, ms.** Independently select the 30 slowest slot→ACK and 30 slowest slot→Delivery rows, then average the two intervals on those same rows. Percentage is the before-call share of summed elapsed time. The intersection counts shared sequences (of 30); neither cohort is selected by a component percentile.

| Size / cell | ACK tail: slot→call + call→ACK | Before call | Delivery tail: slot→call + call→Delivery | Before call | Intersection |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64 KiB P0 | 1.85 + 4.18 | 31% | 1.85 + 4.08 | 31% | 30 |
| 64 KiB separate | 401.28 + 198.75 | 67% | 393.30 + 199.31 | 66% | 29 |
| 64 KiB shared | 282.91 + 381.24 | 43% | 321.05 + 329.97 | 49% | 25 |
| 1 MiB P0 | 7.23 + 30.68 | 19% | 8.17 + 29.44 | 22% | 27 |
| 1 MiB separate | 222.48 + 256.08 | 46% | 222.48 + 255.86 | 46% | 30 |
| 1 MiB shared | 61.70 + 1,177.28 | 5% | 61.70 + 1,177.12 | 5% | 30 |

64 KiB separate is dominated by wait before the call on its slowest events. 64 KiB shared and 1 MiB separate have substantial delay on both sides. The worst stock tail, 1 MiB shared, is overwhelmingly after the call despite its large marginal slot→call p99; its actual delivery p99 row (seq 1654) is 1.51 + 1,170.78 ms. Conversely, the 64 KiB separate delivery p99 row (seq 1220) is 504.14 + 21.66 ms. A single mechanism inferred from marginal p99s would miss this distinction.

## Where state operations coincide

The phase boundaries are client observations. Read `pre-first` is state call start→first observed result part; `parts` is first→last part; `last→parsed` includes terminal handling, executor/decode and return to the loop. Read verification runs after the recorded parsed timestamp, so `gap` can include verification or client scheduling. The stock write row gives only call start→parsed and no timestamp for individual uploads or the write result phases. Read medians below are per-interval and need not sum to the median total.

| Size / topology | Read / write successes (ops/s) | Read median phase ms: pre-first / parts / last→parsed | Write median ms |
| --- | ---: | ---: | ---: |
| 64 KiB separate | 23 / 24 (0.77 / 0.80) | 87 / 629 / 219 | 1,281 |
| 64 KiB shared | 23 / 23 (0.77 / 0.77) | 76 / 671 / 213 | 1,270 |
| 1 MiB separate | 36 / 45 (1.20 / 1.50) | 168 / 63 / 205 | 681 |
| 1 MiB shared | 20 / 31 (0.67 / 1.03) | 577 / 127 / 244 | 999 |

| Size / topology | Read phase at the 30 slowest Delivery slots | Read phase at all 3,000 slots: pre-first / parts / last→parsed / gap |
| --- | --- | ---: |
| 64 KiB separate | 24 last→parsed, 6 parts | 522 / 1,269 / 555 / 654 |
| 64 KiB shared | 30 last→parsed | 290 / 1,464 / 545 / 701 |
| 1 MiB separate | 29 last→parsed, 1 gap | 617 / 426 / 1,011 / 946 |
| 1 MiB shared | 21 pre-first, 9 parts | 1,183 / 235 / 704 / 878 |

Read phase tallies at the corresponding actual publish calls are the same for these Delivery cohorts. Every Delivery tail slot overlaps a write, but so do 2,994–2,999 of all 3,000 RWP slots per cell; write overlap alone is uninformative. Tails cluster (all 30 at 64 KiB shared are within seq 3964–3997), so their phase counts are neither independent observations nor evidence that parsing caused the delays. In particular, the 1 MiB shared tail accompanies reads waiting for parts, whereas the other stock tails mostly coincide with the interval after the last part. There is no stock timestamp that identifies how much call→observation is local writer-queue wait versus downstream of the client's gRPC write boundary.

## One opt-in Linux control

Selected 1 MiB shared because it had the longest elapsed tail and a 95% after-call share. The 4 s warmup and 12 s timed workload keep the stock 100/s publication slots, unpaced state, one driver process, fresh router, UDS, wheel and S/M/L seed/readback. The release ELF and installed wheel are unmodified on disk; only this driver process executes an in-memory tracing copy. Bounded points are collected in memory and flushed after the workload. They record local submit return, entry/return of the client's gRPC `write`, decoded incoming ACK/Delivery frames before application dispatch, and application observation. State decode enqueue/worker begin/end/resume and read verification are marked separately. The frame timestamp is still in the Python process, so an event-loop stall can affect both write return and incoming frame observation. The first launcher attempt stopped before seeding or load because the installed client's CRLF source did not match the instrumentation anchor; normalized text matching fixed the launcher. No allocator tuning was applied.

The window completed 400/400 warmup and 1,200/1,200 timed ACKs/deliveries, with no errors or unmatched deliveries and 11,522 trace points (zero omitted). Timed read/write throughput was **1.42/1.58 ops/s** (17/19), compared with 0.67/1.03 in the stock 30 s cell; delivery p99 was 556.44 ms versus 1,172.28 ms. This is localization within the probe, not reproduction of the exact stock tail and not a measured improvement.

| Slowest 12 by elapsed time | Slot→call | Synchronous publish submit | Submit return→write entry | Write entry→observed frame | Frame→application observation | Total mean / window p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| ACK (ms) | 21.50 | 0.028 | **447.20** | 85.82 | 26.47 | 581.01 / 561.88 |
| Delivery (ms) | 22.33 | 0.033 | **464.41** | 89.09 | 1.13 | 576.99 / 556.44 |

The two cohorts share 11/12 sequences. **77% of total ACK and 80% of total Delivery tail time was after local submission but before the publication entered the client's gRPC write.** The publication's own awaited write averaged 34.75/37.81 ms on those cohorts and is already included in the write-entry→frame span. On one slow ACK the frame→observation span reached 300.61 ms, so ACK task scheduling also matters in individual events. The dominant measured wait in this probe precedes the publication's write; the probe cannot separate a shared writer blocked on a previous state upload from a runnable writer that is delayed on the Python loop.

Timed medians: synchronous state write submission **263.71 ms**, read decode on the worker **129.86 ms**, read verification **171.71 ms**; read decode executor wait and resume were **1.24/0.45 ms**. Within submit-return→write-entry time of the slowest Delivery events, 60% overlapped a state write submit, 59% a read worker decode and 40% a read verification. These overlaps can occur together and do not identify which activity held the writer or the interpreter.

## Decision scope

The original RSS and delivery gates are unchanged. A source patch would require identifying the boundary that consumes the time on the same seq cohort and showing that the proposed intervention removes that delay under equivalent state work and publication throughput. Neither the timing correlation with read phases nor a difference between the two stock part sizes supplies that causal control.

**No production patch.** The most useful next measurement is a bounded trace of the *preceding writes on the shared Connect*, keyed by request ID and joined to each delayed publication's queue interval. Capture writer wake/next turn, every state request/upload gRPC write entry/return, frame kind and queue depth, plus a low-rate loop wake timestamp. On the same slow sequences, account for time covered by an already awaited state upload write versus time with the writer ready and no write in flight. If upload awaits dominate, add matching router receive points to distinguish backpressure from delayed client resumption; if writer-ready delay dominates, align it with synchronous state submission and the worker phases. That distinction would tell us whether to investigate shared-stream scheduling or client state processing before proposing a change.

## Evidence

`E:/yami-side-work/next-bench-evidence/linux-timing-54a092f/` contains `stock-by-seq.json`, `probe-summary.json`, raw probe rows, replay tooling, artifact hashes and cleanup log. The stock input manifest (101 files) was reverified at `E:/yami-side-work/next-bench-evidence/linux-release-2580697/`; no inputs were changed. The probe's source archive SHA-256 is `615185977c8b9a043295eded5cebc959ebc4a6949dbcaef7578a4f8b898191d1`; the live ELF and wheel hashes are in `probe.log` and match the timed rows. Both VM scratch directories were checked for processes and UDS, then removed. The setup-only attempt is preserved separately as `E:/yami-side-work/next-bench-evidence/linux-timing-54a092f-preload-attempt/`.
