# RouterLink Next same-SHA integration/release evidence bundle

**Status: OPEN — template and current evidence inventory, not a release sign-off.** No gate is claimed passed by this document. E0 and E6 remain open. This document is an updater over the capability inventory in `ROUTER-NEXT-E0-SUBPLAN.md` and the mandatory release matrix in `ROUTER-NEXT-E6-SUBPLAN.md`; it does not supersede either plan.

## Integration baseline (2026-12-22)

| Field | Value |
|---|---|
| Integration sources | Local `main` `fe38aa1`, work from this session `ef52c8c`, standalone candidate `8a2c8ee` |
| Historical observation | `b9658ab08e11f051f9c337e33dd3d9e6887842be` on `integration/python-native-main`; the original worktree was dirty. |
| Candidate/release SHA | **Not frozen.** Integration alone does not nominate a release candidate. |
| E0/E6 result | **OPEN / BLOCKED** pending clean candidate, same-SHA matrix, and sign-off. |

### SHA vocabulary — never conflate these

* **Integration HEAD / candidate SHA:** exact source revision proposed for verification. Record it when a candidate is nominated.
* **Implementation SHA:** exact source tree used to build the implementation under test.
* **Run/evidence SHA:** exact checkout or tested tree on which a command ran. Record separately when it differs from implementation SHA; explain the difference and demonstrate equivalence rather than assuming it.
* **Artifact SHA:** SHA-256 of each wheel, binary, generated binding archive, fixture bundle, or other tested artifact. A commit ID is not an artifact checksum.
* **Evidence-record commit:** commit containing a checkpoint or this bundle. It records evidence; it does not retroactively make that evidence run on the record commit.
* **Same-SHA rule:** all mandatory candidate claims must name the frozen implementation/run SHA. Historical results, even if close in ancestry or using the same IDL, remain historical. Do not compose them into a synthetic pass.

## Checkpoint ledger (historical unless explicitly rerun on frozen candidate)

