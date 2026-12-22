# RouterLink Next E0 — capability matrix and baseline

**Status:** E0 is not passed. This inventory is not a release sign-off.

## Baseline

Observed 2026-12-22: branch `integration/python-native-main`, HEAD `58c48bffa593823435d49798a28d610d2a8da827`, reported `origin/main` relation `ahead 217, behind 51`. The worktree is modified. Do not treat historical evidence from other SHAs as a current pass. No tests/builds were run for this document.

## Capability matrix

| Area | Wire / Rust evidence | Python / integration evidence | Status and next evidence | Owner |
| --- | --- | --- | --- | --- |
| Handshake, descriptor, generation | IDL/spec and Ready seams exist | Historical peer/smoke results only | Open: rerun identity, version, descriptor and capability rejection at one candidate SHA | Transport |
| Invocation, cancellation, deadline, no replay | Route dispatch and timing seams; 12 focused tests on `fd1c12a` | Public root/query/cancel evidence incomplete | Open: deterministic pre/post dispatch, race, grace, disconnect and no-replay through public API | Execution |
| Routes and authorization | Admission and causal-context seams | Routed API exists; broad conformance is historical | Open: permitted/denied/wrong-generation/forged context and side-effect count | Execution |
| Child runtimes and `all`/`any` | Runtime primitives exist; Connect wiring remains open per handoff | Public handles not demonstrated | Blocker: integrate and exercise lifecycle, parent cascade, quotas and partial outcomes | Execution |
| Source events | Bounded acceptance/dedup/order seams; `58c48bf` has focused tests | Public routing/processing receipt evidence open | Open: ACK boundary, digest mismatch, overload, gap, reconnect and public delivery | Data/event |
| Inline data and transfer | Rust-local inline and Transfer seams; prior-SHA tests | Media/transfer delivery through Python incomplete | Blocker: end-to-end G-01–G-06 and independent peer interoperability | Data/event |
| Startup, TLS, shutdown, diagnostics | Config/process/connector seams; evidence spans SHAs | Lifecycle context-manager test blocked by missing `router_native._router_native` | Open: reproducible wheel and H/I scenarios on Windows/Linux at candidate SHA | Lifecycle |
| Python/Node peers and packaging | IDL/fixtures exist | Historical wheel and peer checks only | Open: common mandatory fixtures, clean installed artifact and checksums at same SHA | Release |
| Full base profile/performance/rollback | No aggregate one-SHA evidence bundle | No aggregate one-SHA evidence bundle | E0 blocker: nominate clean candidate, rerun mandatory matrix, performance and rollback | Migration/release |

## Evidence ledger

- `58c48bffa593823435d49798a28d610d2a8da827`: baseline observation only; no verification run here.
- `fd1c12a`: focused `route_dispatch_` result (12 passed), historical relative to baseline.
- `58c48bf`: source-event focused tests and formatting reported by its subplan; this does not close E3.
- `a379c4a`: lifecycle test did not execute because native extension was unavailable.
- Handoff results on other SHAs remain historical and cannot be combined into one current pass.

## E0 decision and blockers

E0 remains open: no clean candidate baseline, worktree changes must be preserved, evidence spans different SHAs/platforms, and the lifecycle native extension is not currently reproducible. Child/branch wiring, transfer delivery, public source-event routing, full peer conformance, dual-run/rollback, and performance evidence remain open.

Next checkpoint: select a candidate SHA without overwriting user work, create a reproducible native package, and record exact commands, environment, artifact checksums and raw logs for the mandatory applicable matrix. Until then: **RouterLink Next is in transition; base profile and release are not declared ready.**

## Progress

- 2026-12-22: baseline and evidence distinctions recorded; no code/tests changed.
