# Windows CQ launcher result

## Outcome

The bounded setuptools launcher control did not produce a wheel. It did, however, reproduce the native invocation blocker with a short E: scratch and establish the remaining hard requirement: fixing `/Fo` alone is insufficient because MSVC's implicit `_CL_*.ex` response/intermediate path is still malformed. The exact-version grpcio build remains stopped; no CQ timestamps, serial control, or worst-cell diagnostic were collected.

## Restart checkpoint

- Checked after the OpenWork restart on 2026-12-16. No `cl.exe`, `grpcio`, `setup.py build`, or `build_ext` process survived; the only matching processes were the inspection PowerShell commands. No duplicate build was started.
- Preserved task-owned scratch: `E:\cqL-7f3a\` (about 10.5 MB), including `build.log`, `build2.log`, `invocations.log`, `pip-install.log`, and the isolated setuptools dependencies. Existing recovery logs and candidate files were not overwritten.
- E: free space at the checkpoint: 6.50 GiB. Prior evidence remains 1,545 Core objects, about one hour or more, and only about 4.37 GiB free in the earlier attempt; a full build was therefore not viable under the reserve requirement.
- No Rust build was run; no Rust cache cleanup was required.

## Bounded controls

The probe sources were newly created only in `E:\cqL-7f3a\src\mini\` and contain one C and one C++ translation unit. The isolated launcher used setuptools 80.9.0 staged under `E:\cqL-7f3a\pydeps\`, Visual Studio `VsDevCmd.bat -arch=x64 -host_arch=x64`, and CPython 3.14.7. No machine-wide package or configuration was changed.

1. `TEMP=E:\cqL-7f3a\tmp`, `TMP=E:\cqL-7f3a\tmp`, `PYTHONPATH=E:\cqL-7f3a\pydeps`, then `python setup.py build_ext --build-temp E:\cqL-7f3a\build --build-lib E:\cqL-7f3a\out --inplace`.
   - Setuptools emitted a fully qualified `/FoE:\cqL-7f3a\build\Release\cqL-7f3a\src\mini\probe.obj`.
   - MSVC failed before completing the C/C++ representative build: `C1083`, implicit `E:\cqL-7f3a\tmp \_CL_<hash>.ex` (stray space / malformed intermediate path).

2. Same command with `TEMP=E:\cqL-7f3a`, `TMP=E:\cqL-7f3a`, and build output under `build2`/`out2`.
   - Setuptools again emitted a fully qualified `/FoE:\cqL-7f3a\build2\Release\cqL-7f3a\src\mini\probe.obj`.
   - MSVC again failed with `C1083`: `E:\cqL-7f3a \_CL_<hash>.ex` (stray space remains even at the short root).

The exact compiler argument records are in `E:\cqL-7f3a\invocations.log`; command transcripts are `build.log` and `build2.log`. These controls show the source/output path is short and drive-qualified, but the compiler's implicit `_CL_` file path is not usable. A viable future launcher must explicitly control or eliminate that MSVC response/intermediate-file path (and verify it in the captured command environment) before any full grpcio build is attempted.

## Decision and cleanup

Do not run the bounded full build with 6.50 GiB free. Do not run serial idle or worst-cell diagnostics because no diagnostic wheel linked. Keep the short-control logs and prior archived recovery logs for handoff; task-owned scratch remains isolated and contains no candidate or official wheel. No source, official wheel, dependency version, machine-wide configuration, or push was changed.
