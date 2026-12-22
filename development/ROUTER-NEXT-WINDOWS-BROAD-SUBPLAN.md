# Router Next Windows broad installed-wheel Python tests

## Result

**PASS** — the complete `python/tests` directory ran against the installed
Windows wheel, with 25 passed and 6 skipped. No failures or errors occurred.
This is broad Python test evidence for the specified source SHA, not a release
sign-off.

## Source and wheel provenance

- Source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`
- Clean-candidate worktree recorded for that source:
  `C:\Users\user\OpenWork Chat-clean-candidate`
- Windows x86_64, CPython 3.14; pytest 9.2.0 in the existing candidate venv.
- Wheel: `router_native-0.1.0-cp314-cp314-win_amd64.whl`
- Wheel SHA-256: `57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137`
- Scratch environment:
  `C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0`
- The wheel and source provenance are the clean-candidate build recorded in
  `development/ROUTER-NEXT-C06-CANDIDATE-CHECKPOINT.md`; wheel hash was
  rechecked before this run.

## Exact test command and isolation

Because the candidate worktree contained unrelated pre-existing changes, its
`python/tests` directory was copied unchanged to
`C:\Users\user\AppData\Local\Temp\router-wheel-all-tests-1cacc10\tests`.
Pytest was run from the repository root against that copy using the existing
candidate venv and installed wheel. No tests or source were edited.

```powershell
$scratch = "$env:LOCALAPPDATA\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0"
$testroot = "$env:LOCALAPPDATA\Temp\router-wheel-all-tests-1cacc10"
$env:PYTHONPATH = ''
& "$scratch\venv\Scripts\python.exe" -I -m pytest -q -rs "$testroot\tests"
```

`-I` enables isolated mode, ignoring `PYTHONPATH`, user site-packages, and
`PYTHON*` environment settings. `PYTHONPATH` was also explicitly set empty.
The test files were outside the source checkout, so neither checkout source
could shadow the installed package. The run used the clean candidate venv,
whose wheel installation was previously verified by the candidate checkpoint.

## Output and skips

```text
...sssss.................s.....                                          [100%]
=========================== short test summary info ===========================
SKIPPED [1] ..\AppData\Local\Temp\router-wheel-all-tests-1cacc10\tests\test_diagnostics.py:40: set ROUTER_TEST_ROUTED_MODULE to the built routed_module executable
SKIPPED [3] ..\AppData\Local\Temp\router-wheel-all-tests-1cacc10\tests\test_diagnostics.py:79: set ROUTER_TEST_ROUTED_MODULE to the built routed_module executable
SKIPPED [1] ..\AppData\Local\Temp\router-wheel-all-tests-1cacc10\tests\test_diagnostics.py:145: set ROUTER_TEST_ROUTED_MODULE to the built routed_module executable
SKIPPED [1] ..\AppData\Local\Temp\router-wheel-all-tests-1cacc10\tests\test_native_smoke.py:192: Linux local process profile
25 passed, 6 skipped in 1.76s
```

Five diagnostics tests were skipped because `ROUTER_TEST_ROUTED_MODULE` was
not set to a built routed-module executable. One Linux local-process test was
skipped on Windows. No tests failed.

## Limits

The five skipped diagnostics integration tests were not exercised because the
required example executable was not supplied. This run covers only the Python
test suite against the installed wheel and does not establish Linux behavior,
Rust workspace coverage, or release readiness. Existing unrelated candidate
worktree changes were left untouched; this report is the only intended change.
