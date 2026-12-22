# Router Next C-06 candidate checkpoint

## Result

**Closest-evidence peer smoke passed on a mismatched wheel; required exact-wheel
run remains BLOCKED.** The scenario was rerun with the available wheel, whose
SHA-256 is `57F938…`, not the required `C2BA20…`. This is not the requested
same-artifact result and does not change the exact-wheel blocker.

## Requested provenance

- Candidate source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`
- Expected wheel: `router_native-0.1.0-cp314-cp314-win_amd64.whl`
- Expected wheel SHA-256:
  `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7`
- Recorded scratch directory:
  `C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0`
- Wheel path checked:
  `C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl`
- Actual SHA-256: `57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137`

The expected hash was also absent from the other discovered copies:

```text
6B4BD45E4EBA468E37EF55B9BBF57C70769BFA240E61379CCC323A55D87D1E3C  C:\Users\user\AppData\Local\Temp\router-e4-wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl
402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB  C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl
```

## Exact verification command and output

Command:

```powershell
$expected='C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7'; Get-ChildItem -Path "$env:TEMP" -Recurse -File -Filter 'router_native-0.1.0-cp314-cp314-win_amd64.whl' -ErrorAction SilentlyContinue | ForEach-Object { $h=(Get-FileHash $_.FullName -Algorithm SHA256).Hash; "{0}  {1}  MATCH={2}" -f $h,$_.FullName,($h -eq $expected) }
```

Output:

```text
57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137  C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl  MATCH=False
6B4BD45E4EBA468E37EF55B9BBF57C70769BFA240E61379CCC323A55D87D1E3C  C:\Users\user\AppData\Local\Temp\router-e4-wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl  MATCH=False
402B81BB396F3CF7A5AB944FB7CF4B729DF6325EADFFE6C0B03BD4E7821EF1AB  C:\Users\user\AppData\Local\Temp\router-wheel-check-4eb443bb0e6a4a97b29eb0fb8ad6f1ef\wheels\router_native-0.1.0-cp314-cp314-win_amd64.whl  MATCH=False
```

## Successful rerun on available (mismatched) wheel

The rerun used the scratch candidate venv Python below, with `PYTHONPATH`
removed and `NODE_PATH` set to the repository's Node dependencies:

```powershell
Remove-Item Env:PYTHONPATH -ErrorAction SilentlyContinue
$env:NODE_PATH = (Resolve-Path 'development/protocol-conformance/node/node_modules').Path
python development/protocol/conformance/run_node_loopback_smoke.py --disconnect-after-dispatch
```

The shell invoked the command above through
`C:\Users\user\AppData\Local\Temp\router-clean-candidate-fd94ec91d9f84936bdc107bee65368f0\venv\Scripts\python.exe`.
The wheel at the recorded scratch path was re-hashed immediately before the
run and matched the actual SHA-256 recorded above (`57F938…`), not the required
`C2BA20…`. Output:

```text
Node/gRPC C-06 closest evidence: one dispatch side effect, disconnect, no replay
```

The process exited successfully. Provenance is limited: the available scratch
worktree reports source HEAD `f9a637b935036cd90dab17c39630357a303f2aaa` and has
untracked `wheels/`; this does not establish that the installed mismatched
wheel was built from the requested source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`.
The reported artifact hash therefore controls this result; no source-to-wheel
binding is claimed.

## Required caveat

This successful mismatched-wheel Node scenario is only closest executable peer
evidence (one dispatch side effect, disconnect, and no replay observed by this
scenario). It does **not** prove Router reconnect/no-replay behavior: the
scenario does not exercise or observe Router reconnect and cannot establish
that Router itself will not replay. C-06 remains open, and the required
`C2BA20…` exact-wheel run remains blocked.
