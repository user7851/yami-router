# RouterLink Next residual E0/E6 executable gate

**Result: partial Rust workspace regression; E0 and E6 remain open.** This report records actual focused execution at the requested source revision. It is not an aggregate conformance, wheel, peer, or release pass.

## Identity and environment

- Source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3` (detached worktree).
- Platform: Windows, x86_64 (PowerShell; Windows-native test executables).
- Rust toolchain: installed stable toolchain as selected by the checkout; commands below used Cargo's locked workspace resolution. Exact `rustc`/Cargo versions were not captured during this run.
- Isolation: ran in a separate OpenCode worktree, leaving the primary dirty worktree untouched.

## Commands and results

1. `cargo test --workspace --locked` — **failed**. Build completed. `router-core` ran 86 tests: 85 passed, 1 failed: `outcome::tests::shared_semantic_fixtures_validate_outcomes_and_retry_policy`, assertion at `crates/router-core/src/outcome.rs:439` observed 6 where 5 was expected. `router-python` test executable later exited with Windows `STATUS_DLL_NOT_FOUND` (`0xc0000135`); no Python test result can be claimed. The workspace command therefore did not pass.
2. `cargo fmt --all -- --check` — **failed** on formatting in `crates/router-transport/src/tests/root_tests.rs:246`; rustfmt requested multiline formatting for the `assert_eq!` call. No files were modified to apply formatting.
3. `cargo clippy --workspace --locked --all-targets -- -D warnings` — **passed**, exit 0, completed in 2m24s.
4. `cargo test --workspace --locked --exclude router-core` — **failed / partial**. `router-config`: 28 passed; `router-connector`: 10 passed; `router-json-schema`: 20 passed, 1 ignored (requires `ROUTER_JSON_SCHEMA_ES6_CORPUS`); `router-protocol`: 3 passed. Execution then reached `router-python` and failed with `STATUS_DLL_NOT_FOUND` (`0xc0000135`), so remaining excluded-workspace packages did not receive a complete test result.

## Gate interpretation and blockers

This is a meaningful Windows Rust workspace-focused matrix at the exact SHA, with one clear semantic-fixture failure, one formatting failure, Clippy success, and a native Python test-runtime DLL blocker. It does **not** establish the full Rust workspace test gate, the Python installed-wheel suite, independent peer interoperability, Linux/UDS behavior, or E0/E6 conformance/release sign-off. The ignored ES6 corpus test is explicitly unrun. Do not infer a pass from the targeted passing package counts.

Next actions: investigate the fixture-count discrepancy and formatting at this SHA; repair/provision the Windows DLL environment for `router-python`; rerun the full locked workspace suite and fmt. Separately execute the installed-wheel/Python and Linux/peer gates on a clean nominated candidate before any aggregate E0/E6 claim.

## Progress

- 2026-12-22: ran the commands above at the exact requested SHA in an isolated worktree; recorded observed outcomes without modifying product code.
