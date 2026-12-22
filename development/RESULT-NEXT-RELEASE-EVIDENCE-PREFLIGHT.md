# Next release evidence and CI preflight

Status: audit complete; release sign-off **not established**.

This is a historical record for `15a84c4`. Its full-matrix budgets and delivery-before-final rule reflect the criteria used then. For 0.2.5 acceptance, use the [current candidate verification procedure](PLAN-NEXT-RELEASE-VERIFICATION.md).

## Identity and scope

- Candidate worktree: `E:/yami-side-work/next-cutover-candidate-c1ef066`.
- Exact source SHA checked: `15a84c4575d875689d16c29ed36b3d418559350b` (`15a84c4`, HEAD at audit time).
- Existing dirty and untracked work was preserved. This audit changed only this result and its plan.
- No build, benchmark, router launch, CI dispatch, push, tag, publication, or remote write was performed.
- Historical evidence is never promoted to exact-SHA evidence merely because its source description is similar. Every accepted row below must carry source SHA, binary SHA-256, wheel/package SHA-256, corpus/fixture SHA-256, platform, toolchain, command, and retained raw-evidence paths.

## Criterion manifest and current coverage

| Gate item | Actual command/workflow to run on the exact SHA | Required evidence and decision boundary | Coverage at `15a84c4` |
|---|---|---|---|
| Rust/wire baseline | `cargo fmt --all -- --check`; `cargo test --locked -p yami-router -p router-protocol`; clean generated-binding regeneration followed by `git diff --exit-code` | Exit 0 for all commands; regeneration produces no diff; record Rust/toolchain versions and checkout SHA | **Not established.** The focused Linux `next_connect` result is only 14 passed and is not the complete gate. |
| Standalone Python and MCP | Build/install the wheel in a fresh venv, then the workflow pytest list: `python -m pytest -q python/tests/test_router_link_next_wire.py python/tests/test_client_next.py python/tests/test_launcher_next.py python/tests/test_first_turn_cli_next.py python/tests/test_first_turn_model_next.py python/tests/test_workers_next.py python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_router_client.py`; first verify `python -c 'import mcp.shared.memory; import yami'` | All tests pass, including full MCP; record installed wheel filename/hash and `yami.__file__`, Python/dependency versions, and SHA | **Not established at this SHA.** Existing local Windows joined evidence is from other revisions; the current workflow command is documented, not run here. |
| Installed binary/package smoke and launcher | From a clean temporary smoke directory containing only `python/smoke_*.py` and examples: `python smoke_router_next.py <binary>`, `python smoke_reconnect_next.py <binary>`, `python smoke_first_turn_next.py <binary>`; run with the wheel installed, not checkout imports | Three exit-0 smokes on each platform; retain launcher stdout/stderr, child cleanup/reconnect evidence, binary and wheel hashes. Include minimal/full first-turn, negative-v1, Linux PID/UDS and Windows TCP/stdin/console behavior where the smoke does not cover them | **Not established.** Existing launcher/console and smoke records are historical or diagnostic; no exact-SHA pair is present. |
| Default qualification: Windows and Linux | Use the existing matrix driver and manifest, with fresh processes, seed recorded, three repetitions, paired valid P0 and unchanged gate. The candidate gate requires S/M/L × 64 KiB, 256 KiB, 1 MiB, 2 MiB, 4 MiB, and 8 MiB (or the explicitly approved matrix) for P0/R0/RP/RWP, including separate and shared RWP. Record the exact invocation from the retained driver manifest rather than inventing a substitute command | Zero errors/losses; paired delivery p99 `<= max(2 * paired P0 p99, paired P0 p99 + 5 ms)` for every scored RP/RWP; router sampled RSS growth in L/RWP `<=256 MiB`; R0 S target is 1 s; fewer than 100 pooled reads is insufficient. Select the smallest candidate within 5% of the best pooled S/M result and re-run the final pair if default changes | **FAIL/not available for this SHA.** Historical full matrices at `19f20cd`/`f00e4d0...` and focused runs at older SHAs recorded delivery and/or RSS failures. The exact candidate has no qualifying full matrix or default. |
| Live F and frame boundaries | For each platform run `python development/tooling/check_next_transfer_gate.py ...` for all 12 F cases (M/L × six part sizes), both directions, plus exactly 8 MiB, 8 MiB-1, and 8 MiB+ protobuf boundary cases. On the selected default also run slow-reader, scalar read/write >8 MiB, and 100 interruption repetitions with staging/queue cleanup | All 12 F cases and boundaries pass with correct old/new hashes, delivery-before-final ordering, abort-without-commit, timeout/error semantics, and no queue/staging leak. A missing case, premature handoff, timeout, or failed cleanup is a fail; diagnostic barrier fixtures do not count | **INCOMPLETE/FAIL.** Existing records explicitly preserve historical F failures and only 2/12 per OS on older SHAs; the candidate has source-only causal/fixture review, not the required live matrix. |
| Wheel provenance | `python -m pip wheel --no-deps --wheel-dir <isolated-wheels> .`; install the selected wheel in a fresh venv; hash wheel with SHA-256; record `pip show -f yami` and import path | Wheel must be built from the same exact checkout SHA as the tested router; installed import must resolve to the staged wheel; dependencies and Python version are recorded | **Not established.** Historical wheel hashes belong to other source revisions/attempts. |
| Release archives and contract | Reproduce `.github/workflows/release.yml` packaging in a clean `dist`: Linux tar contains `yami-router` and `THIRD-PARTY-NOTICES.txt`; Windows zip contains `yami-router.exe` and notices; run `tar -tzvf`, `python -m zipfile -t`, `python -m zipfile -l`, and SHA-256 checks; compare `router_link_next.proto`, `routerlink-next-reference.md`, and `MODULE-GUIDE.md` to the same checkout | Archives open, have exact expected contents, checksums match, executable bit is correct, and binary/contract files are from the same SHA. The wheel is a verification artifact, not currently a release asset | **Not established.** Existing archive/publisher preparation is historical and notes guide/IDL discrepancies. No exact-SHA release pair exists. |
| Offline publisher validation | Stage exactly the seven files expected by `.github/publish_release.py`; run `python -B -c "import sys; from pathlib import Path; sys.path.insert(0, '.github'); from publish_release import local_digests; print(local_digests(Path('dist')))"`; run `python -B -m unittest discover -s .github -p test_publish_release.py` | Exact manifest, archive checksums, contract files, safe retry and rejection tests pass before any API call. This is sign-off evidence only; publisher invocation/network is separate | **Not established at this SHA.** Historical mocked-API tests are not candidate release proof. |

