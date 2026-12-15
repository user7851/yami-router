# Linux №131: first publication failure and router RSS

Base: `1714d67464348c14f3beb8de4ef7d1da6ec44914`. This is a bounded Linux diagnostic. The original RSS gate remains highest non-idle sampled router `VmRSS` minus seeded idle ≤256 MiB.

## Historical evidence

Verified all 87 files in `E:/yami-side-work/next-bench-evidence/linux-staging-5e2b6a1/` against manifest `d88c1e7ba733ead9816940678828fd3953f7e653790c64e08f785bec8adb5f45`. Sort failed operation rows by `at_ns + elapsed_ns` (observed outcome, not slot order). The first failed slot in each failed plain-ELF window is the same slot as the first observed failure.

| Run | Phase | First observed failure | Time from first publication slot | First disconnect |
| --- | --- | --- | ---: | ---: |
| Exact `5e2b6a1`, baseline | Timed | seq 1558, PublishAck `lost` | 12.200750 s | 12.201322 s |
| Exact `5e2b6a1`, recheck | Warmup | seq 797, PublishAck `lost` | 8.921920 s | 8.923108 s |
| Exact `5e2b6a1`, recovery with original library path | Timed | seq 1108, PublishAck `lost` | 2.967172 s | 2.969553 s |
| Staging fix, candidate | Timed | None (3,000 ACKs and deliveries) | — | — |
| Staging fix, recheck | Timed | seq 2041, PublishAck `lost` | 15.885098 s | 15.886518 s |

No `not_sent` or `rejected` operation preceded those failures. `lost` conflates a nonconforming ACK (`queued != 1` or a nonempty `skipped`) with `OutcomeUnknown` on a started request. These rows do not capture admission decisions, transport closure cause, `Full`, or ACK fields. The first recovery attempt never loaded gRPC (`libstdc++.so.6` missing from the library search path). The old allocator-profiled base first observed a delivery disconnect at seq 1514, followed by `lost`; it also lacks the causal events.

## Diagnostic method

Same Linux host, UDS, rebuilt wheel across cells, same corpus, 1 MiB parts, seed/readback and order seed 42. All modes use 1,000 warmup and 3,000 timed publication slots at 100/s. P0 has no timed state traffic; both RWP/L controls schedule one read and one write per second, with one outstanding per role and the same fixture/revision sequence. Combined uses one Python event loop for all roles; split keeps publisher and subscriber on the parent loop and moves reader and writer together to a child process. All roles keep separate Connects; the split does not change server request limits. This fixed-rate control is diagnostic and differs from the original unpaced state loops. Warmup outcomes are saved separately, including failures if they occur.

The diagnostic router records admission rejection and separately logs outbound Tokio `Full` and `Closed` with monotonic time and role. Client events distinguish scheduled-slot lag, never-submitted slots, returned ACK fields, unavailable ACK, delivery and closure. Router `VmRSS` is sampled independently at ~20 ms and `/proc/<pid>/status` component counters at ~50 ms. The allocation replay uses the same monotonic clock, counting live requested Rust allocations ≥64 KiB by allocation origin. RSS and capacity can peak at different times. Anonymous RSS includes allocator retention, mappings and allocations beyond the trace; subtracting tracked bytes from RSS cannot isolate allocator retention. No trim was applied.

## Publication and pacing observations

| Mode | Timed ACK / delivery | Timed state read / write | Publication slot lag, median / p99 / max (ms, warmup + timed) |
| --- | ---: | ---: | ---: |
| P0 | 3,000 / 3,000 | — | 1.27 / 11.96 / 33.76 |
| Combined RWP/L | 3,000 / 3,000 | 28 / 30 | 32.27 / 427.71 / 549.81 |
| Split RWP/L | 3,000 / 3,000 | 30 / 30 | 1.18 / 2.69 / 4.77 |

