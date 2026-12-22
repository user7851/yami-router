# Router Next Windows installed-wheel checkpoint

**Purpose:** record a focused packaging/import/test check on the current Windows worktree. This is not a broad test run or release sign-off.

## Revision and environment

- Source HEAD at start: `fdc934663a12f60547087cc156cf6506918be651` (`464f7ba` subject: `Test route update shutdown drain ordering`).
- Platform: Windows, PowerShell; working directory is the repository root.
- Python: CPython 3.14.7, 64-bit (`py`).
- maturin: 1.16.0; Cargo: 1.100.1; rustc: 1.100.1.
- Package build is configured by `pyproject.toml` to use `crates/router-python/Cargo.toml` and produce `router_native._router_native`.
- Existing worktree had unrelated modified/untracked files before this checkpoint. The build uses a fresh `%LOCALAPPDATA%\Temp\router-wheel-check-<guid>` scratch directory for `CARGO_TARGET_DIR`, `TEMP`, `TMP`, wheel output and virtual environment; it does not overwrite workspace build outputs or user files.

## Commands and evidence

The repository's Windows recipe in `python/README.md` (section “Reproduce the installed-wheel smoke”) is the basis for this focused run. Exact invocation, with a fresh scratch path substituted:

```powershell
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_TARGET_DIR = "$scratch\target"
$env:TEMP = "$scratch\tmp"
$env:TMP = $env:TEMP
New-Item -ItemType Directory -Force $env:TEMP, "$scratch\wheels" | Out-Null
py -m maturin build --release --locked --offline -j 1 --out "$scratch\wheels"
py -m venv --without-pip "$scratch\venv"
$python = "$scratch\venv\Scripts\python.exe"
py -m pip --python $python install --no-index (Get-ChildItem "$scratch\wheels\*.whl").FullName
& $python -I -c 'import router_native._router_native as native; print(native.__file__)'
$env:PYTHONPATH = "$scratch\venv\Lib\site-packages"
& $python -m pytest -q python/tests/test_native_smoke.py python/tests/test_startup_config.py
```

Build/import/test outcome: **pass** for the focused wheel path. Maturin completed the offline release build and produced `router_native-0.1.0-cp314-cp314-win_amd64.whl` (scratch directory below). Installation with `--no-index` succeeded. Isolated `-I` import printed the installed extension path:

```text
C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef\venv\Lib\site-packages\router_native\_router_native.cp314-win_amd64.pyd
```

Focused tests passed:

```text
python/tests/test_native_smoke.py python/tests/test_startup_config.py
22 passed, 1 skipped in 1.09s
```

The skip is the test suite's Linux-only local-process boundary on Windows. The first combined shell invocation stopped after wheel creation because PowerShell parsed a path-plus-wildcard as an invalid `Get-ChildItem` path (`FullyQualifiedErrorId: DirArgumentError`). No build defect was implicated. Retrying with `Get-ChildItem -Path <wheels-dir> -Filter '*.whl'` completed installation/import. Pytest was then installed into the scratch venv from the locally available pip cache and the focused test command passed. The pytest install was not offline (`pip` used cached artifacts); wheel build and wheel install were offline.

## Scope and gaps

- The intended evidence is a release wheel built offline from the locked Rust dependency graph, installation without index access into a clean venv, isolated native-extension import, and the focused native/startup Python tests only.
- Exact scratch directory: `C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef`.
- Wheel SHA-256: `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB`.
- The two larger Windows network/TLS example smokes (`run_scripted_smoke.py` and `run_routed_smoke.py`) and Rust workspace tests are deliberately not part of this narrow wheel checkpoint.
- No result should be interpreted as Linux coverage, full Windows compatibility, release readiness, or Router Next completion.

## Worktree preservation

- Do not stage or commit pre-existing user changes. Commit only this checkpoint document.
- Generated build artifacts, wheels, logs, and the clean environment belong under the task scratch directory, not the repository.
