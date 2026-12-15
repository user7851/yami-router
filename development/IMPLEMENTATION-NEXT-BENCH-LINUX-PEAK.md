# Linux peak−idle: paired RP/L and RWP/L experiment

The exact test base was `e41c9d69d5fe1f696ffa004bb6fe82217c17f673`. Its router, Python runtime sources, lockfile and benchmark driver match `25bd61a` (the commits differ only in the RSS phase report and its opt-in wrapper). The router and wheel were rebuilt; this is not a binary replay of the historical `f00e4d0` matrix. The release sampler and its threshold are unchanged.

## Setup

- Source archive SHA-256 `7d5aaacb5df363a5050b14aa591461fcc63c7fa31de7223033ca1ac1469c31a9`. Plain router ELF `dde87a2216b5ae47ef265f6dbe47239447414742454d9d0fbb7213310ff4c397`; wheel `f6efa23fd299ede6760ab38147650f30e843d96de56c80dfaf70719ebb5e547c`. Imported `yami.client_next` matched the wheel entry. The runner checked `/proc/PID/exe` against each binary and saved its digest and mappings.
- Isolated Linux VM `pc`, 6.18.66 x86_64, glibc 2.44, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5. Preflight checked for existing benchmark/build processes and sockets before load. A separate router PID and UDS pair per cell. Corpus manifest SHA-256 `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`; all payloads checked against manifest lengths and hashes.
- №102 RP/L and №131 RWP/L: separate Connects, UDS, upload and result target 1 MiB, repeat 1, order seed 42, seed/readback S/M/L, 1,000 warmup and 3,000 timed publication slots. The release figure is `max(router sampled RSS excluding idle) − router seeded idle RSS`; the usual sampler starts ahead of warmup. Timed operations are counted separately over the 30-s scheduled window.

## Diagnostic method

The opt-in ELF is a separate build of the same sources. A scratch-only Rust allocator observer delegates to `System` and traces requested allocation sizes of at least 64 KiB: allocation, realloc, free, and monotonic phase boundaries for upload staging growth, write decode, working-root COW, result serialization, wildcard projection, and result chunks. The trace keeps the tag from allocation until free; e.g. a string decoded and later moved into the committed tree is still tagged `decode`. An untagged allocation is reported as `other`. The replay keys live allocations by address: sharing a root or a result through an `Arc` does not charge a second allocation. Clone allocations are charged only when actually made.

This measures live large allocation capacity, not pages touched or resident. It excludes small allocations and direct allocations outside Rust’s global allocator. The realloc trace removes the old extent before the realloc call and adds the new extent after it, so it can miss temporary overlap inside allocator realloc. A monotonic timestamp join gives live capacities at each external RSS sample; the allocation high-water mark is also reported at its own timestamp. Independent per-category maxima are not added, and allocator retention is not inferred by subtracting these counters from RSS. No allocator trim is used.

## Uninstrumented release builds

| Cell | Seeded idle, MiB | Sampled peak, MiB | Peak−idle, MiB | Timed reads / writes | Timed ACKs / deliveries |
| --- | ---: | ---: | ---: | ---: | ---: |
| №102 RP/L | 104.62 | 188.57 | **83.95** | 68 / 0 | 3,000 / 3,000 |
| №131 RWP/L | 104.15 | 783.80 | **679.64** | 40 / 42 | 3,000 / 3,000 |

Both cells were `ok` with clean router shutdown. Both maxima were in the timed window (approximately 29.61 s and 21.67 s after the first timed operation, respectively). №131 reproduces the release memory exceedance of 256 MiB. The two cells are a workload comparison, not a product before/after.

## What overlapped in the allocation trace

Diagnostic ELF SHA-256 `904aad61ab41c6be3d863e10a8eb0f1f7f330998f049bbfc1717bc0b7ccc13ad`. Both rows finished `ok`, with 3,000 ACKs and 3,000 deliveries each. The diagnostic runs had 23 timed reads on №102 and 39 reads / 41 writes on №131. Diagnostic peak−idle was 78.60 and 829.26 MiB, respectively. Instrumentation and independent process runs perturb throughput and memory; these figures do not serve as the release before/after.

| Same-instant observation | RSS, MiB | Live large capacity, MiB | Staging | Decode-origin | COW-origin | Serialized results | Result chunks | Other |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| №102 seeded idle | 106.68 | 48.00 | 0 | 31.99 | 11.99 | 0 | 0 | 4.02 |
| №102 at sampled RSS peak | 185.28 | 88.00 | 0 | 31.99 | 11.99 | 36.00 | 1.00 | 7.02 |
| №131 seeded idle | 97.08 | 48.00 | 0 | 31.99 | 11.99 | 0 | 0 | 4.02 |
| №131 at sampled RSS peak | 926.34 | 156.20 | 64.00 | 31.99 | 16.19 | 36.00 | 1.00 | 7.02 |
| №131 at live allocation peak (during COW) | — | **227.98** | 64.00 | 63.99 | 55.98 | 36.00 | 1.00 | 7.02 |

