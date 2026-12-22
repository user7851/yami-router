# Router Next: Python Native Wheel Reproducibility (E4)

## Finding and decision

`pyproject.toml` selects maturin, points it at `crates/router-python/Cargo.toml`, sets `module-name` to `router_native._router_native`, and includes the Python package from `python/`. The Rust library is named `_router_native` and exports the matching PyO3 module initializer. `python/router_native/__init__.py` imports that extension directly. These names and paths agree; no naming/package defect was found.

The source package is not itself a native build: adding `python` to `sys.path` does not produce the extension. Importing the facade before building/installing a wheel fails. The fix is to make this prerequisite explicit and add a minimal build/install/import check ahead of the longer end-to-end workflow. No pure-Python fallback is appropriate: it would mask a missing native installation and cannot implement the API.

## Environment and exact evidence

- Windows (`win32`), PowerShell, repository root `C:\Users\user\OpenWork Chat`.
- CPython 3.14.7 64-bit, launched with `py`.
- `maturin` imports from `C:\Users\user\AppData\Local\Python\pythoncore-3.14-64\Lib\site-packages\maturin`.
- Existing repository Cargo target artifacts are present. The build below requests locked/offline operation; this does not establish availability of dependencies on a clean machine.

Pre-build command:

```powershell
py -c "import sys; sys.path.insert(0, 'python'); import router_native; print(router_native.__file__)"
```

Result: exit 1, `ModuleNotFoundError: No module named 'router_native._router_native'` at `python/router_native/__init__.py` line 18.

Build command and result:

```powershell
py -m maturin build --release --locked --offline -j 1 --out "$env:TEMP\router-e4-wheels"
```

Succeeded: maturin built `router_native-0.1.0-cp314-cp314-win_amd64.whl` for CPython 3.14; Cargo release compilation completed in 5m 14s.

Post-build validation to run if the build succeeds:

```powershell
$smoke = Join-Path $env:TEMP 'router-e4-venv'
py -m venv --without-pip $smoke
$python = Join-Path $smoke 'Scripts\python.exe'
py -m pip --python $python install --no-index (Get-ChildItem "$env:TEMP\router-e4-wheels\router_native-*.whl").FullName
& $python -I -c "import router_native._router_native as native; print(native.__file__)"
```

The install/import validation above was run and succeeded:

```text
Processing C:\Users\user\AppData\Local\Temp\router-e4-wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl
Successfully installed router-native-0.1.0
C:\Users\user\AppData\Local\Temp\router-e4-venv\Lib\site-packages\router_native\_router_native.cp314-win_amd64.pyd
```

The native module imports in isolated mode (`-I`) from a clean venv installed from the local wheel. `cargo metadata --no-deps --format-version 1` recognizes the `router-python` package and `_router_native` `cdylib` target at `crates/router-python/src/lib.rs`. The README adds a Linux minimal wheel install/import path and keeps the broader Linux smoke distinct; existing Windows full-smoke commands are unchanged.

## Focused installed-wheel tests

On 2026-12-22, used `%TEMP%\router-e4-venv` and ran only:

```powershell
& "$env:TEMP\router-e4-venv\Scripts\python.exe" -I -m pytest -q `
  python/tests/test_native_smoke.py::test_call_handle_async_iteration_stops_at_closed_update `
  python/tests/test_native_smoke.py::test_routed_router_context_manager_closes_on_startup_failure
```

The initial two-test run gave `1 passed, 1 failed in 0.12s`: the routed test
failed at construction because both endpoints used hostname `127.0.0.1`. The
focused fixture was corrected to use distinct TLS endpoint names
(`source.example:1` and `target.example:2`), leaving the peers unavailable.
Then ran only the routed test:

```powershell
& "$env:TEMP\router-e4-venv\Scripts\python.exe" -I -m pytest -q python/tests/test_native_smoke.py::test_routed_router_context_manager_closes_on_startup_failure
```

Exact result: `1 passed in 0.28s`. The expected startup failure and cleanup
path was reached. No production validation or unrelated tests were changed.

## Remaining blocker / claims

The documented Windows path is validated through wheel build, local install, and isolated native import on this environment. This is not evidence that the longer TLS/loopback smoke, broad test suite, Linux path, or clean-machine offline dependency availability was validated. No broad suite was run for this workflow correction.
