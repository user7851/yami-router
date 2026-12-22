# Router next clean-candidate checkpoint

## Result

**PASS** — the freshly built Windows CPython 3.14 wheel passed the two requested
pytest files. Result: **22 passed, 1 skipped** (23 collected; skip is the
Linux-only local-process environment test, which is skipped on Windows).

## Candidate and artifact

- Clean candidate worktree: `C:\Users\user\OpenWork Chat-clean-candidate`
- Candidate source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`
- Platform/interpreter: Windows x86_64, CPython 3.14
- Wheel: `router_native-0.1.0-cp314-cp314-win_amd64.whl`
- Wheel SHA-256: `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7`
- Scratch directory: `C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0`

## Exact commands and setup

The scratch venv already existed without pip (`python.exe -m pip` failed with
`No module named pip`). The machine's installed CPython 3.14 package tree had
pytest 9.2.0 and dependencies available locally. Those package directories and
metadata (`pytest`, `_pytest`, `pluggy`, `iniconfig`, `packaging`, `pygments`,
and `py`) were copied into the venv's `Lib\site-packages`; no network or
package-index access was used. Pytest then reported `pytest 9.2.0`.

From the candidate worktree, with environment variables aimed at the given
scratch directory, the fresh wheel build command was:

```powershell
$env:CARGO_TARGET_DIR = 'C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\target'
$env:TEMP = 'C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\tmp'
$env:TMP = $env:TEMP
py -m maturin build --release --locked --offline -j 1 --out wheels
```

Tests were run from the candidate worktree with the scratch venv interpreter;
`-I` disables Python path environment/user-site influence, and `PYTHONPATH` was
explicitly empty. Only the two requested test files were supplied:

```powershell
$env:PYTHONPATH = ''
& 'C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\venv\Scripts\python.exe' -I -m pytest -q python/tests/test_native_smoke.py python/tests/test_startup_config.py
```

Output:

```text
.................s.....                                                  [100%]
22 passed, 1 skipped in 1.68s
```

No candidate source files were modified. The checkpoint is committed separately
in the original repository; the unrelated pre-existing worktree changes remain
untouched.
