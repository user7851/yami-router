# Windows publisher completion attribution

## Status

Review completed using the preserved official-wheel process-decode comparison. No new stock benchmark, Linux run, candidate production change, or push was performed.

## Scope and decision boundary

The required question is whether the Windows publisher tail is attributable to queue/resume scheduling or to publication completion. A submit/ACK-only trace is insufficient. The preserved diagnostic includes publisher `write` stage marks (`write → post → callback → return`), state terminal counts and bytes, decode timings, ACK/delivery outcomes, and raw JSONL evidence. It does not expose the native completion-queue event before poller/GIL handling; any conclusion below therefore stops at the Python callback/publication boundary and does not claim CQ attribution.

## Evidence under review

- Historical implementation/provenance: `development/IMPLEMENTATION-NEXT-BENCH-RWP-DECODE-WINDOWS.md`.
- Native boundary feasibility: `development/IMPLEMENTATION-NEXT-BENCH-RWP-NATIVE-WINDOWS.md`.
- Stock bottleneck and falsifiable prediction: `development/RESULT-NEXT-STOCK-DELIVERY-BOTTLENECK.md`.
- Preserved raw evidence: `E:/yami-side-work/next-bench-evidence/windows-rwp-decode-18e93e4/` and `E:/yami-side-work/next-bench-evidence/windows-rwp-decode-18e93e4-reverse/`.

The comparison is RWP/L separate, official `grpcio 1.81.1` wheel, CPython 3.14.7 x64, seed 42, unchanged wire payload and scheduled workload. The only diagnostic variable was strict `state_read` decode in the existing executor thread versus one prestarted worker process; transport, validation, publish path, topology, and schedule remained stock. Both arms of each pair completed the 1000-slot warmup with 1000 ACK and delivery observations.

## Finding

The process arm produced more publisher returns in the preserved pairs, but the result is not a product fix or native-CQ proof. In the direct order, publisher returns were 95 vs 456 in the first 10 seconds and 487 vs 1089 over the full window (thread vs process), while matched 30-second state completions were read/write 32/31 vs 24/27. In the reverse order, returns were 259 vs 245 in the first 10 seconds and 1213 vs 797 overall (process vs thread), with state completions 28/30 vs 27/25. Thus the effect is order-sensitive and confounded by different completed state work/history; it is not a stable causal separation.

The stage marks do show where the observed publisher time accumulated, but only after the available Python boundary. Direct order first-10-second aggregate budgets were thread `write→post / post→callback / callback→return = 3.68 / 3.45 / 1.04 s` and process `4.69 / 2.97 / 0.73 s`. Reverse order was process `4.68 / 2.66 / 0.62 s` and thread `4.78 / 3.23 / 1.11 s`. This is compatible with queue/resume and callback scheduling effects, but cannot distinguish native CQ readiness from poller/GIL acquisition. The prior native feasibility review confirms that the required pre-GIL CQ timestamp was generated in a diagnostic patch but never linked or run.

## Completion and matched-work interpretation

State work is counted only from successful validated terminal records in the same scheduled window; timed-out, not-sent, disconnected, duplicate, and unvalidated work is excluded. The preserved report records the matched counts and full protobuf-frame bytes separately for reads and writes. The process arm's additional IPC and worker-resume delay is measured together with queueing and scheduling, not as pure IPC. Because the two-order result does not keep state throughput and publisher history matched, it cannot establish that moving decode caused the publication improvement.

## Evidence and provenance checks

Both preserved directories report `scored: false`, have the expected forward/reverse manifests, and contain 27 files including writer, metrics, setup, status, router, summary, and trace records for both arms. Every path listed by each `trace.sha256` verified against its current SHA-256 with no mismatch. The two manifests agree on wheel SHA-256, corpus manifest SHA-256, Python 3.14.7, grpcio 1.81.1, source commit, seed 42, platform, and workload; only the decode order and per-run router binary SHA differ as documented. Raw evidence was not modified or deleted. No task-owned Rust build cache was created, so no cache cleanup was necessary.

## Final conclusion

The strongest supported attribution is: Windows delivery latency includes a substantial post-submit publisher/resume tail, and callback-stage timing varies with scheduling and workload history. The preserved diagnostic does not prove a native completion-queue defect, does not justify changing queue limits, writer semantics, timeout/gate thresholds, or shipped code, and does not replace the missing pre-GIL CQ measurement. A future exact-CQ decision requires the same-version linked diagnostic wheel and the serial-idle plus worst-cell control described in the native feasibility report.
