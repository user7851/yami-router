# Linux upload-quantum control

Status: live comparison blocked on exact retained router provenance; no workload was started.

## Intended one-variable control

The historical index contains no upload-only part-size A/B. The existing FIFO report compares command scheduling quota (1:1 versus 4:1), not upload chunk size, so it is not a substitute. The selected diagnostic intervention is client-only upload quantum: 1 MiB versus 256 KiB. The server bootstrap remains `result_part_bytes=1048576`; publish schedule, timeouts, payloads, UDS/shared RWP/L topology, corpus, seed 42, and completed state-work rules remain unchanged. The expected outcome is fewer bytes and shorter individual client upload writes at 256 KiB, but more upload turns; if publication queue time does not improve or state progress regresses, the upload quantum is not the release mechanism and publication-pending/event-loop or process-crossing delay remains implicated.

Source inspection of the retained clean-base archive verified the client seam: `Peer` stores the upload quantum in `self._part_bytes`, while `result_part_bytes` is supplied independently in the router bootstrap. An isolated diagnostic driver was prepared conceptually to override only that client field and to retain upload preparation, frame length, write entry/completion/resume, publication queue, state completion, and error measurements. No candidate source or installed package was edited.

## Provenance blocker

The required matched live pair must use clean base `15a84c4575d875689d16c29ed36b3d418559350b` and the retained router hash recorded by the prior shared-writer run:

`4bb56e64186d7a414d8fff4b2a687be21381d93272151e21545f96c426f10567`

The retained bundle at `E:/yami-side-work/next-bench-evidence/linux-shared-writer-scored-15a84c4/` contains the exact source, wheel, corpus, traces, and hash metadata, but not the ELF itself. An evidence-wide search found no file or archive containing that hash. The available Linux packaging ELF is `0ea73e2639c131824ac795c24fb92e41aee9542d7521d3baeab4be2a9135f92c` from revision `54d761c`, and the allocator rebuild ELF is `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad`; substituting either would invalidate the requested same-router comparison. No rebuild was authorized by this task, so no live A/B, state-work result, p99, frame-envelope claim, or release conclusion is reported.

## Linux slot and cleanup

`vmssh status` passed before inspection: Linux `6.18.66`, `/dev/sda1`, 7.4 GiB free. The source archive was staged temporarily for read-only inspection of the client upload seam, then removed. Final cleanup removed the temporary source archive, extraction directory, `.cargo`, and prior task scratch; no Cargo/rustc/router/upload-quantum process remained and free disk was 7.4 GiB. No Rust build occurred, so there was no build cache to clean. No candidate edits, host changes, commits, or pushes were made.

## Next authorized step

Provide or explicitly authorize a reproducible rebuild of the exact clean base, preserving the resulting ELF outside `target` and deleting task-owned Rust caches immediately after the build. Then run the counterbalanced 1 MiB-client versus 256 KiB-client pair with server `result_part_bytes` fixed at 1 MiB and retain raw traces/metrics before cleanup.
