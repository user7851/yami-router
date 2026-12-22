# Router Next evidence matrix reconciliation

**Observed:** 2026-12-22 in isolated worktree `router-next-matrix-reconciliation`.
**Purpose:** reconcile committed evidence by source SHA, run SHA, evidence-record
commit, artifact hash, platform, and scope. This is not a release sign-off; no
gate is declared passed.

## Identity and evidence rules

- Source/implementation SHA identifies the tree used to build or inspect the subject.
- Run SHA identifies the checkout/tree on which a command ran; keep it separate if different.
- Evidence commit records the note, not the execution. It does not retroactively change the run SHA.
- Artifact SHA-256 identifies bytes, not their source commit.
- Historical, unbound, or different-artifact results cannot be composed into a current candidate result.

| Identity | Reconciled value | Meaning |
|---|---|---|
| This inspection HEAD | `b9658ab08e11f051f9c337e33dd3d9e6887842be` (`Document blocked C-06 exact-wheel check`) | Latest inspected note commit, not a frozen release candidate. |
| Release bundle stated HEAD | `75deda12a761d196955ffe5e4caa018a99215e9d` | Stale at inspection time; bundle itself says candidate not frozen and worktree dirty. |
| Earlier provenance audit HEAD | `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4` | Superseded historical observation. |
| Candidate preparation recommendation | `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4` | Recommendation only, not clean-tree or readiness proof. |
| Focused Windows candidate | `1cacc10e1433739e3de3461223c3e6c4492ea4a3` | Historical functional/evidence point, not current inspection HEAD. |

Existing notes report a dirty original worktree with user changes. This report's
isolated worktree cleanliness does not establish that a proposed candidate is
clean. Preserve the original and verify a separate candidate explicitly.

## Checkpoint ledger

| Record | Implementation/source SHA | Run/check-out SHA | Evidence commit | Platform / artifact | Exact result and scope | Status here |
|---|---|---|---|---|---|---|
| Windows installed-wheel checkpoint | `fdc934663a12f60547087cc156cf6506918be651` (subject references `464f7ba`) | Same source HEAD stated at start; no separate run SHA | `2038d962a2ae62c3791e67fcc17614ec81dc84e2` | Windows x86_64, CPython 3.14.7; wheel SHA-256 `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB` | Locked offline build, no-index install, isolated import; two focused test files: 22 passed, 1 Linux-only skip. No broad suite, routed/scripted smoke, or Linux claim. | Historical focused result only. |
| Routed Windows lifecycle smoke | Wheel built from `fdc934663a12f60547087cc156cf6506918be651` | Test checkout `7aa8214a0b3dcd441d370008f6c010564f175ff3` | `1cacc10e1433739e3de3461223c3e6c4492ea4a3` | Windows; artifact SHA-256 `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB` | One installed-wheel startup-failure cleanup test: 1 passed. Requested test file absent; no routed TLS/network or broad suite. | Explicit cross-SHA narrow evidence; not candidate proof. |
| C-06 closest peer evidence | Not recorded | Not recorded; `%TEMP%\router-e4-venv` wheel unbound | Note follows parser fix `a20ac6f26b29385ddf615a1fe489ed24d3c99379`; exact note commit not named in document | Windows installed-wheel + Node; artifact hash absent | `--disconnect-after-dispatch` exit 0; one invocation/side effect/connection and closed stream. Does not observe Router dispatch/reconnect/replay. | Closest evidence only; no C-06 proof. |
| Linux initial checkpoint | `036dbf9e5ed3483a6e2462e521361b15cfea6d60` | Pinned source intended; no build/test ran | `f2269629edb72c0c91e6a2b30fb16d5e5058684a` | Linux VM; no artifact | `maturin` and pip unavailable; no wheel/import/tests. | Blocked attempt; not coverage. |
| Linux follow-up | `036dbf9e5ed3483a6e2462e521361b15cfea6d60` | Exact archived tree at `/tmp/router-next-linux-036dbf9` | `b171a0bdaa963c86f6dcbe92ca49402216ae51d1` | Linux x86_64, CPython 3.14.10, maturin 1.15.0; wheel SHA-256 `db678b0794c2731a1658ce8c6e694512fb239d36f4affd735d75a3f357afc230` | Locked offline build/install, isolated import, two focused tests: 2 passed. No broad suite, UDS/process lifecycle matrix, or release gate. | Historical focused Linux result only. Follow-up completes only that narrow scope, not current candidate evidence. |
| Clean-candidate Windows focused tests | `1cacc10e1433739e3de3461223c3e6c4492ea4a3` | Candidate worktree `C:\Users\user\OpenWork Chat-clean-candidate` | `9d80eb2f89bd0a4b73985b68b0d6ce0015024845` | Windows x86_64, CPython 3.14; wheel SHA-256 `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7` | Fresh wheel; two test files: 22 passed, 1 skipped. No full API/conformance, peer, routed/scripted, Linux, or release scope. | Historical focused result; checkpoint-local PASS is not gate PASS. |
| C-06 exact-wheel verification | Requested candidate `1cacc10e1433739e3de3461223c3e6c4492ea4a3` | Scratch venv checked; found wheel source/run SHA not established by hash check | `b9658ab08e11f051f9c337e33dd3d9e6887842be` | Windows; expected `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7`; found `57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137`, `6B4BD45E4EBA468E37EF55B9BBF57C70769BFA240E61379CCC323A55D87D1E3C`, `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB` | Requested Node scenario not run because no wheel matched. | Blocked, no scenario result. |
| Source-event routing slice | No implementation SHA recorded; no implementation change | No run SHA recorded | `70affdd3dd250afc7e1ec3a7f4553eb2ff320ce6` | Rust-local; no artifact | Describes bounded owner tests/fmt, but no run output/SHA, public Python delivery, or configured target dispatch. Causal reference is not trusted parent scope. | Open; seam evidence only. |
| Branch-group slice | No implementation SHA recorded; no code change | No run SHA recorded | `3c3c59986736028d05829c5f839e7f3c2e79db15` | Rust runtime tests; no artifact | Runtime primitive tests reported; Connect lacks branch dispatch/correlation/acceptance/terminal/cancel/version contract. | Normatively blocked. |
| E0 inventory | Baseline `58c48bffa593823435d49798a28d610d2a8da827`; historical rows span SHAs | No E0 test run; inventory only | No separate evidence commit recorded in note | Mixed platforms/profiles; no single artifact | Explicitly open; requires clean same-SHA reruns. | Open, not a test result. |
| E6 inventory | Baseline `58c48bffa593823435d49798a28d610d2a8da827`; examples span many historical SHAs | No E6 run; inventory only | No separate evidence commit recorded in note | Mixed platforms and peer roles | A–I, two OSes, security/lifecycle, performance, CI, rollback and hashes are not aggregated on one candidate. | Open, no aggregate proof. |

