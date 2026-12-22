# RouterLink Next public Python invocation handles subplan

**Status:** focused E2 public-runtime slice; not an E2 or release sign-off.

## Seam selection

The root invocation handle is the nearest missing public seam. `python/router_native/__init__.py` already exposes `CallHandle.invocation_id`, `cancel()`, and `next_update()`, and runtime docs describe the ordered stream ending with a `closed` update. The public class lacked native async iteration despite representing a single invocation and its update stream. This slice does not touch transfer/data files or wire protocol.

## Decisions

- Add async iteration directly to the existing public `CallHandle`, retaining `next_update()` as the primitive and preserving update dictionaries unchanged.
- Iteration yields progress/lifecycle/terminal updates and stops when the `closed` marker is observed. The marker is a stream boundary, not a business update; explicit `next_update()` remains available and unchanged.
- Do not add query/result convenience methods or alter cancellation semantics: results are already carried by terminal update and cancellation remains cooperative.

## Progress and verification

- Implemented `CallHandle.__aiter__` / `__anext__` and a focused fake-native-handle test covering ordered delivery and stop-at-closed behavior.
- Syntax validation: `python -m compileall -q python/router_native/__init__.py python/tests/test_native_smoke.py` passed. This does not execute the test or require the native extension.
- Verification: `python -m pytest python/tests/test_native_smoke.py -q` could not collect because `router_native` was not on the import path. Retrying with `PYTHONPATH=python` also could not collect: the compiled `router_native._router_native` extension is absent from this checkout. The test is therefore added but not executed here.

## Blockers / limits

- Async iteration consumes the one-shot stream; it is not a replayable query interface. Callers needing precise terminal/result semantics may continue using `next_update()`.
- Native lifecycle and wire behavior are unchanged and not re-proven by this Python unit test; no E2 completion claim is made.

## Commit record

- Commit: pending for this scoped code/test/subplan slice; unrelated repository changes are excluded.
