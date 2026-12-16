# Windows delivery outcome attribution

## Decision

**Outcome: router enqueue delay remains falsified for the captured pairs, but missing/timed-out publications cannot be causally attributed to the router from this evidence.** The trace covers router publish correlations, while the client metrics identify operation sequence numbers; the current artifacts do not contain a shared publication identity that joins every scheduled slot to every router event. Therefore the small interval applies only to captured pairs. It must not be extrapolated to the 1,248 timed-out or 1,277 not-sent slots in the prior 8 MiB run.

The targeted common-part-size rerun also cannot establish that tracing changes the failure: at 1 MiB, stock nearly completed while the trace-enabled arm failed much more often. That difference makes diagnostic overhead or ordinary run variance a confounder. It is evidence that the comparison needs a lower-overhead shared identity/timing design, not evidence of a new causal queue mechanism.

## Retained 8 MiB accounting

The final bounded-trace 8 MiB RWP/L status reports 3,000 measured publish slots, with:

| Outcome | Count | Interpretation |
|---|---:|---|
| ACK success | 475 | Client observed a successful publish ACK |
| Delivery success | 475 | Client observed the corresponding delivery |
| ACK timeout | 1,248 | No ACK before the client timeout window |
| Delivery timeout | 1,248 | No delivery before the client timeout window |
| Not sent | 1,277 | Client never issued the operation within the measured schedule |
| Metrics unmatched | 1,247 | Client-side observations left unmatched at shutdown/failure |

Warmup is separate: 1,000 warmup ACKs and deliveries completed successfully. The measured part target was 8 MiB, and the setup also completed 10 reads and 8 writes. Router trace coverage in this run was 2,723 complete handler-entry/send-return pairs, all marked queued. These pairs are not equivalent to 2,723 client-completed publications: the trace correlation is a router request ID, while client metrics use operation sequence IDs.

The retained status and command records are:

- `E:\yami-side-work\windows-delivery-trace-exec-20261216\trace-run-bounded\8388608-RWP-L-separate\status.json`
- `...\command.json`, which confirms `--part-bytes 8388608`, `--order-seed 42`, `--count 3000`, and `--server-result-part-bytes 8388608`.
- `...\router.delivery-trace.jsonl`, `metrics.jsonl`, and `setup.jsonl`.

## Targeted common-part-size control

To address the prior accounting weakness, a fresh isolated pair used one explicit `--size 1048576` for both P0/S and RWP/L, with seed 42, the pinned official wheel/runtime, the same 1,000 warmup and 3,000 measured target, and the same corpus/setup.

| Arm/cell | ACK success | Delivery success | ACK timeout | Delivery timeout | Not sent | Complete trace pairs |
|---|---:|---:|---:|---:|---:|---:|
| Stock P0/S | 3,000 | 3,000 | 0 | 0 | 0 | n/a |
| Stock RWP/L | 2,971 | 2,972 | 29 | 28 | 0 | n/a |
| Bounded trace P0/S | 3,000 | 3,000 | 0 | 0 | 0 | 4,000 |
| Bounded trace RWP/L | 1,478 | 1,478 | 1,079 | 1,079 | 443 | 3,557 |

The trace interval remained small in the common-size run:

- P0/S: median 14.3 µs, P95 24.6 µs, P99 29.4 µs, maximum 126.0 µs.
- RWP/L: median 13.4 µs, P95 28.4 µs, P99 41.8 µs, maximum 654.6 µs.

The stock-versus-trace RWP/L difference is not actionable causal evidence because enabling the diagnostic changes the binary and can affect scheduling. It does, however, rule out treating trace-arm missing rows as a clean stock outcome. No client timing probe or product-source change was added.

## Provenance and evidence

- Base/source pin: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Official wheel SHA-256: `dbf2a50c3b16c70c989fd3d5b07a7e61dafba7ff6d1067852de27cc90b54fa9c`.
- Runtime: CPython 3.14.7, grpcio 1.81.1, protobuf 6.33.5.
- Diagnostic binary used in the bounded arm is retained under `E:\yami-side-work\windows-delivery-trace-exec-20261216\yami-router-trace-bounded.exe`; its hash is in `diagnostic-binary-bounded.sha256`.
- Common-size raw evidence: `E:\yami-side-work\windows-delivery-attribution-1m-20261216\stock`, `...\trace`, and `sha256.txt` where available. The hash inventory command encountered a self-inclusion read warning while writing its own output; the per-run manifests and raw files remain intact.
- Prior 8 MiB raw evidence remains under `E:\yami-side-work\windows-delivery-trace-exec-20261216\stock-run` and `trace-run-bounded`.

## Scope and next step

This is unscored diagnostic evidence. It does not alter release thresholds, claim native CQ readiness, claim pre-GIL readiness, or identify a client-side causal mechanism. The precise next experiment is a single shared publication identity emitted at client submit and router handler entry/send return, with bounded non-blocking diagnostics and a matched stock/diagnostic design whose overhead is independently quantified. Until then, classify missing/timed-out requests as unresolved client/transport scheduling outcomes rather than router enqueue delay.

The candidate worktree and stock artifacts were not edited. No candidate source changes or pushes were made. No Rust build was needed for the common-size rerun, and task-owned temporary state was cleaned after execution.
