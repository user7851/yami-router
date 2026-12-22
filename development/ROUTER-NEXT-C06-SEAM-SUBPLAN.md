# Router Next C-06 seam subplan

## Candidate and scope

- Functional candidate: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`.
- Slice: inspect `RouterInstance`/Connect ownership and add a deterministic,
  test-only dispatch observation barrier for reconnect/no-replay evidence.
- No production reconnect behavior or public API is introduced.

## Finding

The applicable seam is already present in `RouteDispatcher::dispatch`: the
dispatcher owns request claims across reconnects, while the peer's received
`Invocation` is an observable boundary before the fixture injects a transport
failure. A replacement Connect can then be passed to the same dispatcher. The
existing result is `ResultExpired` for the old request ID, rather than a second
target invocation. `route_owner` also explicitly drains in-flight work without
replaying it.

## Implementation

The test `route_dispatch_target_disconnect_is_unknown_and_reconnect_does_not_replay`
now counts the old peer's invocation after a `next_request` receive barrier and
asserts exactly one observed invocation after the replacement Connect rejects
the old request ID. This makes the proof deterministic without timing sleeps,
hooks, counters, or altered normative behavior in production.

## Exact files owned

- `crates/router-transport/src/tests/route_dispatch_tests.rs`
- `development/ROUTER-NEXT-C06-SEAM-SUBPLAN.md`

## Test command/results

Command:

```text
cargo test -p router-transport --locked --offline route_dispatch_target_disconnect_is_unknown_and_reconnect_does_not_replay
```

Result: **passed** — 1 passed, 0 failed, 119 filtered out (0.23s; first
offline compile completed in 3m 18s).
