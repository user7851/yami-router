# Windows CQ exact-version build

## Progress

Build attempt opened for the exact diagnostic route from `PLAN-NEXT-WINDOWS-CQ-PROBE.md`.

- Scope: diagnostic-only grpcio 1.81.1 / CPython 3.14.7 x64 native CQ timestamp; no shipped dependency or stock artifact changes.
- Source/patch and prior evidence: `E:/next-bench-evidence/windows-rwp-native-62c90bb/` and `E:/yami-side-work/next-rwp-native-62c90bb/`.
- Initial E: free space: 6.53 GiB (2026-12-16); scratch/output will remain task-owned under `E:/yami-side-work/next-cutover-candidate-c1ef066/`.
- Existing feasibility: MSVC 14.51.36231, Windows SDK 10.0.26100.0, CPython 3.14.7; prior build reached 16/1545 Core objects in 62 seconds and did not link.

The build attempt ended without a wheel. No CQ timestamps, serial control, live diagnostic, or runtime evidence was collected.

## Final outcome

- The exact-version build failed while compiling the patched `grpcio 1.81.1` source with MSVC `14.51.36231`; the full log ends with `CompileError`, compiler exit code `1`, and `Failed building wheel for grpcio`.
- Therefore this route does not establish native completion-queue timing and does not justify a Windows product change or release conclusion.
- The task-owned scratch directory was retained temporarily for handoff and is eligible for cleanup after this report is committed. No shipped dependency, stock artifact, candidate source, or push was changed.

## Build launch

- Fresh `grpcio-1.81.1.tar.gz` staged in task scratch and matched the preserved PyPI SHA-256.
- Preserved `grpcio-1.81.1-qpc.patch` applied to the fresh source tree.
- MSVC x64 developer environment configured from Visual Studio 18 Community `VsDevCmd.bat`.
- Documented build-only constraint staged as `setuptools==80.9.0`.
- Full isolated wheel build launched with `GRPC_PYTHON_BUILD_WITH_CYTHON=1`, `GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS=4`, `PIP_NO_CACHE_DIR=1`, and all temporary/output paths under `cq-build-scratch`; transcript: `cq-build-scratch/logs/build-full.log`.
