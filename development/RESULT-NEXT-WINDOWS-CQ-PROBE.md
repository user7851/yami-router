# Windows CQ probe feasibility

## Status

Feasibility phase only; no build, live diagnostic, Linux work, production change, or push performed.

## Early feasibility report

The exact-version diagnostic route is technically prepared but not currently viable for an unattended build slot. The official `grpcio 1.81.1` CPython 3.14.7 x64 wheel contains `cygrpc.cp314-win_amd64.pyd` but no Core import library/PDB and exposes only `PyInit_cygrpc`; the generated QPC patch therefore requires a same-version native rebuild. Prior scratch evidence shows Cython generation succeeded, but the build reached only 16/1545 Core objects in 62 seconds after the compiler-flag workaround, extrapolating to roughly an hour or more before linking. No CQ timestamps or runtime result exist. A dedicated Windows build/OS slot with pre-cached same-version inputs is required before proceeding.

## Feasibility checks

- Toolchain and version evidence: MSVC 14.51.36231, Windows SDK 10.0.26100.0, CPython 3.14.7 x64, grpcio 1.81.1; see `IMPLEMENTATION-NEXT-BENCH-RWP-NATIVE-WINDOWS.md` and preserved evidence.
- Diagnostic patch status: QPC mark generated immediately after `grpc_completion_queue_next` in `nogil`, before `PyGILState_Ensure`; generated C++ was inspected, but patch was never linked or run.
- Stock-wheel route: not linkable for the required Core boundary with available exports.
- Existing build route: build-only setuptools 80.9.0 workaround passed the compiler-flag barrier, but cost was not bounded to a practical short slot.
- Current Windows E: 6.66 GiB free at sampling time; this is not a comfortable margin for the previously observed native build. `py -3.14` reports CPython 3.14.7. `cl.exe` and `link.exe` are not on the current shell PATH, while Windows SDK 10.0.26100.0 is installed; a configured MSVC developer environment is required for any future build.
- No task-owned Rust/other build cache was found in the candidate tree or preserved native evidence directory, so there was nothing safe to remove.

## Decision

Stop before build/live diagnostics. Arrange a Windows build slot and ensure exact-version source/wheel inputs are cached locally; then run only the serial-idle control followed by the approved single worst-cell non-scored run, preserving manifests and marks. No Linux/vmssh action is authorized or needed.
