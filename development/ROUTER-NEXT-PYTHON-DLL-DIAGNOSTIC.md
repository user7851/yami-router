# Router Next Python `STATUS_DLL_NOT_FOUND` diagnostic

## Conclusion

The residual `STATUS_DLL_NOT_FOUND` blocker is classified as **environment/setup and
source-shadowing**, not as a missing native artifact in the candidate build and not as
a reproduced production-code defect.

The exact candidate SHA built successfully with the documented offline Windows wheel
recipe. The resulting wheel installed into a clean virtual environment and its native
extension imported successfully with the interpreter isolated from the source tree.
Therefore the native `.pyd` exists and loads on this Windows host. The focused pytest
run could not start because `pytest` is not available in the clean venv and no pytest
wheel is present in the local pip cache; this is an additional setup blocker, not a
test failure. No E0 or E6 pass is claimed.

## Identity and environment

- Candidate source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`
- Candidate worktree: `C:\Users\user\OpenWork Chat-clean-candidate`
- Worktree status before report: clean at the candidate SHA
- OS/shell: Windows, PowerShell
- Python: CPython `3.14.7` (64-bit), `py`
- maturin: `1.16.0`
- Cargo: `1.100.1`
- rustc: `1.100.1`
- Scratch root: `C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10`
- Wheel: `C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl`
- Wheel SHA-256: `6C8C8B585DBCC5EE9666AD431A4BBB4E740760DD17E0CDBE6EB61B1884878BD6`
- Installed native extension:
  `C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10\venv\Lib\site-packages\router_native\_router_native.cp314-win_amd64.pyd`
- `.pyd` size: `7,535,616` bytes
- `.pyd` SHA-256: `1ABDB1619DDCBA7AC7C40D3F3FD828470D3AB8B0FF66670D150137854DB0F64F`

## Exact commands and results

The repository documentation used was `python/README.md`, section “Reproduce the
installed-wheel smoke”. The build was kept out of the checkout and used local locked
Cargo sources/cache only:

```powershell
$scratch = Join-Path $env:LOCALAPPDATA 'Temp\router-dll-diag-1cacc10'
New-Item -ItemType Directory -Force $scratch,"$scratch\wheels" | Out-Null
$env:CARGO_TARGET_DIR = "$scratch\target"
$env:TEMP = $scratch
$env:TMP = $scratch
py -m maturin build --release --locked --offline -j 1 --out "$scratch\wheels"
```

Result: success; maturin reported `Finished release profile` and produced the wheel
listed above. No network dependency resolution was used.

Clean installation and native import:

```powershell
py -m venv --without-pip "$scratch\venv"
$python = "$scratch\venv\Scripts\python.exe"
py -m pip --python $python install --no-index `
  C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl
& $python -I -c 'import router_native._router_native as native; print(native.__file__)'
```

Results:

```text
Successfully installed router-native-0.1.0
C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10\venv\Lib\site-packages\router_native\_router_native.cp314-win_amd64.pyd
```

This is the relevant diagnostic: the installed wheel, rather than
`python/router_native` in the checkout, supplied the extension and loaded it without
`STATUS_DLL_NOT_FOUND`.

For comparison, a source-tree probe with `-I` and only `PYTHONPATH=python` produced:

```text
ModuleNotFoundError: No module named 'router_native'
```

That is expected because Python `-I` ignores `PYTHONPATH`; it is not evidence of a
missing DLL. The documented README explicitly warns that the source facade has no
compiled `_router_native` and must not be used as the installed-wheel test target.

## Focused test attempt

The documented focused files were attempted against the clean venv:

```powershell
$env:PYTHONPATH = "$scratch\venv\Lib\site-packages"
& $python -m pytest -q `
  python/tests/test_native_smoke.py python/tests/test_startup_config.py
```

Result:

```text
C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10\venv\Scripts\python.exe: No module named pytest
```

The venv was intentionally created with `--without-pip`; the wheel itself installed
offline, but `pytest` was not available in the local pip cache (`py -m pip cache list`
reported no locally built wheels). No internet install was attempted. Consequently,
the Python focused tests are **blocked before collection by missing test tooling**, not
failed, and no test pass is asserted.

## Separate workspace-test result

After the wheel diagnostic, this command was also attempted:

```powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\Temp\router-dll-diag-1cacc10\target"
cargo test --workspace --locked --offline -j 1 -p router-python
```

Despite the `-p router-python` selector, Cargo ran dependency/workspace crate tests.
Several crates passed before the run stopped in `router-core`:

```text
outcome::tests::shared_semantic_fixtures_validate_outcomes_and_retry_policy ... FAILED
assertion `left == right` failed
  left: 6
 right: 5
test result: FAILED. 85 passed; 1 failed
error: test failed, to rerun pass `-p router-core --lib`
```

This is a separate workspace fixture/count failure, not a `STATUS_DLL_NOT_FOUND`
failure and not evidence that the wheel's native extension is missing. It remains an
unresolved failure; this diagnostic did not investigate or modify its fixture/code.

## Disposition

The original `STATUS_DLL_NOT_FOUND` collection blocker should be fixed operationally
by building/installing the native wheel and ensuring the test interpreter resolves
`router_native` from that clean environment, rather than from the source facade. The
candidate wheel build and isolated native import provide no indication of a missing
native artifact or a code-level Windows DLL defect. Provisioning pytest from an
approved local cache/environment is still required before focused Python test results
can be recorded. The separate `router-core` fixture-count failure must also be
investigated independently. This report does not close E0, E6, or any broader gate.
