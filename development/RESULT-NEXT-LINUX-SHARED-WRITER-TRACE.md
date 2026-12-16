# Linux shared-writer attribution diagnostic

Status: fresh isolated diagnostic completed; client-side attribution supports upload-in-flight as a contributor, but router-owned attribution remains unmeasured. No candidate source, system default, release artifact, or push was changed.

## Run and provenance

The diagnostic used the exclusive Linux `vmssh` slot and a clean-baseline archive at `15a84c4575d875689d16c29ed36b3d418559350b`. Inputs were staged under `E:/yami-side-work/next-bench-evidence/linux-shared-writer-scored-15a84c4/`, outside the candidate tree. The retained corpus manifest hash and Windows plan manifest were reused unchanged. The run used Unix-domain transport, 1 MiB parts, seed 42, unchanged S/M/L corpus and state-validation rules, and 400 warmup plus 1,600 timed operations for each cell.

The paired cells were:

| Cell | Size | Load/profile | Shared | Result |
| --- | ---: | --- | --- | --- |
| P0 control | 1 MiB | P0/S | no | 1,600 ACKs and 1,600 deliveries; zero errors |
| Target | 1 MiB | RWP/L | yes | 1,600 ACKs and 1,600 deliveries; zero errors |

Both router processes exited 0 and recorded a clean router stop. The trace header reports zero omitted events and 26,103 client trace events in the target cell. The trace is diagnostic/scored-shape evidence, not release-gate evidence (`scored=false` is retained in the header); historical and diagnostic outcomes remain separate.

The build completed successfully on Linux. The release router was copied outside the Rust target, and task-owned `target` and temporary Rust build directories were removed immediately after the build. The final VM check confirmed they were absent. The only execution environment adjustment was the diagnostic process's `LD_LIBRARY_PATH` pointing to the compiler's `libstdc++.so.6`; no host default was changed.

## Instrumentation and observed boundaries

The isolated client diagnostic records publication sequence/request ID, state-write submit, command selection, upload preparation and part number, gRPC write entry, future completion, write resume, frame observation, and low-rate event-loop ticks. It joins timestamps only within the client process using its monotonic clock. The fresh copy did not add router receive/enqueue/handoff marks, so no cross-process timestamp subtraction or router-owned interval is claimed.

The target trace recorded 627 upload write turns in the publication window. Of these, 626 upload turns had waiting commands at preparation, while zero were consecutive upload turns with waiting commands. This shows the writer was interleaving publication commands between upload parts rather than allowing an upload-only streak.

Upload write timing across the target trace had a median entry-to-future-completion interval of 2.573 ms and a maximum of 262.034 ms. The median future-completion-to-write-resume interval was 0.095 ms, with a 23.908 ms maximum. These are client-local intervals; the long pending maximum is consistent with transport/backpressure or server-side progress delay, but does not identify which process owns it.

## Tail attribution

The slowest 1% contained 16 rows per endpoint. Mean values from the target trace were:

| Tail endpoint | Mean total | Mean publish queued | Upload pending | Upload resume | Publish pending | Publish resume | No write interval |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| ACK | 760.687 ms | 593.990 ms | 174.825 ms | 6.530 ms | 292.755 ms | 63.763 ms | 56.116 ms |
| Delivery | 754.982 ms | 634.184 ms | 147.945 ms | 6.307 ms | 348.060 ms | 54.253 ms | 77.619 ms |

Every displayed phase is an overlap with the client interval from publication submit to client write entry. The upload-pending component therefore directly demonstrates that state upload parts were in flight during a substantial part of the publication queue delay: approximately 29% of ACK queued time and 23% of Delivery queued time in these slowest-1% cohorts. Upload resume time was small by comparison. The remaining delay was predominantly the publication write's own pending/resume interval plus time when no traced write occupied the interval.

The paired P0 control completed cleanly, but it is not used as a cross-process subtraction or as a claim that all target excess is caused by uploads. The target trace also includes the expected overlap between state preparation, publication scheduling, Python event-loop turns, transport completion, and router processing.

## Hypothesis result and decision

Hypothesis: the large pre-write publication tail is substantially caused by a shared writer waiting while state-upload work is in flight, with a secondary contribution from writer scheduling/transport progress.

Result: supported as a client-side contributing mechanism, not proven as the sole cause. Upload parts overlapped each slow tail row, and their pending intervals were materially larger than their post-completion resume intervals. However, publish-pending and no-write intervals were larger in the tail means, and the trace cannot distinguish a blocked client transport from delayed router receive/enqueue/handoff.

No candidate change is justified by this diagnostic. The smallest next diagnostic, if router ownership is still required, is to add bounded router monotonic marks for receive, enqueue, and recipient handoff, keyed by the existing request/sequence IDs, and run one matched diagnostic with explicit clock alignment or local interval joins. The current evidence supports investigating upload/transport interaction first; it does not authorize changing upload scheduling or router behavior.

## Retained evidence

- `E:/yami-side-work/next-bench-evidence/linux-shared-writer-scored-15a84c4/diagnostic-artifacts.tar` — raw P0 and shared traces, metrics, setup/status files, command manifests, logs, hashes, and cleanup/build records.
- `E:/yami-side-work/next-bench-evidence/linux-shared-writer-scored-15a84c4/summary.json` — offline target-cell attribution summary.
- `E:/yami-side-work/next-bench-evidence/linux-shared-writer-scored-15a84c4/source.tar`, `corpus.tar`, `tooling.tar`, and `windows-static-manifest.json` — pinned diagnostic inputs and hashes.
- `development/IMPLEMENTATION-NEXT-BENCH-LINUX-SHARED-WRITER.md` — prior instrumentation design and boundary rationale.
