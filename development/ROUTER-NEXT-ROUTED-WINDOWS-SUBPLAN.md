# Router Next routed-router Windows wheel subplan

## Scope

Run only the narrow routed-router lifecycle smoke using the fresh installed-wheel
environment documented by `development/ROUTER-NEXT-WINDOWS-CHECKPOINT.md`. This
is not a broad test run or release sign-off.

## Source and wheel identity

- Test-checkout source SHA at execution time: `7aa8214a0b3dcd441d370008f6c010564f175ff3`
  (`Record C-06 installed-wheel smoke result`).
- The checkpoint's wheel was built from source HEAD
  `fdc934663a12f60547087cc156cf6506918be651` (`464f7ba Test route update
  shutdown drain ordering`). This is distinct from the test checkout SHA above;
  the installed wheel must not be represented as having been built from
  `7aa8214`.
- Scratch environment: `C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef`.
- Wheel: `router_native-0.1.0-cp314-cp314-win_amd64.whl`.
- Wheel SHA-256: `402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB`.
- The test imports the installed wheel from the scratch venv, not the source
  checkout. The checkpoint verified the extension path as:
  `C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef\venv\Lib\site-packages\router_native\_router_native.cp314-win_amd64.pyd`.

## Test selection

The requested `python/tests/test_routed_router.py` does not exist in this
checkout. The routed lifecycle test is located in
`python/tests/test_native_smoke.py`:
`test_routed_router_context_manager_closes_on_startup_failure`.

Exact command run from the repository root, using the checkpoint's installed
wheel venv:

```powershell
$python = "$env:LOCALAPPDATA\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef\venv\Scripts\python.exe"; & $python -I -m pytest -q python/tests/test_native_smoke.py::test_routed_router_context_manager_closes_on_startup_failure
```

Exact result:

```text
.                                                                        [100%]
1 passed in 0.28s
```

The test exercised unavailable distinct source/target peers, verified the
expected startup failure, and confirmed that closing after the async context
manager's startup cleanup remains safe. No routed network/TLS fixture or broad
suite was run.

## Conclusion and limits

The focused routed-router lifecycle smoke passed against the installed Windows
wheel. This result is evidence for that one lifecycle path only. It does not
validate the missing `test_routed_router.py` path, longer routed TLS/network
smoke, Rust workspace tests, Linux behavior, or release readiness.
