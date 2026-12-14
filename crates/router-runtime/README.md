# router-runtime

This crate belongs to the [historical embedded profile](../../development/protocol/README.md), not the standalone Yami Router.

Volatile runtime/task registry with owner checks and branch-group accounting. Run its checks from the repository root using the shared workspace lockfile:

```sh
cargo metadata --format-version 1 --no-deps --locked
cargo test -p router-runtime --locked
cargo fmt -p router-runtime -- --check
cargo clippy -p router-runtime --all-targets --locked -- -D warnings
```

## Branch groups

1. For a running runtime, `admit_branch_group` takes a finite list of already admitted targets (module, pinned generation, operation, validated input). It checks unique branch IDs within the group and reserves bounded record space atomically. A group ID is scoped to its runtime; use the returned handle for callbacks. Handles are local to the originating registry and distinguish reuse of the same IDs after retention.
2. `dispatch_branch` claims one queued branch and charges its slot at the possible-send boundary. It returns `None` if no branch can be claimed now. Parallelism is limited by the group request and the configured per-runtime active budget. Call this immediately before submission to transport; if submission fails and the caller knows nothing was sent, report `Failed` / `NotStarted`. Payload size, fairness and per-module/router invocation admission are outside this registry.
3. `complete_branch` records the first valid terminal per branch, including its payload. `AllComplete` means every branch has a terminal, regardless of individual success. `AnySucceeded` latches the first valid success and returns cancellation requests for still-active branches; `AnyExhausted` means every branch is terminal and none succeeded. Use `poll_branch_group` for the outcome collection and `is_partial()` to detect outstanding results. Later outcomes can fill in a partial `any` result without replacing its winner. Branch completion does not infer task or runtime completion.
4. All times are elapsed durations on the registry caller's monotonic timeline. The effective branch deadline is the earlier of the group and branch deadlines. Poll immediately after a cancellation signal and schedule the returned `next_wakeup`: no timer thread runs in the crate. The registry observes due deadlines and grace when polled (also at other registry operations that prune); a dispatched branch can report a valid terminal during grace. A queued expiry or cancellation is known `NotStarted`. An unresolved dispatched branch holds its slot through grace and becomes `Unknown` / `PossiblyStarted` when grace elapses. Cancel intents can be polled repeatedly until terminal; delivery must tolerate repeats.
5. `cancel_branch_group` cancels one group. Runtime cancellation cascades to groups of affected runtimes, and runtime terminal transitions stop and cancel their remaining branch work. Shutdown settles unresolved branches using their dispatch knowledge. Groups are retained for the registry's terminal retention window after the last branch settles, then removed. A runtime with retained groups stays queryable until those groups expire. `BranchLimits` bounds stored groups (including retained groups) independently of active branch slots.

## Connect wiring still needed

Wiring branches and child runtimes into Connect is separate from workspace membership.

The Connect adapter must authenticate the initiator and resolve owner/causal scope, route and schema-admit the finite target list, derive the effective deadlines and parallelism from request and policy, and schedule dispatch under module/router limits. It must correlate actual sends and validated terminal frames with the returned branch handles, drive polls and deliver cancellation intents, and map the join decision and outcome snapshot to `BranchGroupResult` (`join_satisfied`, `partial`). The IDL and Connect service are unchanged; no wire replay or durable result mechanism is supplied by this crate.
