# RouterLink Next E4 shutdown subplan

## Scope and seam

Bounded Rust transport close/drain coverage only. The exact seam is
`crates/router-transport/src/route_owner/updates.rs`, where `UpdateSink::finish`
publishes an out-of-band end reason and `RouteUpdates::recv` must first yield
the queued prefix before returning that reason. Existing coverage tested byte
budget overflow but did not cover finishing with the queue occupied or repeated
reads after drain.

Added `finish_preserves_queued_prefix_before_stable_end_reason`: with a
capacity-one queue, it publishes one update, finishes with `Closed` before the
consumer reads, then verifies the update is delivered first and `Closed` is
returned on subsequent reads. This is deterministic and exercises the relevant
queue/end ordering directly without timing or thread scheduling.

## Verification

Focused command:

```text
cargo test -p router-transport finish_preserves_queued_prefix_before_stable_end_reason
```

Result: passed (1 test; 119 filtered out). No broad test suite was run. No
blocker found for this focused case; this does not establish cross-platform or
full owner-shutdown coverage.

## Boundaries

Only `crates/router-transport/src/route_owner/updates.rs` and this subplan are
owned changes. Existing user changes and unrelated Python, runtime, fixture,
transfer/source-event, migration, status, ideas, VM, report, config, and
diagnostics files were left untouched.
