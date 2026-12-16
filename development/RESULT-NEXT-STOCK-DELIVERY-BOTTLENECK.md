# Stock delivery bottleneck: offline review result

## Findings

- **Worst Windows failure — 1 MiB separate, cell 131:** the first delivery timeout was `seq=2397` at +23.974 s. Before that boundary, successful delivery p99 was 9,753.5 ms, with 9,743.4 ms after `Peer.publish` submit. After the boundary, successful p99 remained 9,983.9 ms, with 9,955.0 ms after submit. The next post-boundary slot also completed successfully, but took 6,302.7 ms after submit. Thus the failure is not explained by a one-time state phase or only by delay before client submit.

- **Non-timeout control — 64 KiB separate, cell 86:** delivery p99 was 445.0 ms; submit p99 was 255.1 ms and submit-to-delivery p99 was 393.0 ms. Twenty-six of the thirty slowest successful slots were dominated by the post-submit interval. Shared cell 37 shows the same shape (460.5 ms total, 420.5 ms post-submit). The tail therefore survives separate Connect topology and is not established as a state-sharing-only effect.

- Linux exact-`e24fe72` stock cells complete without the Windows timeout, but all four RWP/L cells still fail delivery p99 and sampled RSS. This confirms a cross-platform latency blocker, not a Windows-only timeout mechanism; OS, transport, and host differences prevent treating the Linux values as a causal A/B.

- Existing stage/writer diagnostics on other instrumented revisions show the likely queue boundary: publisher `grpc.aio.write` can hold the single writer while the queue grows. For a representative delayed request, 10.38 s was measured before callback publication and 7.58 s after callback publication before the writer resumed. However, the stock metrics do not expose server receive, native completion-queue readiness, callback scheduling, or client result observation, and the diagnostic revision is not an exact stock A/B.

## Decision

No contract-compatible production change is supported. Dropping timed-out accepted publications, raising pending capacity, removing the writer yield, or overlapping writes would alter delivery/cancellation/ordering semantics or merely move the queue. A local timeout does not prove cancellation and must not authorize retry.

## Smallest next observation

Run one diagnostic-only Windows comparison on the unchanged workload/topology and exact stock path, instrumenting the same publisher `write` with monotonic marks for:

1. `write` start;
2. completion-queue event obtained, before GIL acquisition;
3. callback publication/entry and callback completion;
4. `write` return, with the existing submit, server-receive, ACK, and delivery marks.

The required falsifiable prediction is:

- a large **start → CQ** interval points toward native transport/completion progress;
- a large **CQ → callback/write return** interval points toward poller/GIL/event-loop scheduling;
- neither interval large, with delivery still late, moves the search to server outbound/receiver processing or client result observation.

Keep this as an unscored observation: preserve payload, seed, slot counts, topology, timeout, and delivery semantics. First validate timestamp ordering on a serial idle control, then inspect the worst Windows cell and one 64 KiB non-timeout cell. Do not change release thresholds or use this probe as a gate result.

## Evidence reviewed

- [Windows stock report](IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-E24FE72.md)
- [Windows tail breakdown](IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-E24FE72-TAILS.md)
- [Linux stock report](IMPLEMENTATION-NEXT-BENCH-LINUX-STOCK-E24FE72.md)
- [stage localization](IMPLEMENTATION-NEXT-BENCH-RWP-STAGES.md)
- [writer localization](IMPLEMENTATION-NEXT-BENCH-RWP-WRITER.md)
- [native completion feasibility review](IMPLEMENTATION-NEXT-BENCH-RWP-NATIVE-WINDOWS.md)

This review made no builds, live runs, runtime changes, commits, or remote writes.