| Checkpoint | Implementation/run SHA | Artifact SHA-256 | Result and scope | Bundle treatment |
|---|---|---|---|---|
| Windows installed-wheel checkpoint (`ROUTER-NEXT-WINDOWS-CHECKPOINT.md`) | `fdc934663a12f60547087cc156cf6506918be651` (checkpoint identifies subject `464f7ba`); distinct from current HEAD | `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB` | CPython 3.14.7; offline release wheel build/install, isolated native import and focused tests: 22 passed, 1 Linux-only skip. Broader workspace and scripted/routed smokes deliberately excluded. | Historical focused Windows PASS only; not current-SHA evidence or a Windows release gate. |
| Windows clean-candidate focused test checkpoint (`ROUTER-NEXT-CLEAN-CANDIDATE-CHECKPOINT.md`) | `1cacc10e1433739e3de3461223c3e6c4492ea4a3` | `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7` | Clean-candidate Windows focused tests: 22 passed, 1 skipped; tests used two targeted files only. | Historical focused Windows PASS only; checkpoint evidence is not on current observed HEAD and does not close any current candidate gate. |
| Linux same-SHA focused wheel checkpoint (`ROUTER-NEXT-LINUX-SAME-SHA-CHECKPOINT.md`) | `1cacc10e1433739e3de3461223c3e6c4492ea4a3`; same source SHA as focused Windows checkpoint; not current HEAD | `f97b95c49d424e991d74447504e394673d2846200f6ad1e3961ddbbe4e7609c4` (Linux wheel); source archive SHA-256 `654202c7525bc0d16e28aa9fce998c5ad8649a96443721df64e4edc2652cb9b9` | Linux CPython 3.14.10/maturin 1.15.0; locked offline wheel build, isolated install/import, and the same two targeted files (`test_native_smoke.py`, `test_startup_config.py`): **22 passed, 1 skipped**. Skip is Windows-only local-process environment test. | Historical focused Linux evidence paired with focused Windows evidence on source SHA `1cacc10`; same-SHA focused cross-platform pair only. No full Linux UDS/process lifecycle, TLS/security, performance, C-06, E0/E4/E6, or release sign-off claim. |
| Windows wheel follow-up (`ROUTER-NEXT-WHEEL-SMOKE-FOLLOWUP.md`) | Worktree observation on 2026-12-22; exact implementation/run commit SHA is **not recorded**. It is not established as `7aa8214`. | Not recorded; path `%TEMP%\router-e4-wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl`, 3,026,953 bytes | One focused async-iteration test passed; routed context-manager cleanup test first failed due equal endpoint names, then passed after the fixture used distinct names. Existing wheel was already installed; pytest came from local cache. | Narrow Windows evidence with provenance gap. Do not claim candidate wheel or broad pass; rerun and hash from frozen candidate. |
| Linux installed-wheel checkpoint (`ROUTER-NEXT-LINUX-CHECKPOINT.md`; completed by `ROUTER-NEXT-LINUX-CHECKPOINT-FOLLOWUP.md`) | `036dbf9e5ed3483a6e2462e521361b15cfea6d60`; distinct from Windows and current HEAD | `db678b0794c2731a1658ce8c6e694512fb239d36f4affd735d75a3f357afc230` | Historical focused Linux PASS: CPython 3.14.10/maturin 1.15.0 locked offline release wheel built and installed; isolated native import succeeded; two focused async-iteration and startup-failure cleanup tests passed (2 passed, 0.30s). Initial pytest attempts were invocation/environment issues, not test failures. No broad suite. The original checkpoint's blocked-before-build status describes its initial attempt; follow-up completed the narrow scope. | **Historical focused Linux PASS only** on exact pinned SHA; not current-candidate proof, full-suite coverage, or release gate. Candidate Linux wheel/UDS/process lifecycle gate remains open pending same-SHA rerun. |
| C-06 Node peer (`ROUTER-NEXT-C06-PEER-SUBPLAN.md`) | Exact implementation/run SHA not recorded; installed wheel `%TEMP%\router-e4-venv` provenance not bound to current HEAD | Not recorded | `--disconnect-after-dispatch` completed (exit 0), observing one invocation/side effect, one connection and closed stream. This is explicitly “closest executable evidence,” not C-06 conformance; API cannot observe router dispatch/reconnect/replay. | Narrow peer fixture result only; C-06 semantics remain OPEN. Independent peer proof is a contract/API/executable gap, not a passing gate. |
| C-06 exact-wheel candidate check (`ROUTER-NEXT-C06-CANDIDATE-CHECKPOINT.md`) | Requested candidate source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`; scenario was not run | Required Windows wheel `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7` unavailable; found wheel `57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137` is mismatched | Exact-wheel search only; no scenario output or exit status. | BLOCKED exact-artifact check; does not supersede or bind the earlier successful but unprovenanced C-06 closest-evidence smoke. |
| Source-event routing slice (`ROUTER-NEXT-SOURCE-ROUTING-SUBPLAN.md`) | Document reports focused Rust-local tests/fmt but records no commit SHA | N/A | Bounded acceptance/FIFO/dedup seams; downstream configured target dispatch and Python/public path are absent. `SourceEvent.causal` cannot be elevated to trusted parent scope. | OPEN; local tests do not prove processing or public delivery. |
| Branch integration slice (`ROUTER-NEXT-BRANCH-SUBPLAN.md`) | Document does not record a run SHA | N/A | Runtime branch tests reported passed; Connect has only outbound `BranchGroupResult`; no branch dispatch wire lifecycle/correlation contract. | BLOCKED at missing normative wire contract; not an executable adapter task until contract is decided. |
| E0/E6 prior inventories | Their recorded baseline `58c48bffa593823435d49798a28d610d2a8da827` is not current HEAD | N/A | E0/E6 inventories say open; historical platform results span revisions and are not aggregate evidence. | Superseded only for observed HEAD identity by this updater; their scope and gate requirements remain authoritative. |

## Capability matrix updater

Status meanings: **PASS** means sufficient evidence on the frozen candidate and required platforms; **BLOCKED** means a known prerequisite prevents the gate; **OPEN** means evidence or implementation/decision is still absent. A historical PASS in a checkpoint is not a current-candidate PASS. No current candidate gate below is PASS.

| Capability / gate | Current status | Known basis and limitation | Owner | Next action to close |
|---|---|---|---|---|
| Candidate identity, clean tree, provenance | **BLOCKED** | No frozen release SHA; historical evidence applies only to its recorded artifact and revision. | Integration/release owner | Freeze exact SHA; record status, toolchain, lockfiles, generated bindings, commands/logs and artifact checksums. |
| Windows Python wheel/API | **OPEN** (historical focused PASS only) | Old checkpoint wheel hash is known but belongs to `fdc934…`; follow-up wheel has no source SHA/hash and limited tests. | Python packaging owner | Build from frozen candidate in clean scratch/venv; hash wheel; isolated import, full required Python suite, scripted/routed smokes and lifecycle tests; retain raw output. |
| Linux Python wheel, UDS/process lifecycle | **OPEN** | Focused same-SHA pair on source `1cacc10`: Linux wheel SHA-256 `f97b95c49d424e991d74447504e394673d2846200f6ad1e3961ddbbe4e7609c4`, isolated import, two targeted files (22 passed, 1 skipped), matching Windows focused count on that source SHA. This excludes UDS/process lifecycle, broad Python gates, and current-HEAD evidence. | Linux integration owner | Build/install/hash on frozen candidate; run required UDS, process cleanup, rollback and Python gates on that same SHA; retain logs and artifact checksum. |
| C-06 disconnect/no replay, independent peer | **OPEN** | Node fixture has one-dispatch closest evidence only; does not expose dispatch boundary or prove reconnect/no replay. | Transport + peer/conformance owners | First resolve observability/contract boundary as below; add deterministic executable barrier/reconnect case, then run independent peer against candidate and retain side-effect counts/logs. |
| Source-event configured routing/public delivery (F) | **OPEN** | Bounded enqueue/ordered consumer seams exist; no trusted source-route input/authorization and target-call seam; Python delivery absent. | Configuration/route owner; then transport/data owner | Decide explicit source mapping/authorization policy; implement bounded owner-owned dispatch and public exposure; run ACK, dedup, gap, overload, retry/crash-boundary cases on candidate. |
| Branch-group Connect dispatch (E) | **BLOCKED** | Runtime primitive exists; protocol has no dispatch request/correlation, acceptance, terminal, cancellation or version behavior. | Protocol/architecture owner | Decide and version branch-dispatch lifecycle contract; only then implement adapter and failure/round-trip tests on candidate. |
| Other A–I normative conformance and peer matrix | **OPEN** | Existing evidence is partial, profile-bounded and spread across SHAs. | Conformance owner | Map every §14 requirement and A–I case to fixture/observable/platform/role; run shared mandatory fixtures against candidate in Rust and independent Python/Node peers. |
| TLS/security, diagnostics and lifecycle on both OSes | **OPEN** | Historical checks only; wheel and current candidate provenance do not coincide; deployment/operator revocation remains distinct from test-server behavior. | Security, lifecycle and operations owners | Run applicable positive/negative TLS, secret-canary, disconnect/no-replay, lifecycle/limits and diagnostics cases on both platforms; explicitly bound deployment claims. |
| Performance, CI, rollback, final release sign-off | **OPEN** | No same-SHA Windows/Linux performance matrix, aggregate CI evidence, checksummed bundle or sign-off found. | Release/performance owner | Set reproducible criteria/workload before execution; run both OSes and rollback; retain failures, raw logs, checksums and approvals. |

## First blockers: decision versus execution

1. **Normative decision required first — branch-group wire lifecycle.** Branch dispatch has no protocol messages or defined correlation, acceptance/pre-send rejection, terminal/execution-knowledge mapping, cancellation/retry, or version behavior. This is not safely closable by coding against guessed semantics. Protocol/architecture owner must review and version the contract; executable adapter and tests follow.
2. **Normative/ownership decision required before source-event dispatch — mapping and authorization.** An event causal reference is untrusted and is not a live parent scope. Define source module/operation → configured route and input mapping, target authorization against pinned config/admission, and the owner-owned target-call boundary (plus supported Python exposure). Then implement bounded dispatch and tests. Existing FIFO/acceptance work is not that decision.
3. **Candidate execution still required — Linux packaging.** The initial attempt lacked maturin and pip, but the follow-up completed a locked offline wheel build/install, isolated import, and two focused tests on `036dbf9…`. That historical result does not close candidate-SHA UDS/process lifecycle or broader Python gates; run those on the frozen candidate, not as a normative change.
4. **Executable/provenance blocker — Windows wheel.** Prior focused Windows checkpoints prove only their exact historical scopes. Rebuild/hash/install and run the required suite from a clean frozen candidate; do not reuse unbound wheel evidence as same-SHA proof.
5. **Evidence/API blocker — C-06.** Existing Node scenario cannot establish the router's internal dispatch boundary or observe reconnect/replay. Determine the required observable/test seam (and whether the contract needs an explicit semantic decision); implement the seam/fixture and run it. The current closest-evidence result is not conformance.
6. **Release execution blocker — one-SHA cross-platform bundle.** After above prerequisites, run the remaining mandatory E0/E6 matrix and performance/rollback gates on the same frozen candidate. Do not infer aggregate pass from individual historical checkpoints.

## Evidence packet template (one row per command/scenario/artifact)

Copy and complete this record for every evidence item; preserve failed attempts and skips as well as successes.

```text
Evidence ID / matrix row:
Claim and exact expected observable:
Status: PASS | BLOCKED | OPEN (reason; never infer pass from unavailable)
Implementation SHA:
Run/check-out SHA:
Relationship of implementation SHA to run SHA (if different):
Candidate/release SHA:
Platform / architecture / OS version:
Toolchain and relevant versions (Rust, Python, maturin, Node, pytest):
Profile / transport / peer and role:
Exact command and working directory:
Exit code and concise result (including counts/skips):
Raw log path and SHA-256:
Artifact name, size, producing command, implementation SHA, SHA-256:
Fixture/generated-binding revision and checksum, if applicable:
Owner:
Known limitation / excluded claim:
Next action and responsible owner:
Reviewer / date:
```

Release bundle manifest should include this completed matrix, exact candidate tree/status, applicable toolchain and lock inputs, all raw logs, wheel/native artifact checksums, generated-binding provenance, platform/peer roles, and explicit dispositions for every mandatory row. Hash each retained file with SHA-256 and list name, size, digest and producing command. **Current bundle checksums: not applicable/not yet generated**; no candidate artifacts or raw logs are asserted by this inventory. Final release remains blocked until every required row is reconciled on the frozen same SHA and approved by named owners.

## Non-claims

This updater does not change product code, protocol semantics, migration status or any other plan; does not certify `b9658ab08e11f051f9c337e33dd3d9e6887842be`; does not claim any E0/E6/A–I gate passes; and does not convert a historical or closest-evidence checkpoint into current proof. The current worktree is explicitly dirty; preserve its pre-existing tracked and untracked changes. Only this document is intended to be committed.
