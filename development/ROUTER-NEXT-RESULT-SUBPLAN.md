# RouterLink Next Rust root result/handle subplan

**Status:** focused RouteOwner primitive/test slice; not an E2 or release sign-off.

## Inspection evidence

- `crates/router-transport/src/route_owner/roots.rs` owns a bounded `RuntimeRegistry` plus a `retired` index. `check_capacity` counts both live and retired roots against `capacity`; settled results remain queryable for one retention window and then report `ResultExpired` for one further window before `NotFound`.
- `RouteOwner::root_status` verifies the handle epoch and returns the registry state plus optional terminal outcome. `cancel_root` verifies that same epoch, requests stop for the exact runtime, awaits logical revocation while live, and is idempotent for retained roots.
- `RootHandle` is `Clone`; its documentation explicitly says dropping it does not cancel work. Execution is transferred to an owner task at acceptance. Existing root tests already cover retention/capacity and foreign-handle rejection/cancellation.

## Focused change

Added `cloned_root_handle_is_a_query_capability_not_a_lifetime_guard` in `crates/router-transport/src/tests/root_tests.rs`. It drops the original accepted handle, confirms the clone can still query the running root, cancels through that clone, checks the wire cancellation targets the same invocation, and verifies the retained terminal result remains queryable.

## Verification and limits

- Smallest targeted command: `cargo test -p router-transport cloned_root_handle_is_a_query_capability_not_a_lifetime_guard` passed (1 test). The initial version let a peer success race cancellation; the corrected test advances through the configured cancellation grace and checks the resulting `Unknown` state with `Cancelled` cause.
- This test exercises the Rust RouteOwner/runtime-handle seam only. It does not change source-event or transfer behavior, and it does not claim broader E2 completion.

## Commit record

- Commit: `1ec164d` (`test router root handle clone lifecycle`); only this subplan and the root test are owned by this slice.
