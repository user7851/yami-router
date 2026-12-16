# Linux delivery critical-path attribution

Status: measured from retained diagnostic evidence; router-owned attribution is blocked. No candidate source, release artifact, host default, or push was changed.

## Scope and provenance

This module used the exclusive Linux `vmssh` slot only for a read-only preflight (`pc`, Linux 6.18.66, x86_64, 4 logical CPUs, 7.6 GiB free). The allocator replication was not repeated. The clean baseline remains `15a84c4575d875689d16c29ed36b3d418559350b`, and the retained candidate worktree edits were preserved.

The primary evidence is the prior isolated, diagnostic-only 1 MiB shared RWP/L run at `E:/yami-side-work/next-bench-evidence/linux-timing-54a092f/`. Its raw trace, command, status, hashes, cleanup log, and `SHA256SUMS` are retained. The diagnostic used 400 warmup and 1,200 timed slots, unchanged 100/s publication scheduling, UDS, fresh router, S/M/L seed/readback, and unchanged workload semantics. It was not scored as release evidence. No build was performed in this module, so no task-owned Rust cache was created or needed cleanup.

## Timeline and directly observed intervals

The retained timing trace has local monotonic marks for these client-side boundaries, joined by publication sequence:

`scheduled slot → local publish call → synchronous submit return → client gRPC write entry/return → decoded ACK/Delivery frame observation → application observation`.

It also records client state-write submit and read decode/verification phases. It does **not** record router receipt, router enqueue, per-recipient handoff, or a cross-process clock alignment.

The timed diagnostic completed 1,200/1,200 ACKs and deliveries, 17 reads and 19 writes, with zero errors, omitted trace points, or unmatched deliveries. For the slowest 12 timed rows:

| Endpoint | Slot→call | Submit | Submit return→write entry | Write entry→frame | Frame→application | Mean total / p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| ACK | 21.50 ms | 0.028 ms | **447.20 ms** | 85.82 ms | 26.47 ms | 581.01 / 561.88 ms |
| Delivery | 22.33 ms | 0.033 ms | **464.41 ms** | 89.09 ms | 1.13 ms | 576.99 / 556.44 ms |

The same cohorts share 11/12 sequence IDs. No frame was observed before the client's write returned. Thus the largest directly measured unresolved interval is the client-side `submit return → write entry`: it accounts for 77% of ACK-tail and 80% of Delivery-tail time in these cohorts. The observed client-side downstream intervals are materially smaller, though individual ACK frame-to-application delay reached 300.61 ms.

The same run's timed state medians were: write submit 266.193 ms; read executor wait 1.236 ms; read decode 129.864 ms; read resume 0.448 ms; read verification 171.714 ms. The delayed publication interval overlapped state-write submit on 55.81% of ACK-tail time and 60.18% of Delivery-tail time, read decode on 57.55%/59.13%, and read verification on 41.24%/39.78%. These are overlaps, not causal proof.

## Hypothesis and falsification boundary

Falsifiable hypothesis: on the shared client Connect, the large pre-write interval is predominantly an already queued/awaited state-upload or writer-turn delay, rather than router receive/enqueue or subscriber application handling. A valid test must key preceding state requests and publication sequence IDs, mark writer wake/next-turn and every state-upload gRPC write entry/return, and retain a low-rate event-loop wake marker. If the interval is covered by an awaited upload, router receive/enqueue marks are then needed to distinguish transport backpressure from delayed client resumption; if the writer is ready with no write in flight, the hypothesis shifts toward client scheduling/state processing.

The retained trace falsifies neither branch. Its `submit return → write entry` mark is entirely on the client process and cannot be subtracted from router timestamps. Existing router journals contain lifecycle/outcome records but no monotonic marks around publish dispatch, receive, enqueue, or handoff. Therefore no router-owned delivery latency, cross-process interval, or router-vs-client attribution is claimed.

## Decision / exact blocker

No production change is justified. The smallest next diagnostic is an exact-SHA, isolated client trace of the preceding shared-Connect writer turns and state-upload write boundaries, paired with router receive/enqueue/handoff marks and explicit clock alignment. It must keep the 1 MiB P0/shared RWP/L workload, completed-state validation, and scoring rules unchanged, and report diagnostic outcomes separately from historical gate results.

The exact blocker for this module is the absence of those router boundary marks in the retained artifacts. Adding them would require a new pinned diagnostic router build and a new paired run; it was not performed here because the retained evidence already resolves the largest client-local interval and the remaining question is specifically cross-process.

## Retained raw data

- `E:/yami-side-work/next-bench-evidence/linux-timing-54a092f/` — `probe-summary.json`, `shared-probe/trace.jsonl`, `shared-probe/metrics.jsonl`, commands, hashes, logs, cleanup record, and manifest.
- `development/IMPLEMENTATION-NEXT-BENCH-LINUX-PUBLICATION-TIMING.md` — historical stock mapping and diagnostic interpretation.
- `development/RESULT-NEXT-LINUX-ALLOCATOR-REPLICATION.md` — allocator replication reused for separation; it is not repeated or relabeled as delivery evidence.
