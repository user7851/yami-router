# Windows CQ compact-build result

## Decision

The local Windows wheel route is closed for this machine. No compact build was launched: retained canonical telemetry already reached the authorized 5.5 GiB free-space floor during Core compilation, before link, and the one available build-only reduction does not provide a defensible fit.

## One footprint-reduction assessment

The canonical invocation used `GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS=4`, `/O2 /W3 /GL`, and the complete setuptools include list. The retained compiler commands contain no `/Z7`, `/Zi`, `/DEBUG`, or explicit PDB output, so disabling debug information is not a real reduction available on this path. The source/build graph also has no exact-version reusable wheel: the only reusable binary is the stock official wheel, which cannot carry the diagnostic QPC patch.

The assessed build-only reduction is `GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS=1`. It can reduce the number of simultaneous compiler temporary/object peaks from four workers to one and preserves the exact `grpcio 1.81.1` sdist, QPC patch, compiler/toolchain, and runtime behavior. It does not remove the extracted source, generated upb/protobuf inputs, the 1,545-object Core graph, the final extension/link image, or wheel staging. No retained telemetry quantifies a larger saving, so it is not credited with one.

The canonical corrected run started with `6,305,210,368` bytes free and was stopped at `5,895,073,792` bytes after about 178.9 seconds, below the `5,905,580,032`-byte (5.5 GiB) floor. Its retained partial source/build tree was already `406,176,514` bytes across 622 files; the result explicitly excludes the remaining 1,529 Core objects, link intermediates, extension output, and wheel staging. Thus the compact strategy has no evidence of fitting the existing reserve. The defensible transfer bound is **at least 6.5 GiB free before launch**, with **8 GiB recommended** to provide link/output headroom; this is a lower bound/recommendation, not a measured completion peak. The existing 5.5 GiB floor was not lowered.

## Reproducible transfer instructions

Use a Windows x64 environment with the same exact-version inputs and at least the bound above. Keep all temporary, build, and wheel paths on the spacious volume:

```powershell
$root = 'E:\cqf-c1ef066'
$scratch = Join-Path $root 'scratch'
$src = Join-Path $scratch 'src\grpcio-1.81.1'
$env:TEMP = Join-Path $scratch 'tmp'
$env:TMP = $env:TEMP
$env:PIP_NO_CACHE_DIR = '1'
$env:GRPC_PYTHON_BUILD_WITH_CYTHON = '1'
$env:GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS = '1'
New-Item -ItemType Directory -Force -Path $src,$env:TEMP,(Join-Path $scratch 'wheels') | Out-Null
tar -xzf (Join-Path $root 'src\grpcio-1.81.1.tar.gz') -C (Join-Path $scratch 'src')
git -C $src apply (Join-Path $root 'patch\grpcio-1.81.1-qpc.patch')
py -3.14 -I -m pip wheel -v --no-deps --build-constraint (Join-Path $root 'build-constraints.txt') --wheel-dir (Join-Path $scratch 'wheels') $src
```

Before accepting a result, verify the sdist SHA-256 `6fa10a767143a5e82e8eaab53918af0cd8909a57a27f8cb2288b80a613ac671b`, patch SHA-256 `72ba93db91d570ca7886e6c6de089ba2f16da8f88bf2b2b73321743e21779e01`, and that the generated extension contains `yami_probe_qpc`/`native_qpc`. If the wheel links, run the already-defined serial and representative worst-cell controls; a proxy or end-to-end timestamp must not be relabeled as pre-GIL CQ timing.

## Evidence and cleanup

Evidence is retained in `development/windows-cq-recovery-evidence-20261216/` and the canonical result, including the exact compiler transcript and footprint facts. The task-owned `cq-build-scratch` source/build/temp/cache was removed after log preservation. No Rust build ran, so no Rust cache was created. Stock artifacts, candidate source, machine-wide configuration, remote state, and push state were untouched.
