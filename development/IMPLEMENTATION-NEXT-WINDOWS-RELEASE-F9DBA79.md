# Windows release packaging preflight: `f9dba79`

The Windows release ZIP, installed wheel, all three release smokes, and the Win32 Unicode/Ctrl+C check passed locally. All 13 mocked publisher tests passed.

| Check | Result |
| --- | --- |
| Release ZIP and `.sha256` | PASS. The checksum named `yami-router-windows-x86_64.zip` and matched its bytes. Exactly `yami-router.exe` and `THIRD-PARTY-NOTICES.txt` were present at the ZIP root; both extracted byte streams matched the inputs. |
| Installed `yami[tools]` | PASS. `yami.cli` imported from the fresh venv's `site-packages`, `mcp.shared.memory` imported, and `pip check` passed. |
| `smoke_router_next.py` | PASS. Next router smoke. |
| `smoke_reconnect_next.py` | PASS. Reconnect and router restart. |
| `smoke_first_turn_next.py` | PASS. Minimal profile: CRLF and an unterminated line at EOF; full profile: history and catalog change. |
| Win32 Console | PASS. Exact `Echo: первая`, matching `first_turn.done`, and observed `CTRL_C_EVENT`. CLI exited 0 in 0.045 s; stderr was empty and the final journal action was `router.stop`. |
| Mocked publisher | PASS. 13/13, using the fake release API. |

## Scope

This is the Windows packaging slice of the [joined runbook](IMPLEMENTATION-NEXT-WINDOWS-JOINED-RUNBOOK.md), run locally against the exact Git archive of `f9dba79e8010868888f9172e3ac68e5c450e7942`. The Windows release build uses the workflow's locked release profile, `x86_64-pc-windows-msvc` and `-C target-feature=+crt-static`, with Cargo's local dependency cache (`--offline`). It uses the archived source unchanged and a wheel built from the same archive. The live checks use the extracted ZIP executable and a fresh venv with the installed wheel and its `[tools]` extra.

The check covers local packaging, the three release smokes, the joined runbook's actual Win32 console probe, and mocked publisher behavior. The full Rust and Python CI suites, a hosted workflow run, and publication are outside this preflight. F, the transfer-order probe and the load matrix were not rerun.

The console probe creates a separate Win32 console and sends `первая` via `WriteConsoleInputW`. It requires exact `Echo: первая` and a matching completed turn, then sends `CTRL_C_EVENT` with the CLI still running and the input queue empty. The shutdown criteria are exit 0, empty CLI stderr, and `router.stop` as the last journal action. The publisher unit tests use a fake API and cover interrupted uploads and retries, a lost publish response, corrupt and conflicting assets, wrong tag revision, and rejected archive/checksum inputs.

## Evidence and reproduction

The [evidence directory](E:/yami-side-work/next-bench-evidence/windows-release-f9dba79/) contains the external runner, local artifacts, per-check logs, provenance, cleanup record and `SHA256SUMS`. To reproduce, use a fresh copy of `Invoke-Packaging.ps1` in an empty evidence directory, and pass `-Repository` the path to a checkout containing the exact commit. The runner checks the archived Git commit ID before building and keeps the build, venv, extraction and test state in one Windows scratch tree.

Windows NT `10.0.26100.0`, Rust/Cargo `1.100.1`, CPython `3.14.7` x64; installed `yami 0.1.1`, `grpcio 1.86.1`, `protobuf 6.33.6`, `mcp 2.3.0`. The installation log includes `pip freeze`. The exact source archive SHA-256 was `4fdb9bf1317f242dcc9af2a9b8d57eab1a7e56e93f100bc8028a931bd568cfcb`. The runner found zero scratch-owned processes and removed the scratch tree. The Windows ZIP, checksum and wheel remain in `artifacts/` for verification. No Linux run, push or tag was performed.

| Artifact | SHA-256 |
| --- | --- |
| `yami-router-windows-x86_64.zip` | `1849b077d9b6d04f92edf144b91060b3c0651720a534eede797e548e5463cfcb` |
| `yami-router-windows-x86_64.zip.sha256` | `dbfc96113faab81489e1152c6c7d71438695a3c58dde6344877cffd4e921efe0` |
| Extracted `yami-router.exe` | `37c3277daa9923749275c599c1ab9c3b9508ee5fe1c00e9c8d0e1a106c2f6607` |
| Extracted `THIRD-PARTY-NOTICES.txt` | `835c8c3459165b262495c5f2fb78c8076638e2fc033caaf92f6702805f26a6cc` |
| `yami-0.1.1-py3-none-any.whl` | `51091824c5090cb0a3417a6e5ecd810c1cec6373ebbb2843bcf17e2d341df2ed` |
