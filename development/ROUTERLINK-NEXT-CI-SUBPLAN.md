# RouterLink v2: CI recovery

## Scope

Own Linux CI diagnosis and cross-platform source verification. This workstream owns workflow fixes, if justified; practical transfer scenarios and release packaging have separate owners.

- [x] Inspect failed Linux run `51101270787` (`6c240385542a8ffd1b3ba4d2e79f5e649e275209`). Public Actions run/job metadata confirms checkout SHA, failure at step 6 `Build and test standalone router`, and successful wheel setup; Python tests and smoke tests were skipped. `GET /actions/runs/51101270787/logs` returns 403 without auth, so the failing Rust command/output and root cause remain unavailable. This is not evidence of a router defect.
- [x] Compared `18af9cc` source with `6c24038`: the latter changes only README and implementation-plan docs; `.github/workflows` and runtime source are unchanged. Public check metadata shows Linux run `51098942081` and Windows run `51098941959` both green on exact SHA `18af9ccc586708bc95288cfb056ca182eaa7d9b9`; subsequent Windows run `51101270871` on `6c24038` also passed. No CI-only fix is justified absent failure logs.
- [ ] If a reproducible defect requires a fix, make the smallest correction and run focused checks. Consult the orchestrator before editing router or Python runtime paths owned by practical acceptance.
- [x] Current workflow inventory: Linux `.github/workflows/linux-ci.yml` and Windows `.github/workflows/windows-ci.yml` both install Python 3.14, build/install the wheel, build and test `yami-router` plus `router-protocol`, run the listed standalone Next Python tests, mocked publisher tests, and three installed-wheel smoke tests. Each allocates a task-specific Cargo target and cleans it in an always-run final step. Windows uses `windows-2025`/MSVC and Linux uses `ubuntu-24.04`.
- [ ] Exact-SHA preflight remains pending: after integration, obtain actual Linux and Windows Actions runs on the immutable integrated candidate and record run IDs, checked-out SHA, and conclusions. No dispatch/write was attempted; public push-triggered runs cannot exist for this local candidate until authorized integration/push.
- [ ] Follow-up: when logs are accessible, retrieve run `51101270787` output to identify the exact Rust failure; otherwise rerun Linux CI on the integrated candidate and treat that result as recovery evidence, not a historical root-cause explanation. Do not touch runtime paths based on current evidence.
- [ ] Commit this subplan-only update in isolated worktree; cherry-pick into local `main` without disturbing unrelated dirty docs; confirm inclusion and clean worktree; then remove branch/worktree.

Use read-only remote access for diagnosis. Staging, dispatch, remote pushes, tags and publishing require separate explicit authorization. Do not duplicate release builds; coordinate exact-candidate checks after integration. For Rust, use a task-owned target directory and remove it when done.
