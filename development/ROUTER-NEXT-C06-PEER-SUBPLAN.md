# C-06 peer disconnect/no-replay subplan

## Scope and limitation

The Node ModuleLink fixture has an executable `--disconnect-after-dispatch`
scenario. It waits for the actual Invocation frame (the barrier), increments a
peer-side side-effect counter exactly once, then ends Connect without sending a
Terminal. The focused assertion checks the one observed invocation, one side
effect, one Connect and a closed stream; this is **closest executable evidence,
not C-06 conformance**.

The current client API only exposes `RouterInstance.invoke`; it does not expose
the Connect writer or a test barrier between writing an Invocation and peer
receipt. The protocol also has no module-to-router dispatch acknowledgment
(`Accepted` is Router-to-module). Consequently this fixture cannot distinguish
the Router's internal dispatch decision from the peer's receipt, nor pause
exactly after dispatch while guaranteeing the request is in flight. It cannot
prove retry policy or no replay across a reconnect because the Router exposes
no reconnect control/observation in this fixture. In particular, peer close
before Terminal is not proof that the Router reconnects or that it does not
replay. No IDL semantics were changed.

## Evidence

Earlier focused command attempted from repository root:

```powershell
python -B development/protocol/conformance/run_node_loopback_smoke.py --disconnect-after-dispatch
```

The base interpreter and repository `.venv` were blocked by
`ModuleNotFoundError: No module named 'router_native'` at import time. With the
installed wheel interpreter, setting `PYTHONPATH=python` also failed before
the Node peer started because the source package shadowed the installed wheel:
`ModuleNotFoundError: No module named 'router_native._router_native'`. Do not
set `PYTHONPATH` to the source package for this installed-wheel check. Python
syntax validation passed with:

```powershell
python -m py_compile development/protocol/conformance/loopback_checks.py development/protocol/conformance/run_node_loopback_smoke.py
```

The shared parser retains its historical two-value return, keeping the Python
runner's call path unchanged; the Node runner reads its scenario flag directly.

Focused installed-wheel run from repository root (PowerShell):

```powershell
Remove-Item Env:PYTHONPATH -ErrorAction SilentlyContinue
$env:NODE_PATH = (Resolve-Path 'development/protocol/conformance/node/node_modules').Path
& "$env:TEMP\router-e4-venv\Scripts\python.exe" development/protocol/conformance/run_node_loopback_smoke.py --disconnect-after-dispatch
```

Output and exit status:

```text
Node/gRPC C-06 closest evidence: one dispatch side effect, disconnect, no replay
exit code: 0
```

This is a passing closest-evidence fixture run, not proof of production Router
reconnect or no-replay behavior. With a compatible installed wheel and Node
dependencies, the expected success line is:

```text
Node/gRPC C-06 closest evidence: one dispatch side effect, disconnect, no replay
```

The harness's assertions are the evidence: `connections == 1`,
`invocations == 1`, `side_effects == 1`, the observed invocation ID matches the
client handle, and the stream ended. This is a bounded transport fixture and
does not establish production Router reconnect, retry, or no-replay behavior;
peer close before Terminal is not proof of those semantics.