## Contradictions and stale claims

1. **Bundle identity drift:** `75deda1…` in the bundle and `4eac4de…` in the prior audit are both older than inspection HEAD `b9658ab…`. Neither is frozen as candidate; the bundle's open/dirty caveat remains valid.
2. **Windows artifacts differ:** `402B…` is from implementation `fdc934…`, including when exercised from test checkout `7aa8214…`; `C2BA…` is from the `1cacc10…` clean-candidate checkpoint. The later C-06 search did not find `C2BA…`. Do not merge these into one artifact or evidence row.
3. **Linux attempt vs follow-up:** initial Linux note correctly records no tooling/build. Follow-up later completed a narrow run on the same pinned `036dbf9…` source. It supersedes only that attempt's result for the narrow scope and remains historical.
4. **Checkpoint PASS vs release gates:** checkpoint “PASS” denotes only the focused command scope. The bundle correctly treats results as historical; no Windows/Linux/E0/E6/release gate follows.
5. **C-06 output phrase:** fixture text saying “no replay” is not proof of Router no-replay because the notes say the fixture cannot observe reconnect or replay.
6. **Source/branch rows:** no exact run SHA is recorded and explicit API/protocol blockers remain. Their local findings cannot establish current conformance.
7. **Evidence commits:** note commit IDs (`9d80eb2`, `f226962`, `b171a0b`, `1cacc10`, `b9658ab`, etc.) record documents and do not alter the activity's source or run SHA.

## Normative blockers

- Freeze one candidate and verify clean status, exact tree, inputs, generated bindings, and toolchain.
- Branch-group dispatch needs a reviewed/versioned wire lifecycle contract for correlation, acceptance/pre-send rejection, terminal/execution knowledge, cancellation/retry, and version behavior.
- Source-event dispatch needs explicit mapping, authorization, payload mapping, and owner-owned target-call policy; causal metadata cannot be promoted into trusted parent scope.
- C-06 needs an observable dispatch/reconnect/no-replay seam; current peer evidence is not conformance evidence.
- Candidate-bound Windows and Linux artifacts, installs/imports, required API/lifecycle suites, and raw logs are absent as a same-SHA pair.
- Mandatory A–I/E0/E6 matrix, independent peers, security/lifecycle, performance, CI, rollback, and named-owner review remain unreconciled.

## Exact next executable actions

- [ ] Preserve the original dirty worktree. Select one candidate SHA; create a separate clean checkout/worktree; verify exact HEAD and empty `git status --short`, lockfiles, fixtures/generated bindings, and toolchain.
- [ ] Before testing, establish a manifest with candidate/source/run/evidence SHAs, platform/architecture, profile/peer role, command, exit/result, raw-log hash, artifact name/size/hash, and exclusions.
- [ ] On that SHA, build a fresh locked/offline Windows wheel; hash, isolated-install and import; run required Python/native/lifecycle tests, scripted/routed smokes, applicable Rust checks; retain logs and skips.
- [ ] On the same SHA, provision approved Linux tooling; build/hash/install/import; run UDS/process cleanup, rollback, Python, lifecycle, and applicable security checks; retain logs.
- [ ] Define/implement the C-06 observable barrier under the agreed contract, then run an independent peer disconnect/reconnect/no-replay test with side-effect counts tied to the candidate artifact.
- [ ] Obtain/version the branch-group lifecycle contract before adapter work; then test correlation, acceptance/rejection, terminal outcomes, cancellation/retry, and failures.
- [ ] Decide source mapping/authorization/input mapping; implement then test configured delivery, ACK, dedup, gaps, overload, retry/crash-boundary through supported public path.
- [ ] Map each mandatory §14/A–I row to fixture, observable, platform, peer, command and owner; run Python/Node peers and disposition every failure/skip.
- [ ] Define performance workload/thresholds first; run Windows/Linux performance, CI and rollback on the same candidate; retain/hashes logs and artifacts and obtain named-owner review.
- [ ] Publish the final checksummed bundle only when each mandatory row has a disposition. Until then E0/E6/release remain open or blocked.

## Non-claims

This report does not change product code or protocol semantics, repair prior notes,
certify any SHA/artifact, or declare any gate passed. It is the only file intended
to be committed for this task.
