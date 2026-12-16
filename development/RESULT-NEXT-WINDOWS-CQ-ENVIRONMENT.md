# Windows CQ environment result

## Outcome

The trailing-space hypothesis is confirmed at the actual setuptools-to-MSVC process boundary. A fresh two-extension control under `E:\cqE-7f3a` recorded the inherited Python environment, ran setuptools 80.9.0, and exercised both C and C++ extensions.

- With `TEMP` and `TMP` equal to `E:\cqE-7f3a\tmp ` (one literal trailing U+0020, length 16), setuptools emitted a normal fully qualified `/FoE:\cqE-7f3a\build-trail\Release\src\cq_env.obj`, but MSVC failed before completing C compilation with `C1083` for its implicit `E:\cqE-7f3a\tmp \_CL_<hash>.ex` path.
- With safe direct child values `TEMP=TMP=E:\cqE-7f3a\tmp-safe` (length 20, no trailing space), the same setuptools invocation compiled and linked both the C and C++ extensions successfully. This proves the failure is not caused by source paths or setuptools `/Fo` output naming.
- Python-side evidence records exact repr, length, and UTF-8 hex for `TEMP`/`TMP`, plus the VS developer environment. The trailing value ends in `20` hex; the safe values do not.

## Evidence

Task-owned retained evidence is under `E:\cqE-7f3a\`:

- `evidence.log` — Python boundary records for both runs.
- `trail.log` — setuptools/MSVC command and the failing implicit `_CL_` path.
- `safe.log` — setuptools/MSVC C and C++ compile/link commands and successful outputs.
- `out-safe\cq_env_c.cp314-win_amd64.pyd` and `out-safe\cq_env_cpp.cp314-win_amd64.pyd` — representative successful diagnostic outputs.
- `setup.py`, `src\cq_env.c`, and `src\cq_env.cpp` — newly created diagnostic-only fixture; no stock source was changed.

The initial fresh invocation without `PYTHONPATH` also recorded `ModuleNotFoundError: setuptools`; it was not used as a compiler result. The rerun reused the existing task-owned `E:\cqL-7f3a\pydeps` staging and did not modify it.

## Decision

The environment cause is proven. A corrected launcher must assign `TEMP` and `TMP` without a trailing separator/space in the child environment before Python starts, and must capture their exact values/lengths. Do not infer that fixing `/Fo` alone is sufficient: MSVC’s implicit `_CL_` response/intermediate path is independently sensitive to the inherited temp value.

No grpcio build, CQ timing, serial-idle control, worst-cell diagnostic, Rust build, stock source edit, official artifact change, machine-wide configuration change, or push was made. The exact-version build remains blocked by the previously recorded disk reserve and is outside this environment-control slot.

## Cleanup

After evidence capture, task-owned `build-trail`, `build-safe`, `out-trail`, `tmp`, and `tmp-safe` directories were removed. The compact logs, fixture sources, and successful diagnostic outputs were retained for handoff.
