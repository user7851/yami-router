# Windows shared-Connect publication boundaries result

Date: 2026-12-16. This is a bounded diagnostic comparison, not a benchmark result, release signal, or causation claim. Candidate source was preserved and no push was made.

## Pinned inputs and evidence

The run reused the pinned 1 MiB cell 131, the published wheel and corpus from `E:/yami-side-work/next-bench-evidence/windows-gate-d15d5e1/`, and the previously preserved trace executable `E:/yami-side-work/windows-delivery-trace-exec-20261216/yami-router-trace-bounded.exe`. The shared topology used one `shared` Connect for reader/writer/publisher plus a subscriber Connect. No Rust build was needed; every temporary Python runtime was removed after its cell.

Final raw evidence:

- Trace-off: `E:/yami-side-work/next-windows-publication-boundaries-20261216-final/trace-off-final/131-1048576-RWP-L-shared-r1/`
- Trace-on: `E:/yami-side-work/next-windows-publication-boundaries-20261216-final2/trace-on-final2/131-1048576-RWP-L-shared-r1/`
- Trace-off diagnostic SHA-256: `bb9741f9a5a2950ff8fb34bd0569619647116f8657f21e14886d866acd2308a1`
- Trace-on diagnostic SHA-256: `3c8a20926b49c38d803516cdaf20cb3ea8dd5e3a4c4261f918d3f5caaa70fb8c`
- Trace-on router trace SHA-256: `3f2e9529f69e4d83253a18173fe8621d1e7b4d178faac5802cc2359c0a3b705d`

Two earlier attempts are retained as harness non-results: the stock diagnostic parser rejected shared mode, and one generated run used the default window. Neither is used for comparison.

## Matched diagnostic

Both final cells used 1 MiB server/client targets, shared RWP/L, repeat 1, and 1000 warmup plus 3000 measured slots (4000 diagnostic slots total). Client diagnostics recorded sequence, request ID, and shared-Connect operation activity. The trace-on router recorded request IDs at handler entry and send return.

| Classification | Trace-off | Trace-on |
|---|---:|---:|
| Slots | 4,000 | 4,000 |
| Submitted | 4,000 | 4,000 |
| Not submitted | 0 | 0 |
| Client ACK success | 3,996 | 4,000 |
| Client ACK rejected/timeout path | 4 | 0 |
| Delivery success | 3,996 | 4,000 |
| Router-seen request IDs | not instrumented | 4,000 |
| Router markers | not instrumented | 8,000 |
| Router queued=true markers | not instrumented | 8,000 |
| Unmatched client/router joins | not applicable | 0 |

The trace-on cell joined every submitted request ID to two router markers. All router markers were queued successfully. No reconnect occurred, so no observations required exclusion; the identity remains scoped as `(Connect instance, generation, request ID)`.

The four trace-off non-successes were rejected/timeout-path observations in the client diagnostic, while the corresponding trace-on cell completed all 4,000. This is a small diagnostic difference, not sufficient to attribute causation or establish that instrumentation improves behavior. The trace-on measurement is therefore treated as potentially perturbing and not as a release-quality performance comparison.

The diagnostic had interleaved shared state activity in the official RWP/L workload. The client diagnostic did not emit a separate state-operation event class in this runner, so verified state counts are intentionally not inferred from publication rows. The router journal shut down cleanly for both cells; no native CQ or pre-GIL timing inference was used.

## Decision

The shared-Connect identity boundary is validated: submitted publications, request IDs, router markers, enqueue outcomes, ACKs, and deliveries can be classified without conflating not-submitted work. The matched comparison is retained only as bounded evidence that trace-on behavior differed from trace-off in this run; it does not support a release pass, tail-causation claim, or benchmark conclusion.
