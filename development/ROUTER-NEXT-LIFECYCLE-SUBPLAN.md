# RouterLink Next lifecycle / operations subplan

**Scope:** E4/E5 operational lifecycle assessment, with one bounded Python-facade lifecycle improvement. This is an engineering slice, not a release sign-off.

## Baseline and boundaries

- Checkout observed on `integration/python-native-main`, HEAD `49fa3b3` (`Record RouterLink Next handoff and outstanding Windows build`). The tree was not clean: user changes exist in the status document, Linux VM guide, ideas, migration plan, `opencode.jsonc`, reports, and diagnostic directory. None of those were edited.
- The migration plan and status/VM docs, reports, config, ideas and diagnostic directory are explicitly out of scope. Runtime/data-plane work and the likely E2/E3 implementation files (`crates/router-python/src/routed.rs`, `crates/router-python/src/lib.rs`, transport/runtime crates) were not modified.
- Evidence below describes source-level seams on this checkout only. Older evidence from a different SHA is not treated as current proof; E0 and all release claims remain open.

## E4 gap assessment: process, security, operations

| Area | Evidence in tree | Remaining gap / decision |
| --- | --- | --- |
| Startup and rollback | `RouterInstance.connect` serializes startup with a transition guard; `create_session` uses a deadline and rolls back a partial session/process. Routed startup has bounded parallel connection attempts and joins opened sessions in `routed.rs`. | Existing tests are targeted Windows/native smoke and Rust startup tests, not a complete failure matrix on one SHA. Prove process cleanup for every Linux partial-Ready race and Windows close during handshake/call; do not broaden this slice into E2/runtime changes. |
| Close and cancellation | `RouterInstance.close` records a shared completion receiver so concurrent callers can await one cleanup; routed supervisor stops admission and bounds owner shutdown. | Need races for close vs handshake, dispatch, transfer, and simultaneous close; verify no stranded waiters and process-tree cleanup on Linux plus applicable Windows bindings. |
| TLS/credential boundary | Remote connector verifies TLS before the credential provider supplies a token; authenticated transport marks authorization sensitive. Python config keeps a host-resolved token separate from the typed config snapshot. | Wrong-token, rotation/revocation, endpoint-name and old-generation drain coverage must be rerun on a pinned SHA. Secret-canary checks across errors/logging remain needed. |
| Diagnostics | `crates/router-python/src/diagnostics.rs` drains bounded events through `safe_projection`, with loss counters; native startup accepts opt-in capacity. | Verify payload/credential canaries and rate/overflow semantics through the supported package, not only Rust unit coverage. No diagnostic changes are made here. |
| Operator distinction | Native/Python readiness and bounded startup errors exist. | Current Python facade exposes no context-manager lifecycle for `RoutedRouter`, unlike `RouterInstance`; manual `try/finally` is required and startup errors can escape without a user-level deterministic close. This is the selected cohesive improvement. |

**E4 status:** not closed. Source evidence is not cross-platform gate evidence. E4 still requires Linux and Windows applicable H/I scenarios, cleanup on startup failure, and safe diagnostics verification.

## E5 gap assessment: migration and rollback

- `RoutedRouter` is opt-in by construction today, but there is no package-level explicit profile selector that binds a host's configured profile to a legacy/Next implementation. Presence of this native package must not be interpreted as authorization to cut over.
- No dual-run parity/migration table or rollback rehearsal is evidenced in the Python facade/tests. In particular, dispatched calls must never be replayed on fallback; a host must classify potentially executed work as unknown and own reconciliation.
- Decision: do not introduce a selector in this slice. There is no legacy implementation contract in the active package to select safely, and adding a decorative selector would imply unsupported rollback semantics. Keep constructors explicitly named and preserve default behavior. E5 remains open pending host-owned selector design, migration inventory, and side-effect-count/rollback tests.

## Implemented change and verification

`python/router_native/__init__.py`: add async context-manager support to `RoutedRouter`, mirroring the existing `RouterInstance` convenience contract. Entry invokes the existing `connect`; failed or cancelled entry attempts `close` before re-raising; normal and exceptional body exit closes the native owner. This is a facade-only lifecycle change and does not alter runtime/data semantics.

`python/tests/test_native_smoke.py`: add a focused startup-failure test that enters an unavailable routed endpoint context, expects startup failure, then calls close again to exercise safe idempotent cleanup. Tokens are dummy values and are never asserted/logged.

Smallest verification attempted: `python -m pytest python/tests/test_native_smoke.py -k routed_router_context_manager_closes_on_startup_failure` failed collection because `router_native` was not on `sys.path`. Repeating with `$env:PYTHONPATH='python'` resolved that, but collection then failed because the native extension `router_native._router_native` is not present in this checkout. The test therefore did not execute; native build/install is required before claiming runtime evidence. This covers only the local facade contract and does not close E4/E5.

## Progress / evidence record

- Changed paths: `python/router_native/__init__.py`, `python/tests/test_native_smoke.py`, this subplan.
- Excluded files and user changes were left untouched.
- Verification: blocked at collection by missing built native extension (see exact commands above).
- Commit: `a379c4a` (`Add routed router async context lifecycle`).
- No base-profile, E4, E5, E6, or release-readiness claim is made.
