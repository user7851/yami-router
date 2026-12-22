# Windows live F: L/8 MiB read ordering

**The original Windows L/8 MiB result remains FAIL.** The saved run shows that the reader observed the final `ResultPart` before any same-Connect `Delivery`. It does not show whether the router received `Publish` before or after it handed that final part to tonic. Windows L/4 MiB and Linux L/8 MiB passed the same observed-order check. These runs do not isolate an OS, transport, or router defect.

## Evidence and frame positions

Compared the [Windows run on `5a1dbe0`](IMPLEMENTATION-NEXT-TRANSFER-WINDOWS-5A1DBE0.md) and [Linux run on `cb07709`](IMPLEMENTATION-NEXT-LINUX-LIVE-F-CB07709.md). The saved cell logs match the recorded hashes. The corpus manifest, F harness, benchmark helper and Python client module have identical hashes in both sets of provenance; the tracked router, protocol, client, tooling and `Cargo.lock` are unchanged between the tested revisions. The runs used separately built release pairs; Windows used loopback TCP and CPython 3.14.7, Linux used a Unix socket and CPython 3.14.10. Both used grpcio 1.81.1 and protobuf 6.33.5.

In all three cells, upload abort kept A and upload commit installed B. During the read, the owner receives `ResultPart[0]`, awaits the snapshot `Publish` write on that Connect, then waits without another application read until the observer has received its copy and committed A. The [harness](tooling/check_next_transfer_gate.py#L240-L281) filters `PeerChanged` and checks result indices as it reads. `StateRead` is request 2, `Publish` and its `PublishAck` are request 3, and `Delivery` has request ID 0.

| Saved cell | What the application observed |
| --- | --- |
| Windows L/8 MiB | `ResultPart[0]`, then after the marker `ResultPart[1..4]` in order, with `last` at 4 and no `Delivery` by then. The assertion stops the read at `last`; `Delivery` after `last` and the held/new hashes were not verified. The observer's receipt and write had already completed. |
| Windows L/4 MiB | `Delivery` after the application read of part 0 and before `ResultPart[8,last]`; `PublishAck` with `(queued=2, skipped=0)` observed; held B and new A verified. The log does not locate `Delivery` between specific intermediate parts. |
| Linux L/8 MiB | Same PASS checkpoints, with `last` at index 4. The log does not locate `Delivery` between specific intermediate parts. |

The logs contain checkpoints, not a frame dump. The indices above follow from the checked sequence and the following byte calculation, not from timestamps or raw frame capture.

## L part calculation

The generated L/B value is 33,554,432 compact JSON bytes (SHA-256 `4354238db77eec98ef3b8fb2efab2020259ed5f199d9860812d2ab81d930cf0f`). The exact-path read response adds 38 bytes (`{"results":[{"status":"ok","value":…}]}` with no `paths`); the manual upload document adds 81 bytes for the edit wrapper and `chat.sessions.bench.history` address. For either transfer the request ID takes two protobuf bytes including its tag; index 0 is omitted, later indices add two bytes, and `last=true` adds two. The [router splitter](../crates/yami-router/src/next_connect/connection.rs#L737-L781) and [manual upload splitter](tooling/check_next_transfer_gate.py#L152-L164) cap the full protobuf envelope at 8,388,608 bytes.

| Transfer and target | Parts | Data bytes by index | Full protobuf bytes by index |
| --- | ---: | --- | --- |
| Read, 4 MiB | 9 | 0–7: 4,194,304 each; 8: 38 | 0: 4,194,316; 1–7: 4,194,318 each; 8: 48 |
| Read, 8 MiB | 5 | 0: 8,388,596; 1–3: 8,388,594 each; 4: 92 | 0–3: 8,388,608 each; 4: 102 |
| Commit upload, 4 MiB | 9 | 0–7: 4,194,304 each; 8: 81 | 0: 4,194,316; 1–7: 4,194,318 each; 8: 91 |
| Commit upload, 8 MiB | 5 | 0: 8,388,596; 1–3: 8,388,594 each; 4: 135 | 0–3: 8,388,608 each; 4: 147 |

The abort upload sends only index 0. After the application reads part 0, L/4 has **8 result messages / 29,360,314 bytes** left and L/8 has **4 / 25,165,946**, including five gRPC framing bytes per message and excluding HTTP/2 overhead and other messages. Those are unread bytes, not measured resident or buffered bytes. L/8 gives the router fewer result-part scheduling opportunities and starts `Publish` after a larger first message. Its last message is only 107 gRPC bytes, versus 53 at L/4. This makes earlier hand-off plausible at L/8; it does not establish that it happened or explain the Linux comparison on its own.

## What the barrier bounds

1. **Client write:** `await call.write(...)` completes a local gRPC operation. Neither this completion nor the later start of `call.read()` measures remote receipt. The marker bounds observer delivery and commit before the next application read; it does not bound when the router emitted the result.
2. **Router receipt and routing:** the decoded frame reaches the driver at [`incoming.message()` → `receive`](../crates/yami-router/src/next_connect/connection.rs#L127-L147). `Publish` then runs preparation and matching before [`Owner::publish`](../crates/yami-router/src/next_connect/connection.rs#L556-L581) queues deliveries and the driver queues `PublishAck`. Thus even early receipt can be followed by late delivery enqueue. On a PASS the same-Connect ack confirms two successful enqueues, not a timestamp for either. On the FAIL the observer only confirms its own delivery.
3. **Final part hand-off:** the driver selects an eligible small frame or generates a result part when it reserves the one outbound slot. [`next_outbound`](../crates/yami-router/src/next_connect/connection.rs#L617-L649) alternates when both classes are available; it cannot pass a result already in that slot. The next boundary is `Responses::poll_next` returning the final frame to tonic from that slot, distinct from `slot.send`, encoding, socket write, and application read. The saved logs locate neither server event.

In locked tonic 0.14.10, `EncodeStream` polls the response stream and flushes at the 32 KiB default yield threshold or on pending with accumulated bytes. Each large result part individually crosses that threshold; a short tail can be encoded in the same batch as subsequent small messages, in stream order. Hyper 1.13.1 `PipeToSendStream` can poll a body frame before reserving HTTP/2 capacity, hold it across `poll_capacity`, and submit it to h2 once send capacity is available. HTTP/2 flow control, the transport and gRPC Core can decouple server hand-off from `grpc.aio` application reads; the one router slot is not an end-to-end buffer limit. None of those layers reorders messages on one Connect. The logs cannot place the pending data in any particular layer or quantify its occupancy.

## Discriminating control

The saved evidence is sufficient for the order comparison; repeating the stock cell cannot locate the missing boundary. If the Linux M control yields a portable probe, coordinate reuse through the task owner for a single Windows L/8 control on an independently verified Windows release pair. Keep the original cell immutable. The relevant trace points are client `Publish` write start/return, router decode/dispatch of request 3, own `Delivery` enqueue, final-result `slot.send`, `Responses::poll_next` handing off `last`, and client observations on a common or calibrated monotonic timeline. `last` handed off before receipt identifies output already beyond the driver; receipt before `last` but own enqueue after final slot send identifies a remaining publication-processing or scheduling window. Enqueue before slot send requires checking small-frame eligibility/selection, including lookahead and alternation, rather than attributing the order to buffering. A client-only trace can confirm read order and eventual delivery but cannot separate those server cases.

This review ran byte arithmetic in memory and verified existing evidence; it did not launch a router or allocate run scratch. No Windows F scratch or `yami-router.exe` process remained at the cleanup check. The raw evidence remains in `E:/yami-side-work/next-bench-evidence/windows-f-5a1dbe0/` and `E:/yami-side-work/next-bench-evidence/linux-f-cb07709/live-f/`.
