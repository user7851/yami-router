# Router Next: Wheel Smoke Follow-up

## Windows wheel and focused tests

Observed on 2026-12-22 in the repository working tree with CPython 3.14 and the
existing `python/tests/test_native_smoke.py`:

- The requested wheel exists at
  `%TEMP%\router-e4-wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl`
  (3,026,953 bytes).
- Installed that wheel into `%TEMP%\router-e4-venv` using
  `py -m pip --python <venv python> install --no-index <wheel>`. Pip reported
  the same version was already installed in that environment. Pytest was then
  installed into that venv from the locally available package cache.
- Ran only these tests with the venv interpreter and `-I`:
  `test_call_handle_async_iteration_stops_at_closed_update` and
  `test_routed_router_context_manager_closes_on_startup_failure`.
- Result: **1 passed, 1 failed**. Async iteration passed. The routed test failed
  before entering its expected startup-failure context: constructing
  `RoutedRouter(source, target, "route")` raised
  `ValueError: RoutedRouter requires distinct TLS endpoint names`. Both fixture
  endpoints are different ports on `127.0.0.1`, but this build's validation
  requires distinct endpoint names.

The fixture now uses distinct TLS endpoint names (`source.example` and
`target.example`) while retaining unavailable ports. Verified the focused test
with the installed Windows venv:

`& "$env:TEMP\router-e4-venv\Scripts\python.exe" -I -m pytest -q python/tests/test_native_smoke.py::test_routed_router_context_manager_closes_on_startup_failure`

Result: **1 passed** (0.28s). The test now reaches the expected startup failure
and verifies context-manager cleanup. No production validation was changed.
