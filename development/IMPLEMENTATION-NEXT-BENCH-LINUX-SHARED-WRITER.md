# Linux shared Connect: where multipart can block publication

This is a single opt-in Linux diagnostic window on `442745dfbc515ddd8434a8eb14c29aa92018445d`, for shared RWP/L with 1 MiB parts. The router/client/driver sources match `54a092f`. The scope is the shared client's writer and multipart uploads; separate completion→resume is outside this check.

## Existing ordering and constraints

`Peer._submit` inserts the request in `_pending`, appends its serialized command to the FIFO `_commands`, and wakes the one writer. A `StateWrite` that exceeds the frame limit first sends a header carrying `upload_bytes`. After that header is selected, its request ID joins `_uploads`. `_writer` takes one upload part, preserves its per-request offset/index, and rotates an unfinished transfer to the tail of `_uploads`. It then clears `prefer_upload`, so if a command is ready the next selection is a command. After a command, a ready upload gets the next turn; a backlog of commands cannot indefinitely starve uploads. Multiple commands already ahead of a publish can nevertheless alternate with multiple upload parts before that publish is selected. Also, the next selection cannot preempt an already awaited `stream.write`. Each successful write ends with an `asyncio.sleep(0)` checkpoint.

`_submit` caps pending plus decoding requests, with a slot reserved for cancel. An upload row whose request is no longer pending is skipped before it is serialized. On disconnect, pending requests follow their existing lost/unknown rules, queues are cleared, and the stream is cancelled. The writer sets `started` before it first awaits a command write because an errored gRPC write does not prove the peer received nothing. Changing part scheduling must preserve these state transitions as well as order and fairness.

## How the trace distinguishes the intervals

Use the same single-process unpaced workload and UDS, profiling only shared at 1 MiB: 400 warmup and 1,600 measured slots at 100/s. Match a publish `seq` to its local request ID and actual write entry, then intersect its submit-return→write-entry interval with every preceding write on that same Connect. For each state upload record request ID, part index, bytes and command/upload/pending depths. Measure write entry→gRPC asyncio Future completion, completion→writer return, and time not covered by any write; record 5 ms event-loop timer lateness and state submit/decode/verify boundaries. No production or installed file is modified by the trace. The loop Future hook is active only within a writer's gRPC write; the analysis checks one creation and one successful completion for each relevant write.

The completion marker is the Python Future's `set_result` point, before writer resume. On Linux the gRPC completion poller normally dispatches the Future callback via the event loop. The interval before that marker can include transport work, time before the callback is dispatched or both; a late timer alongside it is evidence of loop delay, not a native gRPC completion timestamp. Completion→resume and write-free wait are measured separately. The diagnostic does not score against the Linux gate.

## Result

All 400 warmup and 1,600 timed ACKs and deliveries completed without errors. The timed window completed 15 reads and 18 writes (0.94/1.13 ops/s); the trace has 25,865 points with none omitted. The 16 slowest timed ACKs and deliveries are the same sequences. There was substantial multipart head-of-line cost, but the writer continued to alternate frames while publications were queued.

| Timed cohort (16 publish seq) | Submit→write entry | Upload entry→Future | Upload Future→resume | Earlier publish entry→Future | Earlier publish Future→resume | No write in progress |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Slowest end-to-end ACK / Delivery | 928.13 | 357.53 | 8.36 | 91.45 | 341.01 | 129.79 |
| Longest submit→write entry | 995.39 | 333.25 | 6.85 | 107.17 | 404.97 | 143.16 |

Values are means in ms, clipped to each publication's own queue interval. The first row accounted for about 1,041 ms of mean end-to-end latency including about 22 ms before the call. The write-free column also includes normal scheduling gaps, frame preparation and other loop work; it is not a direct measure of starvation.

- **Seq 1267 → publish request 1305:** 1,104.50 ms to Delivery, 762.64 ms in the writer queue. No write was in progress at submit. The writer sent parts **1–32 of state request 1266**, with an older publication before each part, then finished draining older publications. Part 22 alone took 215.33 ms to Python Future completion and 0.33 ms more to resume. A 5 ms loop timer was 209.08 ms late during that write, so the 215.33 ms cannot be attributed to transport backpressure alone. Across the slowest 16, no single upload write overlapped more than 215.66 ms of a queue interval, and a part already underway at submit overlapped at most 72.44 ms.
- **Seq 1270 → publish request 1308:** 1,078.48 ms to Delivery, 1,071.61 ms in the writer queue. It waited through parts **4–32 of request 1266**, again interleaved with older publications. After the multipart ended, the preceding publish **1307** completed its gRPC Future in 0.19 ms, but the writer resumed **338.26 ms later**. Synchronous submission of state write **1383** occupied 337.89 ms of that interval and a timer was 334.02 ms late. This is direct evidence of a ready writer being delayed on the loop in the shared run; it is independent of whether part 22 was blocked in gRPC before the callback.

For context, the 566 upload parts whose writes entered during the timed window had a median/max entry→Future of 2.55/218.41 ms and median/max Future→resume of 0.08/26.80 ms. The longest pre-completion part was request 547 part 13. All 566 had commands waiting when part preparation began; none was followed immediately by another upload part. Multiple later parts from one request appeared ahead of 1,471 of 1,600 publishes; `preceding_writes` in the summary preserves the actual order and all three timestamps for each tail sequence.

## Decision

No dev A/B or product patch: the existing writer grants a command turn after each part when both queues are nonempty, and the traced multipart already does that. The repeated part cost is paid while draining **older FIFO commands**, not because the upload exclusively holds the writer until its last part. A change that merely yields or alternates after every part would repeat the existing policy. A single non-preemptible write can contribute, but did not explain most of the observed queue time. The large measured completion→resume delay is a separate contributor within this shared run.

If the shared policy is revisited, a candidate is a **small bounded burst of existing FIFO commands per upload turn** while both queues are nonempty, forcing one upload part at the end of each burst. This changes the current 1:1 service ratio while preserving command FIFO and upload rotation. It would need a separately agreed diagnostic A/B: compare the same queue components, state completion rate and maximum upload service gap; check part order, the pending cap and reserved cancel slot, and existing cancel/drop/unknown behavior. It would not interrupt a write already in progress or fix delayed resumption after a completed Future. To attribute the long part itself, capture a native poller dequeue timestamp before dispatch to the loop (or correlate a router receive timestamp with the existing callback and timer). No gate change follows from this window.

## Evidence

`E:/yami-side-work/next-bench-evidence/linux-shared-442745d/` contains the raw trace, publication and state rows, `summary.json`, replay tooling, build and live artifact hashes, and `vm-cleanup.log`. The loaded router ELF matches the build and run metadata. The VM scratch was cleared after checking its processes and UDS; unrelated scratch remained in place.
