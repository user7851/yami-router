# Live F stock cause — Windows targeted result

Status: complete. The stock M/8 observation remains a gate failure, and no
production or harness correction is justified by the matched causal evidence.

## Provenance and isolation

- Requested pin: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Clean detached worktree: `E:/yami-side-work/next-live-f-stock-cause-clean`.
- The candidate worktree was dirty; its unrelated edits were not changed.
- Windows-only execution; no Linux slot, push, commit, or remote write.
- Task-owned scratch: `E:/yami-side-work/next-live-f-stock-cause-scratch`.

## Existing matched stock/causal evidence

The retained Windows M/8 trace (`RESULT-NEXT-LIVE-F-CAUSAL.md`) records, on the
server monotonic clock:

| Boundary | ns from diagnostic start |
|---|---:|
| final part selected | 2,512,845,100 |
| final part handed to `Responses` | 2,512,858,700 |
| Publish received | 2,548,795,700 |
| Delivery enqueue complete | 2,548,974,400 |
| Delivery selected | 2,548,982,700 |

Thus the final result was selected and handed off about 35.9 ms before Publish
was received. The client-side stock observation (`final ResultPart` before
same-Connect `Delivery`) remains FAIL, while held-snapshot and fresh-after-
snapshot hashes matched. The retained L/8 control has the same late-publication
shape, and the selector controls cover ready-queue schedules where Delivery
does or does not precede the final part. This does not show a ready Delivery
being bypassed by a later scheduler decision.

## Focused stock regression

Command, run from the clean pinned worktree:

```powershell
$env:CARGO_TARGET_DIR = 'E:\yami-side-work\next-live-f-stock-cause-scratch\target'
$env:TEMP = 'E:\yami-side-work\next-live-f-stock-cause-scratch\temp'
$env:TMP = 'E:\yami-side-work\next-live-f-stock-cause-scratch\tmp'
cargo test --locked -p yami-router next_connect -- --nocapture
```

Windows Cargo/Rust completed successfully. Result: **15 passed, 0 failed** in
the focused `next_connect` group, including the scheduler fairness test
(`full_small_queue_gives_ready_responses_a_turn`), multipart read/write
consistency, frame limits, queue admission, cancellation, and idle-timeout
coverage. The second binary had 0 tests and also passed. The task-owned target,
temp, and tmp directories were removed immediately in a `finally` cleanup;
the recorded cleanup marker was `CACHE_CLEANUP_TARGET=removed`.

## Decision

No isolated scheduler correction was made. The stock `next_outbound` policy
already gives ready small responses a turn and the focused fairness/regression
tests pass. In the failing matched run, publication was not ready at the
server's final-part selection boundary, so changing scheduler fairness would
not causally alter that run. A forced server hold would change the observation
and is diagnostic-only; it cannot be used to pass the unchanged stock gate.

Historical failures, gate wording, timeout, queue limits, and production source
remain unchanged. The precise remaining constraint is that the existing stock
client barrier observes transport/application frame order, while the failing
publication arrives after final selection. A product-level ordering guarantee
would require an explicit semantic decision and a new controlled experiment;
it is not a justified isolated stock fix from this evidence.
