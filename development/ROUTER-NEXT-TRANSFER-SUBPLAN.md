# RouterLink Next transfer/data-delivery subplan

**Status:** in progress; this is a bounded Rust result-read slice, not E3 or public API completion.

## Findings

- `router-transfer` implements scoped admission, bounded storage, digest validation, receipt state and leased completed-data reads.
- `router-transport` provides opt-in `transfer-result/1.0` grant issuance, an authenticated per-Connect result RPC, and `read_transfer_result`. Reads are authorized against the exact owner, runtime, invocation, Connect/Ready scope and lease; completed bytes are available only after the receipt exchange completes cleanly.
- The supported Python binding (`crates/router-python` and `python/router_native`) does not configure transfer grants, expose transfer metadata/read handles, or project `OperationEvent.data` transfer references. `RouterInstance` is a single-session API. Thus the existing Rust capability is not yet a Python/public transfer API.
- Existing Rust tests exercise result completion, scope checks, receipt failure and revocation. They do not establish deployment peer ordering, module-side grant consumption, or Python delivery.

## Scope and decisions

This slice adds a focused host-side regression assertion for offset reads from completed results, including rejection of an offset beyond the result. It does not change IDL or public API. No IDL changes are needed for this local read seam; exposing transfers in Python would require a separately designed API and is out of scope here.

Decision: preserve the existing `read_transfer_result` semantics. The scoped admission implementation already copies at most its configured chunk size and returns the actual count; the transfer's negotiated open chunk limit applies to incoming result chunks, not a new host read API contract. The test therefore verifies the returned suffix length and bytes rather than incorrectly treating the peer's open chunk limit as a host-side output buffer bound.

## Progress

- Added a regression assertion in `crates/router-transport/src/tests/transfer_grant_tests/result_rpc_tests.rs` that reads from offset 1 into a larger buffer and verifies the returned bytes/count, then checks that an out-of-range offset returns typed `InvalidOffset`.
- No production behavior changed: inspection and the first test run confirmed that completed reads already use the admission manager's configured chunk bound and safely report the count. The initial assertion incorrectly assumed the peer's `Open.chunk_limit` bounds reads; corrected it to test the actual contract.
- Python/public API integration remains unimplemented; no end-to-end transfer delivery claim is made.

## Verification

- `cargo test -p router-transport transfer_grant_tests::result_rpc_tests::complete_checked_receipt_retains_exact_scope_through_success` — passed (1 passed, 117 filtered out).
- `cargo fmt --all -- --check` — passed.
- The initially overstrict read-bound assertion failed (observed count 3 for the three remaining result bytes); it was corrected to the existing count/offset contract above.

## Blockers / remaining work

1. Python needs an explicit bounded data/transfer result abstraction, constructor/startup opt-in and delivery semantics; `OperationEvent.data` currently rejects transfer references. Do not expose grant IDs alone as successful transfer delivery.
2. Module-side grant consumption and cross-stream readiness/order are absent from this host slice. Deployment interoperability and applicable F/G conformance remain necessary.
3. No Python or IDL change was made; no migration/status/ideas/VM/report/config/diagnostics docs or other subplans were edited.

## Commit record

Commit: pending. Only the new subplan and its focused Rust test change are intended for this commit. Existing unrelated user changes are to remain untouched.
