# RouterLink v2 local release sign-off result

Candidate base: committed local `main` `67287f8e216dd4291ef1cc8f7892e2b5f3d1444b`. This work is local only; no GitHub credentials, staging, dispatch, tags, publication, VM changes, or remote writes were used.

## Workflow preflight

`.github/workflows/release.yml` now has a `workflow_dispatch` trigger in addition to the existing `push` tag trigger. Both platform build jobs remain the exact production jobs: Ubuntu 24.04/Linux x86_64 and Windows 2025/x86_64 MSVC, including locked tests, wheel installation, archive/checksum verification, extraction, and smoke tests. The publisher has an explicit job-level condition requiring both `github.event_name == 'push'` and `github.ref` beginning `refs/tags/v`; manual runs and non-tag refs cannot publish. No dispatch was run.

An authorized operator must first merge this workflow change to the repository's default branch: GitHub only offers `workflow_dispatch` for a workflow file present on the default branch. For first rollout, do not dispatch a candidate SHA before that merge. Then check out the exact candidate commit SHA in the Actions UI/CLI and verify the run's `head_sha` equals the reviewed SHA and event is `workflow_dispatch`. Retain the run URL, event/ref/head SHA, successful Linux and Windows job logs, artifact names and downloaded artifact SHA-256 values, and evidence of archive member/checksum checks and all extracted-binary smoke steps. Do not treat a manual run as publication or Ubuntu compatibility evidence until the Ubuntu job actually passes on its hosted runner.

Structural review: the dispatch trigger is top-level and does not alter the existing tag filter; the publisher condition is independent of `needs` and evaluates false for `workflow_dispatch` irrespective of ref. No remote event behavior was exercised. An Actions workflow validator was not installed in the environment, so hosted-runner execution remains outstanding.

## Windows console evidence / remaining blocker

The candidate was based on `67287f8`, and the existing `development/IMPLEMENTATION-WINDOWS-CONSOLE-CHECK.md` contains a successful dedicated `CREATE_NEW_CONSOLE` / `WriteConsoleInputW` / `GenerateConsoleCtrlEvent` result for a different historical revision (`c77e636`), not this candidate. Searching the accessible task-owned temp area found no prior driver. No candidate-specific dedicated-console/ConPTY driver was run. Consequently there is no candidate-bound evidence here for Unicode input, a genuine Ctrl+C event, exit within 10 seconds, or final `router.stop`; the historical result is not claimed as current sign-off. This remains a required local verification, not an established system limitation.

The Windows x86_64 MSVC release binary build completed successfully with locked dependencies. `cargo test --locked -p yami-router -p router-protocol --target x86_64-pc-windows-msvc` passed (49 router tests and 5 protocol tests; no failures). One existing dead-code warning (`state_codec::read`) was emitted. The task-owned `CARGO_TARGET_DIR` was `C:\Users\user\AppData\Local\Temp\opencode\routerlink-signoff-target`; candidate binary SHA-256 is `13034104CE9B485DB0B7D7FAD5163BC21E676CDD8DF779AAD4DC57E0CAA0974C`. Candidate package hash capture, interactive console evidence and live production RouterLink v1 rejection remain outstanding. Do not infer Ubuntu runner compatibility from these Windows results.

## Authorized follow-up

1. Complete the task-owned Windows build and test; record source SHA, toolchain, binary hash and package hash.
2. Use a dedicated Windows console or ConPTY driver (not redirected stdin) to feed Unicode, confirm the CLI is still waiting, send CTRL+C as a console event, and capture exit code/time plus the final journal action. If unavailable, record the exact API/OS failure after alternatives.
3. If convenient, probe v1 rejection using that same built candidate binary and record only the observed scope.
4. Run the manual workflow on the actual default-branch-integrated candidate SHA and preserve the requested Ubuntu/Windows artifact evidence. Ubuntu is not signed off before the hosted Ubuntu job succeeds.
