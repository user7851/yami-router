# Router Next broad Windows wheel skips — triage

**Scope:** classify the six skips in `ROUTER-NEXT-WINDOWS-BROAD-SUBPLAN.md`, whose installed-wheel run used source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3` and reported 25 passed / 6 skipped. This is a next-test plan, not new execution evidence. E0 and E6 remain open; no gate is claimed passed.

## Matrix classification and disposition

| Skip(s) | Mandatory matrix relation | Blocker / meaning | Safe next action and owner |
|---|---|---|---|
| `test_diagnostics.py:40` (1) | E4 H/I lifecycle/diagnostics; E6 H/I row and Windows Python host row. It is also part of the E0 startup/TLS/shutdown/diagnostics capability row. | Requires a built `routed_module` executable via `ROUTER_TEST_ROUTED_MODULE`; pytest collection and wheel import alone do not supply it. | **Runnable on Windows** when the executable and compatible test fixture are built from the frozen candidate. Python packaging owner; lifecycle/operations owner owns H/I interpretation. |
| `test_diagnostics.py:79` (3 parameterizations) | Same E0/E4/E6 mapping; exercises routed TLS diagnostics for default, capacity 16, and capacity 1. | Same missing executable. These are meaningful bounded-capacity, omission/canary, and routed-path checks, not approved exclusions. | **Runnable on Windows** with that executable. Same owner/action as above. |
| `test_diagnostics.py:145` (1) | E0 diagnostics; E4 H/I safe diagnostics and correlation; E6 H/I row (causal correlation and secret/payload omission). | Same missing executable. It checks failure/success/denial causal observations and output canaries. | **Runnable on Windows** with that executable. Diagnostics owner, coordinated with lifecycle/operations. |
| `test_native_smoke.py:192` (1) | E4 H/I process startup/cleanup and E6 Linux Python host/local-child UDS row; E0 startup/lifecycle capability. | Explicit Linux local-process profile; it is inapplicable on Windows, not a Windows failure. The Windows run cannot establish Linux process-tree, UDS, permission, or rollback evidence. | **Runnable on Linux only** (matching supported Linux environment and candidate build). Linux integration owner. |

The three diagnostics summary entries account for five skips: 1 + 3 + 1. They are conditionally runnable on Windows, not safe to simply remove or mark not applicable. The one process-profile skip is correctly platform-specific and should be run on Linux. These six skips do not by themselves establish either E4 closure or E6 conformance/release readiness.

## Exact next commands

Run only against a frozen, clean candidate corresponding to the report’s source SHA (or explicitly record a different candidate SHA); build and verify the native executable and wheel from that same candidate. Do not point the variable at an unrelated or stale executable. The Windows broad report used an isolated copied test tree and clean candidate venv; use the same pattern, with the executable path from the candidate build:

```powershell
$scratch = "$env:LOCALAPPDATA\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0"
$testroot = "$env:LOCALAPPDATA\Temp\router-wheel-all-tests-1cacc10"
$env:PYTHONPATH = ''
$env:ROUTER_TEST_ROUTED_MODULE = '<absolute path to routed_module built from this candidate>'
& "$scratch\venv\Scripts\python.exe" -I -m pytest -q -rs "$testroot\tests\test_diagnostics.py"
```

The path above reproduces the report’s recorded scratch layout only if it still exists and its installed wheel provenance is verified. Otherwise substitute the verified clean candidate venv and copied test path; retain the exact command, executable/wheel hashes, source SHA, stdout/stderr, exit code, and any skips. Build prerequisite (candidate tree, not a stale artifact):

```powershell
cargo build --locked --release -p routed_module
```

Confirm the actual executable location from the build output before setting `ROUTER_TEST_ROUTED_MODULE`. If the Windows toolchain/build target or fixture dependencies are unavailable, record this as blocked with the reason; do not report it passed.

For the Linux-only local-process test, use the Linux VM/integration environment and a Linux wheel installed from the same frozen candidate. From the copied test root (with candidate venv activated and the package isolated as in that environment):

```sh
python -I -m pytest -q -rs tests/test_native_smoke.py::test_local_process_environment
```

First confirm the exact collected test name at source SHA `1cacc10` (the skip line is `test_native_smoke.py:192`; if its node ID differs, use the collected node ID and record it). This targeted test is only one E4/E6 Linux lifecycle row, not the full Linux gate; the broader required UDS/process, permissions, rollback, and cleanup matrix remains separately owned and required. Never infer Linux coverage from the Windows broad suite.

## Ownership and gate boundary

- **Windows diagnostics execution:** Python packaging owner builds/identifies the candidate executable and clean installed wheel; lifecycle/operations and diagnostics owners review H/I observables and retain logs/canary results.
- **Linux local process execution:** Linux integration owner runs on Linux against the frozen candidate and records UDS/process cleanup and platform details; lifecycle/operations owner reconciles it to E4 H/I and E6 Linux row.
- **Release/integration owner:** preserves same-SHA artifact provenance and reconciles these rows with all other mandatory E0/E6 rows. A successful targeted rerun does not alone close E0, E4, or E6.

## Evidence basis

Skip counts/reasons and Windows wheel provenance are from `development/ROUTER-NEXT-WINDOWS-BROAD-SUBPLAN.md`. Test intent is from `python/tests/test_diagnostics.py` and the skip location in `python/tests/test_native_smoke.py`. Matrix ownership and required platform distinctions follow `development/ROUTER-NEXT-E0-SUBPLAN.md`, `development/ROUTER-NEXT-E6-SUBPLAN.md`, and `ROUTERLINK-NEXT-MIGRATION-PLAN.md` (§3.6). This report adds classification and commands only; no gates or tests are represented as passed.
