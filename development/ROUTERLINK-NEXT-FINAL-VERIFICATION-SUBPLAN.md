# RouterLink v2: candidate reproducibility and remaining platform checks

Build on the archived Windows and NixOS packaging evidence from `36a670f`; practical transfer verification is separate. Record command-level evidence and classify any uncovered cases without duplicating checks that already establish the same behavior for unchanged inputs.

- [x] Regenerate Python bindings with the documented pinned generator from a clean checkout. Compare Git blob contents after normal checkout normalization and inspect any semantic difference. If documentation or generated output is wrong, make the smallest reproducible correction and verify the installed client's wire tests.
- [x] Complete the local standalone Python profile on both platforms, including MCP, launcher behavior and negative-v1 checks. Establish a repeatable Windows console check and report headful access limitations. Reuse existing current-checkout test/smoke coverage where it verifies the same behavior.
- [x] Establish release-build compatibility on Ubuntu 24.04 or a faithful equivalent where available locally. If there is no usable equivalent, retain NixOS results and delineate the exact Ubuntu work required on an authorized runner. Do not publish a tag to obtain preflight runs.
- [x] Record the candidate SHA, changed verification inputs and remaining exact-SHA Actions/runner requirements. Commit findings and any necessary fixes in an isolated worktree, integrate them into local `main`, verify integration, and remove the working branch and task-owned build caches.

Use local and public read-only resources. Remote staging, dispatch, pushes, tags and publication require separate authorization.

## Verification record

Candidate checkout: `7591d81ffea25ba9e23f9ad68feb721950a392b6` (`7591d81`). No production source, IDL, generated file, workflow, or packaging file required correction.

### Pinned bindings regeneration

In a clean worktree from the candidate SHA, a task-owned venv was created at `%TEMP%\routerlink-bindings-venv` and the documented generator was installed:

```powershell
python -m venv $env:TEMP\routerlink-bindings-venv
& $env:TEMP\routerlink-bindings-venv\Scripts\python.exe -m pip install grpcio-tools==1.81.1
New-Item -ItemType Directory $env:TEMP\routerlink-bindings-venv\generated
& $env:TEMP\routerlink-bindings-venv\Scripts\python.exe -m grpc_tools.protoc `
  -I development/protocol --python_out $env:TEMP\routerlink-bindings-venv\generated `
  development/protocol/router_link_next.proto
```

The first invocation omitted the scratch output directory and failed before writing output; the corrected command above succeeded. The generated file and tracked `python/yami/router_link_next_pb2.py` were compared after `CRLF -> LF` normalization: `normalized_equal=True`, normalized SHA-256 `154570fd7616727dab2025668fd8b90ea44cb0af79c13e595d91092c4ee884d3` for both. The serialized descriptors were also byte-identical (`descriptor_equal=True`). Git-blob SHA-256 values, read with `git -c core.autocrlf=false show`, were IDL `cbc9c4bc71d722a9dcdc194d897e256742eb9d8a8c311dd52055aca59151f40b` and binding `efe4114e75eab2b02e71a47f44965b444aa76ff6a6cf5b6dee5907b0ea5f3aaa`. There is no semantic or normalized-content drift; no correction was made.

### Windows installed standalone profile

Using a fresh venv `%TEMP%\routerlink-win-profile`, `python -m pip install '.[tools]' pytest` built and installed `yami-0.2.5-py3-none-any.whl`; `yami` imported from `...\Lib\site-packages\yami\__init__.py`. Runtime versions were CPython 3.14.7, `yami==0.2.5`, `grpcio==1.86.1`, `protobuf==6.33.6`, and `mcp==2.4.0`. The documented full suite command passed: **69 tests, 52 subtests**.

The isolated Cargo target `%TEMP%\routerlink-final-cargo` was used for `cargo build --locked -p yami-router` and `cargo test --locked -p yami-router -p router-protocol`: **5 router-protocol tests and 49 yami-router tests passed** (one pre-existing dead-code warning). From a smoke directory containing only `python/smoke_*.py` and `python/examples`, with the installed venv interpreter and the matching debug binary, all three passed:

```powershell
python smoke_router_next.py <target>\debug\yami-router.exe       # Next exchange/ACL/call/deadline/restart/owner exit
python smoke_reconnect_next.py <target>\debug\yami-router.exe  # generation/subscription/state/restart
python smoke_first_turn_next.py <target>\debug\yami-router.exe # minimal CRLF/EOF and full MCP/history/catalog
```

The binary SHA-256 was `7c0c9a11c6c6e59d05ac1a7d5bdb92559696c61c14518938f8361b876c77513d`. The current test suite's negative-v1 check passed as part of the 69 tests (`test_v1_only_endpoint_fails_without_fallback`); it asserts the v1 method is `UNIMPLEMENTED` and no v1 handler receives a request. The previously committed live Windows v1-negative record remains useful for production-listener wire evidence, but is not falsely relabeled as this SHA's live external probe.

The repeatable headful console procedure is the one in `development/IMPLEMENTATION-WINDOWS-CONSOLE-CHECK.md`: launch a dedicated Win32 console (`CREATE_NEW_CONSOLE`), verify `GetConsoleMode`/same-console process membership, send Unicode through `WriteConsoleInputW`, then send `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)` while stdin is a console (not a pipe). The existing Next console result records the equivalent v2 run: exact `Echo: первая`, Ctrl+C observed, exit 0, and final `router.stop`. This OpenWork execution environment did not expose the external Win32 console driver, so the current candidate's local run is correctly classified as **headless/pipe only**, not headful evidence. The three smoke first-turn profiles above are pipe-based.

### Linux / Ubuntu qualification

`wsl --list --quiet` reported that no WSL distribution is installed. The only reachable local VM, queried read-only with `vmssh status` and `/etc/os-release`, is **NixOS 27.05**, kernel 6.18.66. It is not a faithful Ubuntu 24.04/FHS/glibc release-build environment, so no network, privilege, or VM configuration changes were made and no duplicate NixOS build was run. Existing NixOS native release evidence from `36a670f` remains valid only as NixOS evidence.

The exact authorized Ubuntu 24.04 runner work still required is the already documented Linux workflow sequence: checkout this exact SHA; use Python 3.14; allocate a task-specific `CARGO_TARGET_DIR`; run `python -m pip wheel --no-deps --wheel-dir <wheels> .`, install `<wheel>[tools]` and pytest, verify `import mcp.shared.memory; import yami`; run `rustup toolchain install --no-self-update`, `cargo build --locked -p yami-router`, `cargo test --locked -p yami-router -p router-protocol`, the full listed pytest suite, mocked publisher tests, and the three installed-wheel smokes. For release qualification additionally run `cargo build --release --locked -p yami-router`, stage/extract the Ubuntu tarball, and record executable/archive/checksum and installed-wheel provenance. This remains a real runner blocker, not an assertion of Ubuntu compatibility from NixOS.

### Remaining exact-SHA requirements

This local record changes no verification inputs and makes no release-signoff claim. Exact-SHA GitHub Actions Linux (`ubuntu-24.04`) and Windows (`windows-2025`) standalone successes are still required; each must record the actual head/checkout SHA, run ID, conclusion, and artifacts. The full transfer/default matrix, live-F cases, boundary/endurance checks, and release archive/publisher gates remain separate acceptance requirements from the controlling preflight. No remote auth, dispatch, push, tag, publication, or network publisher call was performed.