The last row was 4.42 s after seeded idle (warmup); the nearest RSS sample was 438.21 MiB, 6.83 ms later. The diagnostic RSS maximum was 32.39 s after idle, with **108.20 MiB** of additional tracked capacity over its own idle; it was not the instant of maximum working-tree overlap. The RP/L trace records no timed write staging or decode. Neither trace recorded wildcard projection for this exact-address workload. Logs retain the time series and both peak observations.

`SharedState::apply_batch` deep-copies the old root before `write_at` replaces the target array with the already decoded value. The specific unnecessary copy is the old array in the new working root: the committed root and any retained reader snapshot still need their original array. In 54 COW phases with the full S/M/L tree, each allocated 43.986 MiB of tracked capacity and freed 31.993 MiB **from that same copy** within 5 ms of the phase ending. The workload uses single non-object replacements; the old L array accounts for that immediate release. This explains a concrete transient allocation but does not assign the RSS peak or the untracked remainder to this path.

## Narrow product candidate

`c898fba1e480c46711ef02192169fabd5ff43a9d` changes only `shared_state.rs`. For a single non-object replacement at an existing, unprotected path, the new root copies ancestor maps and sibling subtrees while moving the incoming value into the target. The previous root is immutable and still available to readers. Missing and type-conflicting paths, object merges, protected paths, multiple edits, and deletes retain the existing code path. The candidate does not alter upload/result framing, transfer limits, retry-on-revision-change, cancellation checks, or the owner’s commit point. The regression exercises the replacement while retaining an earlier snapshot and verifies sibling state and the reserved branch.

The candidate file tested on Linux matches the committed file, with SHA-256 `44ac1f08d8375a1ed8622167e8a899eadfcf4ede8ad265906c20e946471d2530`. `cargo test --offline --locked --release -p yami-router` passed all 52 tests, including the new regression and the existing multipart commit/abort/read-consistency and upload cancellation tests. The candidate ELF was built from a separate extraction of the exact base archive with that one source file replaced; it contains no tracing allocator or diagnostic code.

### Controlled release before/after

The same wheel, corpus, sampler, VM, slots and independent process layout were used. The candidate ELF SHA-256 is `ea7a9b255f08fa30edf151c540548d379ff70c860ec21a52e1e622f964e71b01`.

| ELF / cell | Seeded idle, MiB | Sampled peak, MiB | Peak−idle, MiB | Timed read/s | Timed write/s | ACK/s, delivery/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline №102 RP/L | 104.62 | 188.57 | 83.95 | 2.27 | — | 100, 100 |
| Candidate №102 RP/L | 110.11 | 193.80 | 83.69 | 2.13 | — | 100, 100 |
| Baseline №131 RWP/L | 104.15 | 783.80 | 679.64 | 1.33 | 1.40 | 100, 100 |
| Candidate №131 RWP/L | 115.88 | 585.46 | **469.59** | 1.33 | 1.40 | 100, 100 |
| Baseline recheck №131 RWP/L | 110.92 | 724.91 | 613.99 | 1.30 | 1.37 | 100, 100 |

Rates are completed operation counts divided by the scheduled 30-second window. The first paired №131 comparison lowered peak−idle by 210.06 MiB (30.9%) while completing the same number of reads, writes, acknowledgments and deliveries. The candidate was also 144.41 MiB (23.5%) below the baseline recheck, which used the identical original ELF after the candidate pair. Both baseline values show run-to-run variation; there is one candidate window per workload. These runs identify a concrete redundant copy and show a lower sampled peak in the bounded comparison. The RSS difference is not the copy's byte size or a distribution-wide estimate. The candidate still exceeds the 256 MiB release gate, and this experiment does not identify the source of the remaining exceedance.

## Evidence and cleanup

Evidence root: `E:/yami-side-work/next-bench-evidence/linux-peak-e41c9d6/`. `baseline/`, `profile/`, `candidate/` and `recheck/` contain raw metrics, setup rows, actual argv, running ELF digests, runtime mappings and shutdown evidence. The profile directories also contain binary allocation traces; `summary.json` joins timestamps and records peak observations. `tooling/` contains the scripts used to build, instrument and summarize. All 88 files passed `SHA256SUMS` validation; manifest SHA-256 is `6c3a67ad7c9ca7888b7553466a4b2f31b7c3ed7395cbba9d64fe3cacd00c7bd4`.

`vm-cleanup.log` confirms `RSS_SCRATCH_ABSENT /tmp/yr.oV4NygMk` at 18:56:50 UTC. The removal was scoped to the experiment's scratch after checking for live processes and sockets; the unrelated scratch was still present. No Windows workload, VM restart, new matrix or gate change.
