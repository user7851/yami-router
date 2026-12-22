# Next stock delivery diagnostic — offline preparation

## Status

Offline preparation complete. No builds, Windows/Linux runs, routers, live workloads, remote writes, or Rust-cache cleanup were performed.

The earlier official-wheel/native-CQ work did **not** produce runtime timestamps: the official `grpcio 1.81.1` `cp314-cp314-win_amd64` wheel was verified, but the diagnostic native build was stopped during Core compilation. The existing evidence therefore cannot distinguish CQ readiness from later poller/GIL scheduling.

## Runner capabilities verified offline

The existing dev-only runner was validated by source inspection (no invocation): `development/tooling/run_next_bench.py` exposes `--diagnostic-output` as an alternative to scored `--output`, rejects `--setup-output` with it, and restricts it to `RWP`, profile `L`, separate topology, and client part sizes 1 MiB, 4 MiB, or 8 MiB. The default loaded schedule remains 1,000 warmup and 3,000 measured slots; the driver keeps the normal 10-second operation timeout and the existing state/publish correctness paths.

## Prepared procedure (later authorized Windows run only)

1. Use the exact unchanged stock candidate, official installed wheel, release router binary, and corpus whose SHA-256 values are recorded in the run manifest. Start a fresh router and use the normal loopback TCP bootstrap. Do not use the Linux VM; if a later Linux phase is separately authorized, use only `vmssh`.
2. Keep the original RWP/L separate roles and connections, seed 42, wire payload, client/server part size, no compression, and the normal `--seed` preparation. Use one private scratch output directory and a new diagnostic JSONL path; never overwrite an existing output.
3. First use the serial idle correctness control required by the native-CQ proposal (3 publications plus 8 publications, as applicable to the preserved runner/control). Then inspect the unchanged worst Windows stock cell: RWP/L separate, 1 MiB, corresponding to cell 131 / the `seq=2397` timeout boundary. Include the unchanged 64 KiB non-timeout control only if the selected diagnostic runner supports that control; the current `--diagnostic-output` guard does not, so this is a documented blocker rather than a reason to relax the guard.
4. The later 1 MiB invocation shape is:

   `python -B development/tooling/run_next_bench.py --endpoint <fresh-loopback-endpoint> --router-pid <fresh-router-pid> --router-binary <exact-router> --package-artifact <official-wheel> --corpus <verified-corpus> --diagnostic-output <new-scratch>/publication-diagnostic.jsonl --load RWP --profile L --part-bytes 1048576 --variant stock-cq-diagnostic --repeat 1 --order-seed 42 --seed`

   The command is recorded only as a procedure; it was not run. A diagnostic run must not be passed to the summarizer or used as a gate result.

## Expected raw output and matched work

The diagnostic JSONL is an unscored event trace containing identity fields (OS/profile/load/part size/variant/repeat), `slot`, `submitted` or `not_submitted`, ACK wait outcomes, delivery wait outcomes, and per-role `peer_closed_observed`. It records numeric sequence/request identifiers, monotonic times, queue counters and allowed fixed categories only; it does not record payload, credentials, endpoint details, arbitrary error text, or gRPC details. The runner writes the trace in `finally`, including after an ordinary benchmark failure; forced process termination remains a trace-loss case.

Count a state work item as matched only when the same unchanged scheduled window has a completed, validated state-read or state-write terminal on both compared arms, with the same operation type, input corpus/value, correctness result, and no preparation or warmup failure. Report read/write counts and bytes, decode duration, and (only for any explicitly approved process arm) IPC round-trip separately. Do not match by elapsed time alone, and do not count timed-out, `not_sent`, disconnected, duplicate, or unvalidated operations as completed state work.

## Decision boundary and blocker

This runner-level trace can identify a gap from publish submission through ACK/delivery observation, but it cannot separate native completion-queue readiness, poller/GIL acquisition, Python callback scheduling, server outbound processing, and client result observation. Therefore it cannot prove or disprove a native-CQ cause. A useful next decision requires the preserved native probe marks: `write start → CQ event obtained → callback publication/entry → callback completion → write return`, first checked for monotonic ordering on the serial idle control and then on the 1 MiB worst cell. Large start→CQ supports transport/CQ investigation; large CQ→callback/return supports poller/GIL/event-loop scheduling; neither large moves investigation to server outbound or client observation.

The exact official-wheel native probe remains blocked because the prior same-version Core build was stopped at high cost before linking/runtime. No replacement build is authorized in this phase. The existing 64 KiB control is also not accepted by the current diagnostic-output guard, and changing that guard or workload would be a candidate modification; retain this as a follow-up implementation decision.

## Constraints

This phase is offline only. The Windows host is reserved for live F and the Linux VM for the state-sharing A/B. If Linux is later authorized, `vmssh` is the sole access mechanism. No candidate production files or runtime dependencies may be modified.
