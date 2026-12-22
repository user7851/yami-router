# RouterLink Next E2 — branch groups / Connect integration slice

## Scope

Inspect the existing runtime branch-group API and Connect transport boundary, then identify the smallest executable integration seam. This slice excludes source events, transfer/root-result behavior, Python wheels, and protocol semantics not already specified.

## Findings

- `crates/router-runtime/src/branches.rs` already provides executable branch-group admission, bounded dispatch claims, completion, `All`/`AnySuccess` joins, cancellation intents, deadlines, snapshots, and retention. `RuntimeRegistry` owns this state and enforces the parent runtime owner/state.
- `crates/router-runtime/tests/branches.rs` exercises these behaviors, including per-runtime active limits, dispatch knowledge, cancellation grace, and stale handle rejection.
- Connect's outgoing command enum and sender path (`crates/router-transport/src/lib.rs`, `Command` mapping and `enqueue_body`) include `BranchGroupResult`, but that is only an outbound result/control frame. No branch-group dispatch request or correlated acceptance/completion response is present in the inspected transport API.
- No branch-group messages were found in the protocol `.proto` files. Consequently there is no defined wire identity/correlation mapping from `BranchRef` / `BranchGroupHandle` to a Connect invocation, nor a contract for delivery rejection, cancellation, or branch terminal outcomes.

## Decision and blocker

Do not add a transport adapter that guesses those semantics. The runtime-to-Connect execution path is blocked on a versioned protocol contract for branch dispatch, correlation, acceptance/pre-send failure, terminal outcome mapping, and cancellation. `BranchGroupResult` alone cannot safely close that gap. The smallest safe slice here is contract identification rather than a partially functional adapter; no runtime or transport code changes are justified without the missing contract.

## Implementation

No executable code changes. Existing registry APIs are the executable runtime seam; the required Connect contract is absent, so inventing an adapter would imply unsupported behavior.

## Verification

- `cargo test -p router-runtime --locked` — passed: 7 branch tests and 10 lifecycle tests.
- Inspected `crates/router-runtime/src/branches.rs`, `crates/router-runtime/tests/branches.rs`, `crates/router-transport/src/lib.rs`, and protocol `.proto` files.

## Next prerequisite

Specify and review the Connect branch-dispatch lifecycle contract, including stable branch/group correlation, dispatch acceptance versus known pre-send rejection, terminal outcome/execution-knowledge mapping, cancellation delivery/retry, and protocol-version behavior. Then implement the smallest adapter against that contract and add transport-level round-trip and failure-path tests.

## Blockers

No reviewed wire contract for branch dispatch/lifecycle. No safe semantic prerequisite can be added without deciding that contract.
