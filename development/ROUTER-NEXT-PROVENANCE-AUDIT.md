# Router Next release provenance audit

**Audit basis:** repository state observed 2026-12-22. This is an audit of provenance, not a release sign-off. No tests or builds were run for this audit.

## Exact current repository identity

- Branch: `integration/python-native-main`.
- Exact current `HEAD`: `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4` — `Document clean Router Next candidate preparation`.
- Its parent is `dd5daf1d22ed5eb12422e35b53d4298c6846767e` (`docs: record source contract implementation gaps`). The immediately preceding commits include `b171a0bdaa963c86f6dcbe92ca49402216ae51d1` (Linux checkpoint outcome) and `1cacc10e1433739e3de3461223c3e6c4492ea4a3` (routed Windows wheel smoke).
- The worktree is dirty, with pre-existing user modifications and untracked content. `HEAD` is an exact commit identity, **not** a clean/frozen release candidate. Preserve the dirty worktree; do not treat its working-tree state as part of this commit SHA.

## Provenance inconsistencies in committed evidence

1. **Release bundle identity is stale.** `development/ROUTER-NEXT-RELEASE-BUNDLE.md` names `7aa8214a0b3dcd441d370008f6c010564f175ff3` as its observed HEAD. That commit is now several commits behind exact current HEAD `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4`. The bundle’s historical checkpoint caveats and “not a release sign-off” status remain relevant, but its identity row cannot describe current HEAD.
2. **Candidate-preparation snapshot is also stale.** `development/ROUTER-NEXT-CANDIDATE-PREPARATION.md` identifies `1cacc10e1433739e3de3461223c3e6c4492ea4a3` as the inspected HEAD/baseline. It was accurate for that inspection, but subsequent commits exist; do not use it as current HEAD.
3. **Routed Windows smoke is explicitly cross-SHA.** `development/ROUTER-NEXT-ROUTED-WINDOWS-SUBPLAN.md` reports test-checkout SHA `7aa8214a0b3dcd441d370008f6c010564f175ff3`, while the installed wheel was built at `fdc934663a12f60547087cc156cf6506918be651`, artifact SHA-256 `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB`. Its single passing lifecycle test is therefore not proof that the tested implementation came from the checkout SHA, much less current HEAD. The narrow result remains useful historical evidence only.
4. **Other wheel evidence is unbound or blocked.** The release bundle records a Windows follow-up wheel with no implementation SHA or checksum and limited tests; it is not established as a current-HEAD artifact. The Linux checkpoint at `036dbf9e5ed3483a6e2462e521361b15cfea6d60` could not build because required tooling was unavailable; there was no Linux wheel/test result.
5. **Peer and source/branch evidence does not establish current-SHA gates.** C-06 peer evidence lacks exact implementation/run SHA and does not observe the required dispatch/reconnect boundary. Source-routing and branch-slice notes do not bind their reported local tests to an exact run SHA; their described implementation/contract gaps remain open or blocked. E0/E6 inventories cite older baselines and are not aggregate evidence for current HEAD.

Historical evidence means a result tied to a different SHA, an unspecified SHA, or a different implementation artifact than the claimed run. It must retain its original scope and must not be combined with results from other revisions into a synthetic current pass. Artifact SHA-256 identifies bytes, not their source commit; record both and the build command.

## Same-SHA rerun list

First select and freeze an intended candidate commit without altering the current dirty worktree. The exact current HEAD above is an audit observation, not an approval to use it. Create a separate clean checkout/worktree at the chosen SHA, verify exact `HEAD` and clean status, and record any approved external inputs separately. For **each** item below, record candidate SHA, implementation SHA, run/check-out SHA, platform/toolchain, exact command, exit/result, raw-log path and SHA-256, artifact identity/checksum, and scope/limitations. Candidate-dependent results must use that one frozen SHA.

1. **Identity and inputs:** verify clean candidate status; record lockfiles, generated bindings/fixtures and their revisions/checksums; record toolchain versions and reproducible build inputs.
2. **Windows Python wheel/API:** build a fresh wheel from candidate; hash it; install into a clean isolated environment; verify isolated native import; run the required Python/native/lifecycle suite, scripted and routed smokes, and applicable Rust checks. Retain skips/failures and raw logs. Do not reuse either historical wheel as candidate evidence.
3. **Linux Python wheel and lifecycle:** provision the required approved Python/pip/maturin/test environment; build/hash/install/import from candidate; run required UDS, process cleanup, rollback, Python and lifecycle gates. The prior blocked Linux attempt must not be reported as coverage.
4. **C-06 independent peer/no-replay:** resolve the observable dispatch boundary/test-seam gap first; then run deterministic disconnect/reconnect/no-replay and side-effect-count scenarios against the candidate with an independent peer. Bind the peer and implementation artifacts to the candidate and retain logs.
5. **Source-event route/public delivery:** after explicit mapping, authorization and owner-boundary decisions, exercise configured target dispatch/public exposure, ACK, deduplication, gaps, overload, retry and crash-boundary cases on candidate.
6. **Branch-group dispatch:** after a versioned normative wire lifecycle contract exists, exercise dispatch correlation, acceptance/rejection, terminal outcomes, cancellation/retry and failure/round-trip behavior on candidate. This is decision-blocked until then; do not invent semantics in a test rerun.
7. **Remaining conformance/security/lifecycle matrix:** map mandatory E0/E6 and A–I cases to exact observable, fixture, platform and peer role; execute applicable Rust/Python/Node interop, TLS/security/secret-canary, diagnostics, limits and lifecycle cases on candidate on both OSes. Explicitly record exclusions and unresolved normative gaps.
8. **Release gates:** run defined performance criteria on both platforms, aggregate CI and rollback checks on the same candidate; retain raw logs and checksums, reconcile every mandatory matrix row, and obtain named-owner sign-off. Until then E0/E6/release remain open or blocked, not passed.

## Conclusion

The committed evidence establishes only its recorded historical scopes. It does not establish a clean release candidate or a same-SHA cross-platform pass at `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4`. This audit changes no existing plan or evidence document and makes no product or release-readiness claim.
