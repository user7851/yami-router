# Linux №131: multipart staging, decode and queued edit ownership

This is a bounded follow-up to [the Linux peak allocation comparison](IMPLEMENTATION-NEXT-BENCH-LINUX-PEAK.md). Base: `5e2b6a1d58fef5577a0fcdcbf208d4cb6634cd49`, exact source archive SHA-256 `51373c23036e9ad26e6700129f36329156b6d96a372d58e5a4e6132a79fde9d1`. One Linux VM, a private scratch, and a fresh router process and UDS pair for every cell. №131 RWP/L uses separate Connects, 1 MiB upload/result targets, the original S/M/L corpus, seed/readback, order seed 42, and unchanged 1,000 warmup / 3,000 timed publication slots (10/30 s). All cells use the same rebuilt wheel (`2177c44fbf869c66f469c2b2c966f7dd44bc7b469419b02dbd84e607a5159000`) and corpus manifest (`df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`).

## Ownership and scope

An opt-in build on the exact base adds pointer/length markers to the preceding large-allocation trace: completed upload moved out of staging, entry to and exit from write preparation, successful decode, revision retry, and successful commit. Address replay follows the same allocation through owner changes. `UploadStaging::take_document` moves the `Vec`; `Arc::new` adds a small reference-counted header around the `Vec` descriptor. The worker and its `Work::Edit` result move the same `Edit`. No stage copies the assembled JSON on this handoff. Fragment reassembly appends the incoming part once; any realloc movement is a separate allocator operation and the trace does not count pages copied or short-lived overlap inside `System.realloc`.

The wire buffer must survive write preparation: the state owner checks both revisions and can resubmit the same `Edit` against a fresh version. The decoder reads the wire bytes and owns the new `Value`; write preparation moves the value out of the decoded command into the working root. The previous committed version can still be held by readers or by the owner until commit. `StrictJson` also uses per-scalar serde scratch for escaped strings; this parser scratch is distinct from either persistent tree. The trace counts requested sizes ≥64 KiB; it cannot equate allocator capacity to resident pages or account for direct C allocations or smaller allocations.

### Exact-base trace

The diagnostic ELF (`d13d46f3beb5f268a7fe4d84847cca4596b878ad1c9a7107d57cc814bb3cfb57`) wrote 43,453 records, with balanced traced events and a clean shutdown. Publication failures make its timed window unsuitable for release comparison. The address and phase observations still follow the edits that ran. There were 45 completed L reassemblies, all with **33,554,532 bytes of JSON** (32 MiB corpus + 100 bytes of command envelope) in a **67,108,864-byte `Vec`**. The last growth was 32 → 64 MiB and changed address 43 times (stayed at the same address twice). The other completed staged write was the 12,583,012-byte M seed in a 16 MiB allocation. The avoidable L request is **33,554,332 bytes** of capacity; the trace does not show how much of the slack was ever resident.

| Observation | Staging | Decode-origin bytes, grouped by ownership |
| --- | --- | --- |
| Seeded idle | None | 33,547,235 in the committed L tree |
| Decode-category high-water (64.216 MiB) | One 64 MiB `Edit` wire buffer, decoding | 33,547,235 in the previous committed version or snapshots; 33,547,235 in the incoming decoded value; 241,151 of transient scalar scratch |
| Total tracked allocation high-water | Same size/owner | 33,547,235 previous-version; 9,437,184 incoming string; 9,437,184 parser scratch for the large escaped string |
| Sampled RSS high-water | Same size/owner | 33,547,235 previous-version; 13,294,784 retained by the current decode; no traced scratch live at that sample |

The large scratch extent is freed within its decode phase. Decode-category high-water was during warmup, 0.427 s after seeded idle. The two live trees at that point are different versions; the previous one cannot be discarded during speculative preparation and snapshots share it by reference. No full decoded payload was copied into the queued edit. All 46 staged writes committed; no revision retries occurred in this run. Median (max) wire lifetimes by segment were 0.146 (11.319) ms queued before the worker, 4.418 (27.959) ms from decode end to worker completion, 1.074 (12.796) ms from worker completion to successful revision check/commit, and 0.015 (0.037) ms from commit to wire free. The wire document remains retry input until that check. The short post-commit tail and per-scalar scratch do not establish another release-peak fix.

