# Router Next clean-candidate preparation

## Finding and baseline choice

Observed 2026-12-22 on `integration/python-native-main`. The current HEAD is `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4` (`Document clean Router Next candidate preparation`). Its parents include two later documentation commits after the earlier implementation/evidence point `1cacc10e1433739e3de3461223c3e6c4492ea4a3`: `b171a0b` (Linux checkpoint follow-up) and `dd5daf1` (source-contract implementation gaps). The current HEAD is the best exact committed candidate reference because it is the tip of this branch and includes those latest committed records plus this note. It is **not** an already clean candidate and the log/status alone do not establish release readiness. Do not move it onto `origin/main` or rewrite its ancestry; status currently reports it as 243 ahead and 51 behind `origin/main`.

## Options

1. **Recommended — preserve this worktree and create a separate clean worktree at `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4`.** This gives a clean same-SHA candidate while retaining all user changes here. The candidate includes documentation-only preparation commits; record the exact SHA and do not confuse it with the last implementation/evidence point.
2. Use `1cacc10e1433739e3de3461223c3e6c4492ea4a3` as the functional implementation/evidence baseline and create a separate clean worktree there. This is a valid comparison option if the documentation commits are intentionally excluded, but it omits the committed Linux/source-contract follow-up records.
3. Copy/backup all dirty content, then clean the current worktree and check out either target. This is more error-prone and unnecessary; do not use unless a separately approved migration requires it.

## Existing user changes: exact paths and categories

The following were present before this note was created. Preserve all of them; no dependency conclusion below authorizes editing or removing them.

**Tracked modified files (7):**
- `ROUTERLINK-NEXT-СТАТУС.md` — status/evidence documentation.
- `development/LINUX-VM-TESTING.md` — platform testing guide.
- `development/ROUTER-NEXT-DATA-SUBPLAN.md` — data/source-event plan and evidence.
- `development/ROUTER-NEXT-E0-SUBPLAN.md` — E0 matrix/evidence; the dirty delta includes a substantial rewrite and may contain important candidate context.
- `development/ROUTER-NEXT-LIFECYCLE-SUBPLAN.md` — lifecycle evidence.
- `development/ROUTER-NEXT-RESULT-SUBPLAN.md` — result/lifecycle evidence.
- `development/ROUTER-NEXT-RUNTIME-SUBPLAN.md` — runtime evidence.

**Untracked files/directories (8 top-level path entries, including descendants):**
- `ROUTERLINK-NEXT-ИДЕИ.md` — ideas/planning documentation.
- `VMSSH_GUIDE.md` — VM/SSH operating guide.
- `development/ROUTER-NEXT-WHEEL-SMOKE-FOLLOWUP.md` — wheel follow-up evidence. The Linux checkpoint follow-up is now committed as `b171a0b`; it is no longer dirty.
- `development/ROUTERLINK-NEXT-MIGRATION-PLAN.md` — migration planning.
- `opencode.jsonc` — local/tool configuration.
- `reports/` — prompt audit/handoff and prompt-rework package (nine files).
- `wheels/'/router_native-0.1.0-cp314-cp314-win_amd64.whl` — wheel artifact.
- `windows-focused-diagnostic-20261216/run_focus.py` — focused diagnostic script.

These include documentation/evidence that may explain validation claims, local configuration, an artifact, and a diagnostic; from file names and git status alone it cannot be determined whether any is a build/runtime prerequisite. No dependency on them is demonstrated by committed history, but do not assume they are disposable or that all are independent. The clean worktree at the committed SHA will omit untracked and uncommitted content by design; retain the original worktree intact and consult its evidence before making claims.

## Safest next operational sequence

1. Preserve the current worktree as-is. Do not stash, reset, checkout, clean, or copy over it.
2. Choose and record one exact candidate SHA before any validation. The recommended current tip is `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4`; the implementation/evidence comparison point is `1cacc10e1433739e3de3461223c3e6c4492ea4a3`. Record the present dirty inventory separately.
3. Create a **separate** worktree/detached checkout at that exact SHA. Verify its `HEAD` equals the recorded SHA and `git status --short` is empty before building or validating.
4. Inspect committed build instructions and available toolchain there. Build/install and gather evidence only in the clean candidate worktree; bind every result and artifact checksum to the exact candidate SHA. No tests were run as part of this preparation.
5. Compare the clean candidate's evidence needs with the preserved dirty docs/artifacts. If any are required to reproduce a result, first explicitly transfer/copy only an approved input into the candidate without altering the original; document that the candidate is no longer a pristine checkout and distinguish source SHA from added inputs. Prefer recreating evidence from committed inputs instead.
6. Do not merge/rebase onto `origin/main`, cherry-pick the preparation note, or claim the current mixed worktree is a same-SHA candidate. Any later integration or promotion is a separate decision.

## Dependency assessment

The committed code at `1cacc10` is self-contained as a commit, and the current candidate tip adds documentation only, but the availability of a native extension/toolchain, wheel, VM, and historical test inputs has not been verified. The untracked wheel and focused diagnostic may be useful evidence/input but are not proven prerequisites. Dirty subplan and status edits can contain conclusions or caveats that should be read before interpreting historical results. Thus: no existing dirty path is proven required to *check out* or build either committed baseline, and none can safely be discarded; preserve all and treat runtime/evidence dependencies as unresolved until reproduced in the separate clean worktree.

## Record

- Branch at inspection: `integration/python-native-main` (`ahead 243, behind 51` versus `origin/main`).
- Recommended current candidate: `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4`.
- Functional implementation/evidence comparison point: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`.
- Worktree remains dirty as enumerated above; staged diff is empty.
- No tests/builds run. Existing changes were not altered or removed.
