# RouterLink Next runtime/invocation subplan

**Status:** focused implementation slice; this is not a base-profile or release sign-off.

## Scope and baseline

Target is E2 (migration plan §3): the host-to-exact-module-generation invocation spine. Baseline inspected on branch `integration/python-native-main`, HEAD `49fa3b3` (`Record RouterLink Next handoff and outstanding Windows build`). The working tree also contains user-owned changes in the status/ideas docs, Linux VM doc, migration plan, `VMSSH_GUIDE.md`, `opencode.jsonc`, reports, and `windows-focused-diagnostic-20261216/`. These files are out of scope and must remain untouched.

Relevant existing seams: `crates/router-transport/src/route_dispatch.rs` binds authenticated routed calls to a pinned parent execution, validates target admission, deduplicates request IDs without eviction, and waits for exact target terminal state. `crates/router-transport/src/invocation_timer.rs` owns target lifecycle deadline/grace handling. The Rust runtime has focused lifecycle and branch tests; transport routed-dispatch tests already exercise cancellation races. The platform migration plan calls out unified runtime/invocation correlation, no replay after dispatch, terminal single-winner, and permit cleanup as E2 requirements.

## Decisions and bounded work

- Keep this slice within routed invocation runtime/transport integration; do not change protocol IDL, public Python API, or broad outcome semantics. Existing tests demonstrate these semantics are already represented and changing them would widen compatibility risk without evidence of necessity.
- Preserve the exact dispatch boundary: before target enqueue cancellation is `Cancelled / NotStarted`; after enqueue cancellation is a request, and absence of target terminal by grace expiry is `Unknown / PossiblyStarted`. A valid terminal received first remains authoritative.
- Keep parent deadline bounded by dispatcher timeout and use the existing exact invocation ID for cancellation/terminal lookup. Reconnect must not replay a dispatched request.
- Implementation progress: the owner and dispatcher already preserve admitted work after source-session retirement. Specifically, `RouteOwner::pump` drains all inflight dispatch futures after removing the source session (lines 480–482), while `RouteDispatcher` owns exact target terminal/grace resolution. This is a cohesive runtime/transport integration seam and requires no semantic or IDL change. Existing code already has the safe behavior; no speculative code change was justified.

## Verification and blockers

Smallest meaningful verification is the targeted `router-transport` routed-dispatch tests, with workspace compilation only if needed by the selected change. Avoid broad workspace, performance, or VM suites. Existing test coverage includes pre-enqueue cancel, exact post-enqueue cancel, cancellation grace to unknown, late terminal immutability, and disconnect/no replay. No release readiness claim follows from these tests.

Open blockers outside this slice include full child/branch runtime wiring, Python/public API path evidence, independent peer conformance, full cross-platform gates, and release performance evidence; see migration-plan E2–E6. Record exact implementation, test command/result, and final commit hash below before commit.

## Progress / evidence

- Baseline inspected; user modifications enumerated and excluded.
- Implementation: no runtime code changed; inspection established the needed drain behavior is already implemented at the owner/dispatcher boundary. Avoided a redundant implementation edit.
- Verification: `cargo test -p router-transport route_dispatch_ --lib` — passed, 12 passed, 0 failed (focused routed-invocation lifecycle, cancellation, and disconnect cases).
- Commit: `fd1c12a5e5e2d6f005f0509cccaf7d34d635f1ae` (`Document Router Next E2 invocation seam evidence`).