## Narrow capacity change

`UploadStaging::push` still grows incrementally after part index/length validation. It requests geometric growth capped at the declared length, instead of accepting `Vec::try_reserve`'s geometric round-up after the last boundary. There is no eager allocation from the declaration and resource errors still discard staging. The size cap concerns requested `Vec` capacity, not allocator-internal rounding, and does not change transfer limits, deadline or cancellation, revision retry, snapshots, or the atomic commit point. A unit regression crosses a real doubling boundary, checks exact capacity and bytes after the move, and checks that staging is consumed. Existing Linux router tests cover invalid and oversize parts, disconnect/cancel, frame limits, and multipart abort/read consistency.

The one-file product commit is `d759dc5a69e45ab2eee786b84cafcd88b27ea7c4`; tested file SHA-256 `7b8a3a015fea67255ffaa606a10ad79cab2114b89fa3d7a12894ded144498e81`. The Linux release test suite passed all 53 tests (`cargo test --offline --locked --release -p yami-router`), including the new capacity regression, u64 boundary / no preallocation, invalid multipart and timeout, frame limits, cancel, and multipart abort/read consistency. Candidate ELF SHA-256 `1c11d702ead41109b1d28b4e47553b68fbe2129aff8107e42286fd8998d4b770`; exact base ELF SHA-256 `c3bd4855977f340bce50e3ccabf3f86b26514dbac6929ca386fe4f7710d4ba36`.

## Controlled release comparison

The counterbalanced order was base → fix → fix → base. The release metric is highest non-idle sampled `VmRSS` minus seeded idle; counts are successful timed operations over a scheduled 30 s. Values for failed windows are retained for diagnosis and excluded from comparison. In particular, fewer delivered publications can make a failed window look better on RSS.

| Run | Result | Idle / peak / peak−idle, MiB | Reads / writes | Publish ACKs / deliveries |
| --- | --- | ---: | ---: | ---: |
| Base | Timed publication failures | 105.80 / 532.61 / 426.81 | 29 / 31 | 559 / 626 |
| Fix | Valid | 94.86 / 649.10 / 554.24 | 33 / 37 | 3,000 / 3,000 |
| Fix repeat | Timed publication failures | 91.89 / 521.71 / 429.82 | 16 / 22 | 1,041 / 1,108 |
| Base repeat | Warmup publication failures | — | — | — |
| Base recovery | Driver import failed before load (`libstdc++.so.6` search path missing) | — | — | — |
| Base recovery with the original library path | Timed publication failures | 104.74 / 460.95 / 356.21 | 16 / 18 | 119 / 186 |

The valid fix window completed 1.10 reads/s, 1.23 writes/s, 100 ACKs/s and 100 deliveries/s. Its sampled peak−idle is above the unchanged 256 MiB gate. There was no valid exact-base window, so this experiment establishes the requested-capacity reduction and does not establish an RSS or throughput improvement. The earlier 469.59 MiB is a historical measurement and was not used as the baseline. Publication failures occurred with both plain ELFs and in the diagnostic run; their cause was not established in this slice.

## Evidence and cleanup

Evidence: `E:/yami-side-work/next-bench-evidence/linux-staging-5e2b6a1/`. Raw rows, executable digests, startup mappings, build/test logs, allocator trace, `summary.json`, and `ownership.json` are included. All 87 evidence files were checked against `SHA256SUMS`; the manifest SHA-256 is `d88c1e7ba733ead9816940678828fd3953f7e653790c64e08f785bec8adb5f45`. Every started router shut down cleanly. `vm-cleanup.log` confirms `/tmp/yr.PTI2k4Sb` absent at 19:07:33 UTC after process/socket checks, with the unrelated scratch left present. The workload, gate and limits were unchanged; no `malloc_trim`, Windows load, or push.
