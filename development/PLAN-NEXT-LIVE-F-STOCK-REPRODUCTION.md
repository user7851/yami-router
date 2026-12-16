# Module: reproduce and bound the stock Live F ordering failure

`RESULT-NEXT-LIVE-F-STOCK-CAUSE.md` contains a current unit regression and a historical causal trace, but no fresh live run at `15a84c4575d875689d16c29ed36b3d418559350b`. Use the released Windows slot and a clean isolated checkout of that SHA; preserve the fixture, first-run traces and candidate edits.

- [x] Build and hash a stock binary, then run unmodified M/8 and one representative passing/small-part control on real Connect with the existing gate, matched inputs and fresh processes. Preserve raw data and outcomes; do not silently substitute older traces or unit tests. If timing is ambiguous, run a bounded trace-only comparison with no barrier or changes to scheduling. Record instrumented versus stock provenance.
- [x] Determine whether stock can satisfy the required order under the existing contract and test timing. Separate late client arrival and transport buffering from bypass of a ready delivery. If a timing-independent fix requires new semantics, document the exact product decision and two concrete behavior choices with tradeoffs. Do not weaken criteria or mark a diagnostic as a pass.
- [x] Write `RESULT-NEXT-LIVE-F-STOCK-REPRODUCTION.md` and update these checkmarks. Use E: scratch and clean task-owned Rust caches immediately after every build, preserving hashed binaries outside the target. No pushes or Linux slot.

Execution completed 2026-12-16 in clean worktree `E:/yami-side-work/next-live-f-stock-cause-clean` at the exact pin. Fresh stock M/8 reproduced exit 1; fresh M/64 KiB control passed exit 0. Evidence and preserved binary are under `E:/yami-side-work/next-live-f-stock-reproduction-20261216/evidence`. The Rust target was removed immediately after the release build.
