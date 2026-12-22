# Live F stock recovery — source/evidence result

Status: complete for the reserved source-only slot. No production source, stock
harness, build, router launch, stock workload, Linux access, remote write, commit,
or push was performed.

## Revision and evidence

The candidate is pinned at `15a84c4575d875689d16c29ed36b3d418559350b` for this
review. Existing dirty work was preserved, including
`crates/yami-router/src/next_connect/connection.rs`; no overlapping file was
edited.

The relevant evidence is:

- `RESULT-NEXT-LIVE-F-CAUSAL.md`: in the Windows M/8 trace, final-part selection
  and response handoff precede router receipt of Publish. The publication is
  therefore late relative to an already-selected result, not an observed
  overtake of a ready Delivery at a later writer boundary.
- `RESULT-NEXT-LIVE-F-BARRIER-DESIGN.md`: the stock client receive pause is only
  an application-consumption barrier. A deterministic ordering experiment needs
  a diagnostic-only server handoff hold before final selection.
- `RESULT-NEXT-LIVE-F-FIXTURE-VERIFY.md`: the diagnostic hold succeeds for the
  positive same-Connect publication case and remains held through client
  cancellation in the no-publication control. This is controlled interleaving,
  not stock release evidence.

## Reconciliation and decision

| Category | Interpretation | Stock action |
|---|---|---|
| Controlled interleaving | Test-only handoff hold keeps final `ResultPart` from selection until the real same-Connect publication is accepted; positive/negative fixture controls behave as intended. | Keep outside the stock listener, artifact, gate, and historical results. |
| Late publication | In the causal M/8 trace, final selection/handoff occurred before Publish receipt. The publication could not affect that already-selected result. | No production ordering fix is justified. |
| Observed overtake failure | The gate observes `last` before `Delivery`, but current semantics do not guarantee that a publication sent after part 0 preempts a result already selected for handoff. | Preserve the FAIL and gate wording; do not relabel it as a server defect or pass. |

The existing router source has separate idle transfer-timeout behavior and a
focused cancellation control. Those do not prove server timeout/abort
independently: the timeout test waits for the idle deadline, while the fixture's
negative control explicitly cancels the connection. No stock implementation
change is defensible from the available evidence.

## Falsifiable next experiment

If a follow-up slot is approved, use a diagnostic-only RouterLink build and
client with the server-side handoff hold described in the barrier-design report.
Run the M/8 target plus one retained comparable control, with causal marks for:

`final-ready -> barrier-entered -> Publish-received -> Delivery-enqueued ->
release -> final-selected -> final-handoff`,

and client observations keyed by Connect generation, request ID, part index and
payload hash. Require a positive run to observe Delivery before final ResultPart
and a negative run to fail closed without final handoff when release is withheld
past the bounded barrier timeout. Separately, hold an upload/read operation
without sending Cancel and verify that the server emits `TransferTimeout`, then
verify no commit/read effect. This last control distinguishes server idle abort
from the already-proven client cancellation path. A missing causal mark,
unexpected generation, premature handoff, or post-timeout effect falsifies the
experiment; none changes the stock gate.

## Validation and remaining work

Source inspection confirmed the existing timeout, cancellation, result ordering,
and multipart consistency tests referenced above. The only local validation run
for this assignment is `git diff --check`; no heavy build or stock workload was
started because build slots were reserved. A future build must use the assigned
slot and clean task-owned Rust caches afterward. Any future Linux execution must
use `vmssh` exclusively and must not perform remote writes.
