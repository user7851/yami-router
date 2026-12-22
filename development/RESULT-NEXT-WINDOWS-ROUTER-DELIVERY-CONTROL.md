# Windows router delivery-control result

## Decision

**Blocked / unmeasured; no release-gate claim.** The distinct router-owned question was defined as `Publish handler entry -> per-recipient send/enqueue return`. The falsifiable prediction was: a materially large interval in the representative RWP/L cell versus P0 could explain the post-submit delivery tail; a small interval while delivery remains late would falsify this interval as the explanation. No new timing values were produced in this slot, so neither outcome is claimed.

The local native CQ wheel route remains closed. This work did not claim pre-GIL CQ readiness, change product code, alter thresholds, or push anything.

## Exact-SHA control and provenance

- Source SHA: `15a84c4575d875689d16c29ed36b3d418559350b`.
- The candidate worktree was not reset or overwritten. Existing source edits and unrelated task files were preserved.
- An isolated `git archive` of the exact SHA was built under `E:\yami-side-work\router-control-scratch-20261216` with task-owned `CARGO_TARGET_DIR` inside the scratch tree.
- Locked release control: `cargo test --locked --release -p yami-router --lib next_connect -- --test-threads=1`; **15 passed, 0 failed**.
- Official wheel: `yami-0.1.1-py3-none-any.whl`, SHA-256 `dbf2a50c3b16c70c989fd3d5b07a7e61dafba7ff6d1067852de27cc90b54fa9c`; preserved provenance identifies the pinned official runtime as CPython 3.14.7 / grpcio 1.81.1 / protobuf 6.33.5.
- Raw control artifacts: [windows-router-delivery-control-evidence-20261216](windows-router-delivery-control-evidence-20261216/), including source SHA, test transcript, wheel hash/provenance, and cleanup record.

## Why the paired diagnostic did not run

The available Windows matrix runner is hard-coded to earlier candidate SHAs (`45d8c36`, `00986c1`, or `18e93e4`) and the preserved official-wheel probes measure client writer/decode boundaries, not router `send`/queue selection. The exact-SHA router source has journal records for publish outcomes but no monotonic marks around the selected interval. Adding those marks and running P0/RWP/L would require a new instrumented router binary and a matching exact-SHA runner; silently substituting the historical writer proxy would duplicate prior work and could not answer this question.

Historical evidence is retained separately and is not relabeled: the official-wheel writer probe reported `peak_commands_at_write_return=1027` for its 8 MiB separate RWP/L cell, with all 1000 warmup ACKs and deliveries observed, but it does not measure router handler-to-enqueue time and is not this result.

## Cleanup and handoff

The isolated source, release target, Python/task scratch, and Rust caches were removed after use; the evidence directory remains. No stock artifact, candidate source, machine configuration, remote state, or release gate was changed. The next valid experiment needs an exact-SHA instrumented router trace around `publish` dispatch and `send` return, then one paired P0/RWP/L run with matched completed work and unchanged gate.
