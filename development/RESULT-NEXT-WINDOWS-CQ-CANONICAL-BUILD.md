# Windows CQ canonical build result

## Outcome

The canonical grpcio build path was identified and exercised with the verified sdist and QPC patch. The build reached the real setuptools/MSVC Core compilation stage using grpcio's own include list, but was stopped at the authorized E: free-space cutoff before link. No wheel was produced and no CQ runtime control was run.

## Canonical input path

The exact `setup.py` defines the generated include roots as:

- `src/core/ext/upb-gen`
- `src/core/ext/upbdefs-gen`

The missing header is therefore resolved as:
`src/core/ext/upb-gen/src/proto/grpc/channelz/v2/channelz.upb.h`.

The canonical extracted sdist contained that header and the generated inputs: `upb-gen` contained 546 files / 11,474,190 bytes and `upbdefs-gen` contained 332 files / 2,345,061 bytes. The earlier direct probe had omitted the generated-root-relative `src/proto` path; this was an incomplete probe include path, not an absent generated artifact.

The actual setuptools compiler command captured in `E:\cqf-c1ef066\logs\canonical-wheel-build-2.log` used grpcio's complete include set, including `-Isrc\\core\\ext\\upb-gen`, `-Isrc\\core\\ext\\upbdefs-gen`, bundled Abseil, UPB, c-ares, RE2, BoringSSL, utf8-range, xxHash, zlib, Python 3.14, MSVC, and Windows SDK roots. This confirms the canonical path was active rather than manually reconstructed.

## Bounded build

Command, from the canonical extracted sdist root:

```text
py -3.14 -I -m pip wheel -v --no-deps --build-constraint E:\yami-side-work\next-cutover-candidate-c1ef066\cq-build-scratch\build-constraints.txt --wheel-dir E:\cqf-c1ef066\canonical-wheels .
```

Runtime environment used task-owned E: `TEMP`/`TMP`, `PIP_NO_CACHE_DIR=1`, `GRPC_PYTHON_BUILD_WITH_CYTHON=1`, and `GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS=4`. The declared cutoff was 180 seconds and an E: free-space floor of 5,905,580,032 bytes (5.5 GiB).

The corrected invocation started the actual wheel build, completed metadata, entered the Core compile stage, and emitted real MSVC commands. It was stopped at 178.9 seconds when free space reached 5,895,073,792 bytes, below the floor. The monitor observed free space falling from 6,305,210,368 bytes to the cutoff; no wheel appeared in `canonical-wheels`. The captured compile command shows canonical `/I` arguments and successful compilation progress, with warnings but no first source/include error before the cutoff.

The run consumed approximately 410 MiB in the retained source/build tree at the last measurement (`406,176,514` bytes across 622 files), in addition to temporary/compiler working files. This is an observed bounded-build delta, not a complete-build requirement; the process was stopped before all 1,545 Core units, link, and wheel staging.

## Cleanup and decision

The task-owned canonical extraction, `pyb` build output, wheel staging, temporary directory, and build dependency/cache material were removed after logs were captured. The verified sdist, patch, launcher, cutoff/monitor logs, canonical build transcript, and footprint evidence remain under `E:\cqf-c1ef066`. No Rust build ran. No stock source, machine-wide configuration, official wheel, unrelated file, remote, or push was touched.

The canonical prerequisite is closed. A complete wheel still requires a materially larger E: reserve than this slot provides, because the authorized cutoff was reached during compilation before link; CQ controls remain unrun.