Every mode also completed all 1,000 warmup ACKs and deliveries. Zero publication slots went unsent; no admission, outbound `Full`/`Closed`, bad ACK, or client disconnect was observed during the diagnostic. Combined missed one warmup and two timed read slots; split missed none. Timed read/write throughput was 0.93/1.00 ops/s combined and 1.00/1.00 ops/s split. The scheduled load was identical in the two RWP controls; completed state counts and operation timing differed. The process split reduced measured slot lag in this run. There was no first failure to compare across modes and no proof of which event initiated the old failures. The fixed-rate controls do not reproduce the original unpaced driver, which recorded up to 33 reads and 37 writes in the valid timed window. This slice does not establish a production defect.

## Live requested bytes versus resident memory

All values in MiB. The RSS peak is the highest sampled `VmRSS` in the timed interval. `RssAnon` peak is a separate sample: approximately 1.1 ms before the combined RSS peak and 14.4 ms before the split RSS peak. Sampler cadence is nominal; combined recorded 378 status samples and split 791. File RSS stayed flat at approximately 5.15/5.11 MiB in combined/split; shared RSS was zero. The observed rise was anonymous at the resolution of the samples.

| Mode | Seeded RSS | Timed RSS peak | Peak−idle | Anonymous idle / max | Tracked live at idle / at RSS peak / timed max |
| --- | ---: | ---: | ---: | ---: | ---: |
| P0 | 100.79 | 100.95 | 0.16 | 95.67 / 95.83 | 48.00 / 48.00 / 48.00 |
| Combined RWP/L | 98.96 | 529.33 | 430.38 | 93.80 / 524.18 | 48.00 / 120.00 / 163.99 |
| Split RWP/L | 96.47 | 350.02 | 253.55 | 91.36 / 341.91 | 48.00 / 120.00 / 124.99 |

At each RWP RSS peak, the traced **120.00 MiB** consists of **32.00 MiB staging, 31.99 MiB decode-origin tree, 36.00 MiB result encoding, 1.00 MiB result part and 19.01 MiB other**. At the combined cell's own live peak, two generations of decode-origin bytes (63.99 MiB) overlap the encoded result (36.00 MiB). At split's own live peak, two generations are live without traced result encoding. The end-of-load sample still reads 476.84/289.02 MiB RSS in combined/split, while tracked live is back to 49.00/48.00 MiB. This immediate sample demonstrates residual residency beyond the traced large live allocations; it does not isolate glibc arena retention or measure a long-idle plateau. Untraced allocations, sampling, and allocation lifetime matter. Neither RSS observation is a production gate result or evidence for a memory optimization: the cells ran with instrumentation, fixed state pacing and different completed read counts.

## Provenance and cleanup

Raw logs, trace, launch failures and replay scripts: `E:/yami-side-work/next-bench-evidence/linux-publication-1714d67/`. The first launcher attempt failed before client start (`file_digest` object used as a string); the corrected launcher ran the three cells above. The exact archive SHA-256 is `77109b4c015ebe2f73ef530acae9c2d47eb5fc2f1182d7253aa0060edef7f967`. Plain ELF: `e35ebb13beec8c8d823241a89faa75ae3982dd287ca10cf3b26d4c59ede1566c`; live diagnostic ELF in all three cells: `647df9380d1cc1664427be840464c64029d3e0d4a225204f4f7b303cdfaf86e1`. Wheel: `f0bdb583e2ed9337164ed56eba71a15492e25d1ee12b5a27a741400e8e2b7873`; corpus manifest: `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`. The summary verifies ELF, wheel, corpus, window parameters, clean shutdown and complete trace markers. `/tmp/yr.1pMwXIQm` was removed at 19:15:50 UTC after checking process paths and sockets; unrelated scratch remained. No production changes, Windows benchmark or push.

All 84 files were verified against `SHA256SUMS` (manifest SHA-256 `2c063fb97c6d730c8a2ebb177276445ad3a1e552cf378f459c9970f00e85a8c1`).