## Existing evidence classification

- Exact candidate-SHA evidence found: the focused Linux `next_connect` regression in `RESULT-NEXT-LINUX-CHUNKED-RESULT.md` (14 passed, 0 failed) and source/evidence reviews explicitly pinned to `15a84c4575d875689d16c29ed36b3d418559350b`. These do not cover the release gate.
- Historical or stale for this decision: migration-gate audit matrices at `19f20cd` and `f00e4d0ce465b00ae693abca31856e8ac985bd00`; focused Windows/Linux benchmark artifacts at other SHAs; live-F records at `d15d5e1...` and `6df0d938...`; local joined CI records at `a84af4e` and `d15d5e1`; archive and publisher preparation at `c14ccb4...`; and Windows CQ diagnostic records. They remain useful provenance and blocker evidence but cannot certify `15a84c4`.
- Unavailable without new authorized runs: both complete platform matrices, qualifying default, all 12 live-F cases per platform, 8 MiB boundaries, 100-interruption endurance, exact-SHA installed-package/launcher smoke, exact-SHA release archives, and two exact-SHA GitHub Actions successes.
- Preserved blockers: historical evidence reports delivery-budget and Linux RSS failures; live-F evidence preserves ordering failures; the migration gate says any error/loss, over-budget delivery/RSS, incomplete F, artifact mismatch, or missing platform blocks release.

## CI trigger, pinning, and exact-SHA staging

The current workflows are:

- `.github/workflows/linux-ci.yml`: `push` to `main`, `pull_request` targeting `main`, and `workflow_dispatch`; Ubuntu 24.04, Python 3.14, locked Rust build/test, wheel install, full listed pytest suite, publisher unit tests, and three Next smokes.
- `.github/workflows/windows-ci.yml`: the same triggers and checks on Windows Server 2025, with the Windows executable and PowerShell packaging paths.
- `.github/workflows/release.yml`: `push` of `v*` tags only; it builds release archives and has a publish job with write permission. It is not a preflight route and must not be used to start this validation.
- All three use pinned action revisions: checkout `d23441a48e516b6c34aea4fa41551a30e30af803` (v6.1.0), setup-python `ece7cb06caefa5fff74198d8649806c4678c61a1` (v6.3.0); release upload/download actions are also pinned in the workflow.

`workflow_dispatch` has no workflow input named `ref`; select the candidate branch/ref through the dispatch request itself. An exact-SHA preflight requires an authorized candidate ref visible to Actions. A PR run counts only if its actual checkout/head SHA is the candidate; a synthetic merge SHA is insufficient. A push to `main` also triggers CI, but only after the separate preflight successes and release sign-off required by the verification plan. Retain workflow run ID, event/ref, `head_sha`, checkout SHA, job conclusion, and artifact/log links for both platforms. Do not dispatch or push from this preflight.

## Main-move and publication boundaries

Release sign-off precedes publication:

1. Complete and pass the local gate on one immutable candidate SHA, including the same binary/package/fixtures provenance and both platform matrices.
2. Obtain successful Linux and Windows standalone CI on that exact SHA and verify the recorded checkout/head SHA, not only a green PR conclusion.
3. Recheck remote `main`, verify fast-forward ancestry, and only then move `main` using the authorized non-force route. Confirm the remote `main` ref equals the signed-off SHA; any subsequent commit needs its own gate and CI.
4. Treat release publication separately. Only after sign-off should an authorized single `v*` tag/release route be considered. Verify the release workflow's seven-file manifest, archive checksums, IDL/guide provenance, and publisher tests; a `main` push or green CI is not publication evidence.

Until those records exist, the correct decision is **blocked / not certified**, not pass.
