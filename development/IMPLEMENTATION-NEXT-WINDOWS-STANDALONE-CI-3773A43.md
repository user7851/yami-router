# Local Windows standalone CI checks: `3773a43`

The local runner verified the commit ID embedded in a Git archive of `3773a4329bb0d83cfa71af3f4856295510687a93` and used the archived sources unchanged. This is a local Windows check against the workflow's commands. No GitHub Actions run or release gate result is claimed.

## Results

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS. |
| Locked standalone Rust build | PASS. |
| Locked Rust workflow tests | PASS: 62 total (3 `router-protocol` unit, 5 Next wire integration, 54 `yami-router` unit), zero failures or ignored tests. |
| Windows Python workflow, 3.14 | PASS: 69 tests and 52 subtests; no skips. The MCP timeout and full first-turn integration tests ran. |
| Minimum Python, 3.11.18 | PASS: `yami.cli` and Next protobuf bindings imported from the installed wheel in a clean venv; `pip check` passed. |
| Negative v1 checks | PASS: the Next client returned `UNIMPLEMENTED`, closed, and made zero v1 Connect calls on the v1-only test endpoint. All three historical entry points exited 1 with the corresponding Next script in the diagnostic. |
| Mocked publisher | PASS: 13/13. |

No failing step, compiler error, or test failure was observed on the first run. The exit code 1 from each historical entry point was expected and asserted.

## Commands and scope

- Formatting: `cargo fmt --all -- --check`, the separate formatting check called for by the migration plan.
- Rust: `cargo build --locked -p yami-router` and `cargo test --locked -p yami-router -p router-protocol`, as in [`windows-ci.yml`](../.github/workflows/windows-ci.yml). The local runner used the pinned installed toolchain, the local Cargo dependency cache in offline mode, `CARGO_BUILD_JOBS=1`, and a scratch target directory. No release or development flags were added.
- Windows Python CI: build a temporary wheel from the archive, install it with `[tools]` and `pytest` in a Python 3.14 venv, verify the MCP and installed-package imports, and run all 11 pytest paths extracted from the archived workflow, with pytest output and temporary directory options for local evidence.
- Minimum Python: install that wheel in a separate Python 3.11 venv and check imports from the installed package as specified in the [migration plan](IMPLEMENTATION-NEXT-MIGRATION-GATE.md). This is an import/dependency check for the base package, not a second `[tools]` suite.
- Publisher: `python -B -m unittest discover -s .github -p test_publish_release.py`, with the workflow's mocked API tests.
- Negative v1: the existing `test_v1_only_endpoint_fails_without_fallback` is part of the 11-file suite. It checks a Next client against a v1-only test endpoint. The historical v1 smoke scripts' standard entry points are also checked for refusal. These are separate from a wire-level check of a v1 client against the production Next router; no dedicated ready-to-run smoke for that direction was found at this revision.

Release ZIP packaging, the three positive smokes, F and load tests were outside the local run. The temporary wheel is a test input required by standalone CI. The local shell is Windows PowerShell; the workflow specifies `pwsh`. The earlier [Windows packaging report](IMPLEMENTATION-NEXT-WINDOWS-RELEASE-F9DBA79.md) remains the evidence for the release ZIP and extracted-binary smokes.

## Evidence

[Runner, logs and hashes](E:/yami-side-work/next-bench-evidence/windows-ci-3773a43/) are stored outside the candidate. `provenance.json` records the archive, workflow, Cargo lock and temporary wheel hashes and the exact workflow test paths. The run used one Windows scratch for the archive, target, venvs, and temporary wheel. `Invoke-StandaloneCI.ps1 -Repository <checkout>` can reproduce the run from a clean evidence directory; its `finally` block checks for scratch-owned processes and removes that scratch.

Windows NT `10.0.26100.0`, Windows PowerShell `5.1.26100.9711`, `x86_64-pc-windows-msvc`, Rust/Cargo `1.100.1`, rustfmt `1.11.0-stable`, CPython `3.14.7` and `3.11.18` x64. Both venvs installed `yami 0.1.1`, `grpcio 1.86.1` and `protobuf 6.33.6`; the 3.14 suite also installed `mcp 2.3.0` and `pytest 9.2.0`. Source archive SHA-256: `52758589fd08c765732ad058a0cb119634319097ec623af2b4b0b690d8b3c912`. The scratch was removed with zero scratch-owned processes remaining. No Linux run, push or tag was performed.
