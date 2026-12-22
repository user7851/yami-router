# Router Next security negative-test matrix subplan

## Scope and exact revision

Executed from the isolated worktree at commit `1cacc10e1433739e3de3461223c3e6c4492ea4a3` (Windows, 2026-12-22). No source files were changed. This is a test inventory and execution report only; it does **not** claim full E4 coverage.

## Existing strongest cases located

- `crates/router-connector/src/lib.rs`: malformed/plaintext or ambiguous endpoint; invalid token; missing server token; wrong hostname/untrusted certificate; provider failure redaction; cancellation/timeout; trusted TLS plus auth metadata.
- `crates/router-transport/src/tests/diagnostic_tests.rs`: authenticated-session admission rejection, malformed frame, close, and secret-safe diagnostics.
- `crates/router-transport/src/tests/route_dispatch_tests.rs`: unverified, revoked, and cross-session scope refusal.
- `crates/router-transport/src/tests/transfer_grant_tests/result_rpc_tests.rs`: exact-connect revocation leaves replacement/grant live.
- `crates/router-python/src/routed/startup_tests.rs`: TLS endpoint/name/configuration admission and close-on-startup failure (positive/cleanup focused).
- `python/tests/test_startup_config.py`: invalid remote credential rejected without disclosing the value.
- `python/tests/test_native_smoke.py`: invalid endpoint/payload and close-after-failure/closed-instance behavior.

## Executed commands and results

1. `cargo test -p router-connector --lib` — **10 passed, 0 failed, 0 ignored**. This is the strongest directly relevant TLS/auth negative set, including bad token, missing token, unauthorized TLS peer (wrong hostname/untrusted cert), malformed endpoint, provider failure, and close/cancel timeout behavior.
2. `cargo test -p router-transport` — **120 passed, 0 failed, 0 ignored**; doc-tests **0 passed, 0 failed**. Includes malformed-frame, admission rejection, unauthorized/unverified/revoked/cross-session refusal, and close/revocation cases.
3. `cargo test -p router-transport revoked` — **1 passed, 119 filtered out**: `route_dispatch_refuses_unverified_revoked_and_cross_session_scopes`.
4. `cargo test -p router-transport revoking_exact_connect` — **1 passed, 119 filtered out**: `revoking_exact_connect_leaves_replacement_and_its_grant_live`.
5. `cargo test -p router-transport authenticated_session_reports` — **1 passed, 119 filtered out**: `authenticated_session_reports_admission_frame_rejection_and_close_without_secrets`.
6. `cargo test -p router-python` (also attempted as `cargo test -p router-python --lib`) — build completed, but test process exited **0xc0000135 / STATUS_DLL_NOT_FOUND** before reporting tests. **Not a pass; no count available.**
7. An attempted multi-filter command using three positional test filters was rejected by Cargo (`unexpected argument ...`), so it ran **0 tests** and was not counted as coverage.

## Matrix / gaps

| Case | Existing test evidence | Result | Gap |
|---|---|---:|---|
| Bad bearer credential | connector invalid-token; missing-token classification | pass | No separate matrix entry for every credential encoding variant. |
| Provider/credential resolution failure | connector provider-failure redaction | pass | No external credential-store integration case. |
| Unauthorized peer / TLS identity | wrong hostname and untrusted certificate | pass | No client-certificate/mTLS peer-auth case located. |
| Malformed auth/input | malformed endpoint and invalid token; startup config invalid credential | pass | No malformed raw authorization-header wire fuzz matrix located. |
| Malformed protocol frame | transport diagnostic and in-process malformed-envelope tests | pass | No broad fuzz/property test located. |
| Revocation | revoked/cross-session dispatch; exact connect revocation | pass | No TLS certificate revocation/CRL/OCSP test located; runtime revocation is in-process. |
| Close/lifecycle | authenticated diagnostic close; connector cancellation; transport close tests | pass | Python native test binary blocked by missing DLL on this Windows run. |
| Secret non-disclosure | diagnostic secret-safe test; connector redaction tests | pass | No dedicated end-to-end log sink/redaction audit found. |

## Skips / missing coverage

- Python native tests were **not executed successfully** because the generated extension test process failed with Windows `STATUS_DLL_NOT_FOUND` (`0xc0000135`); this is an environment/runtime blocker, not a passing result.
- TLS tests found are server-certificate trust/name checks, not mutual TLS client authentication.
- No certificate revocation (CRL/OCSP), expired certificate, not-yet-valid certificate, or protocol-version/cipher downgrade negative test was located in the existing test tree.
- No dedicated malformed `Authorization` metadata wire-level test or fuzzing/property-based security suite was located.
- No full E4 claim is made.
