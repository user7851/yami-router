# Live F order investigation

Status: bounded investigation complete. No candidate, harness, gate condition, production source, dependency, remote, release, or credential state has been changed.

## Initial evidence and scope

- Plan scope: start from `4462970`; diagnose where observed `Delivery` / final `ResultPart` order can diverge; distinguish contract, harness, and runtime; preserve failures; identify only the next smallest defensible experiment.
- Linux report: `IMPLEMENTATION-NEXT-LINUX-LIVE-F-CB07709.md`; 10/12 pass, M/4 MiB and M/8 MiB fail with `final ResultPart arrived before same-Connect Delivery`.
- Windows report: `IMPLEMENTATION-NEXT-TRANSFER-WINDOWS-5A1DBE0.md`; 9/12 pass, M/4 MiB, M/8 MiB and L/8 MiB fail with the same observed-order assertion.
- Migration gate: F requires same-Connect `Delivery` before final `ResultPart` for the read interleave, plus upload abort/commit and hash checks. F is deterministic coverage, not a percentile result; all required platform/profile/part cells and release-SHA evidence remain gate conditions.
- Harness: `tooling/check_next_transfer_gate.py` pauses application consumption after the first non-final result part, publishes, waits for another Peer to observe/commit, then consumes frames and asserts `Delivery` before `last`. The harness explicitly notes that gRPC/HTTP2 may buffer frames before the pause; this establishes observed frame order, not the server serialization instant.

## Working diagnosis before source inspection

The failure is currently an observation-level ordering failure, not evidence of payload loss, snapshot corruption, or a contract violation by itself. The contract requires ordered small/control frames per recipient interleaved with state parts, but does not make an application-level read pause a server-side serialization barrier. The next step is a source/provenance check at `4462970` and the relevant writer/queue paths, followed by an offline deterministic harness/source comparison only if it can distinguish contract from buffering without changing the candidate.

## Source and incident review

At the requested starting point, `4462970` is a design commit only; it does not contain a live-F fix or gate decision. The relevant current path is unchanged in the candidate worktree:

- `Connection::run` keeps one `waiting_small` lookahead and one `out` writer slot. It may reserve/send a result part when the small frame is not yet available. The application not calling `receive()` does not stop this loop because tonic/gRPC can continue polling the response stream.
- `Connection::next_outbound` prefers a currently available small frame when `prefer_result` permits it, then alternates back to the result deque. It cannot reorder a result already sent into `out`, and it cannot wait for a publication that has not completed decode/match/enqueue.
- `Owner::send`/`enqueue` places `Delivery` and `PublishAck` into the bounded small queue. Queue admission is not the same event as `Responses::poll_next`, tonic handoff, HTTP/2 transmission, or Python application observation.
- The wire reference says small frames preserve router-recipient order while interleaving with state parts. It does not state that a `Publish` issued after the client receives `ResultPart[0]` must be observed before `last` when `last` has already crossed an internal handoff.

The closest incident record, `IMPLEMENTATION-NEXT-BENCH-RWP-FAILURE-REVIEW.md`, preserves the separate RWP timeout/disconnect incidents but does not identify this F ordering as their cause. It explicitly says the saved benchmark categories cannot distinguish client delivery-queue overflow, server outbound queue overflow, worker/scheduler delay, or transport backpressure. No incident report supplies a first server-side timestamp for these F cells.

## Contract / harness / runtime separation

| Layer | Established fact | Not established |
| --- | --- | --- |
| Contract | Multipart parts are ordered and the gate currently requires observed same-Connect `Delivery` before final `ResultPart`; frame limits and upload abort/commit rules are explicit. | An unconditional server guarantee that a publication triggered after part 0 must overtake an already-selected final part. |
| Harness | `gated_snapshot` pauses application consumption after part 0, waits for another Peer’s publication marker, then checks observed frame order. It correctly records `last` before `Delivery` as FAIL under the current gate wording. | A server-side barrier, publication receive timestamp, enqueue timestamp, slot-selection timestamp, or proof that `last` was not buffered/handed off before `Publish` became ready. |
| Runtime/transport | Controlled source-level schedules show `Delivery < last` when delivery is queued before the next result selection, and `last < Delivery` when the next/final result is already in the writer slot. Large parts reduce selector opportunities; tonic/HTTP2 can progress independently of Python reads. | Which transition won in each historical live FAIL. The Windows causal probe located one diagnostic attempt’s boundary, but does not retroactively assign the uninstrumented historical cells. |

The Linux causal control (`IMPLEMENTATION-NEXT-LINUX-F-ORDER-54E9F0B.md`) is the smallest useful evidence: all 12 controlled schedules matched the expected source behavior, while the relay/direct traces could not place the historical `last` at router enqueue, slot send, or tonic handoff. The Windows review (`IMPLEMENTATION-NEXT-WINDOWS-L8-ORDER.md`) reaches the same limitation. Therefore the existing failures must remain recorded, and no candidate or gate condition should be changed from this investigation.

## Smallest defensible follow-up

No live load or Linux VM access is needed for this bounded module. The next experiment, if separately authorized, is one diagnostic server/client timeline on an immutable release pair and one representative control (prefer M/8 or L/8), not a matrix rerun:

1. Preserve the existing F harness and gate result as-is.
2. Add a bounded, redacted timeline only for: client publish write start/return; router request decode/dispatch; `Delivery` enqueue; final-part `slot.send`; `Responses::poll_next` handoff; and client observation. Use request/part IDs, role, stage, sizes/counters, and monotonic timestamps only; no payloads, credentials, or raw gRPC traces.
3. Interpret only causal order: if final-part handoff precedes router receipt, the result was already beyond the driver; if receipt precedes delivery enqueue, publication processing/scheduling is implicated; if enqueue precedes final selection, inspect selector readiness/alternation; if all server events precede observation, the remaining gap is transport/client buffering.
4. Keep it diagnostic and outside gate metrics. Do not alter queue limits, timeouts, part sizes, or scheduling policy. A production fix is not justified until one of those boundaries is established.

## Result

Diagnosis complete for this plan. Historical Linux failures (M/4, M/8) and Windows failures (M/4, M/8, L/8) remain preserved. The evidence supports a race between publication readiness and result-part handoff/buffering, but does not identify a defect or authorize a candidate change. No new router was launched, no Linux access was requested, no Rust build cache was created, and no cleanup beyond the result file was required.
