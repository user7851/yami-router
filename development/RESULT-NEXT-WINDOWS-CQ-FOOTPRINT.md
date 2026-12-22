# Windows CQ exact-input footprint result

## Outcome

The exact public input was restored and verified, the diagnostic patch applied cleanly, and real compiler qualification was completed on Windows. The full diagnostic wheel was not launched: the remaining source-generation/build graph was not qualified and only `6,297,964,544` bytes were free on E:. No CQ runtime timestamps or wheel were produced.

## Exact inputs

- Package: `grpcio 1.81.1`, public PyPI sdist `grpcio-1.81.1.tar.gz`.
- Original index route: `https://pypi.org/simple/grpcio/`; file URL attempted/resolved: `https://files.pythonhosted.org/packages/source/g/grpcio/grpcio-1.81.1.tar.gz`.
- Retrieved with `py -3.14 -m pip download --no-deps --no-binary=grpcio --dest E:\cqf-c1ef066\src grpcio==1.81.1`.
- SHA-256: `6fa10a767143a5e82e8eaab53918af0cd8909a57a27f8cb2288b80a613ac671b` (matches archived `pypi-sha256.txt`). Size: `13,026,582` bytes.
- Patch: `E:\cqf-c1ef066\patch\grpcio-1.81.1-qpc.patch`, SHA-256 `72ba93db91d570ca7886e6c6de089ba2f16da8f88bf2b2b73321743e21779e01`, size `2,468` bytes. `git apply --check` and apply both completed cleanly from the extracted sdist root.

## Actual qualification and footprint

- Extracted sdist: `5,405` files, `79,223,724` bytes.
- Cython `3.1.1` generated patched `cygrpc.cpp` successfully (exit 0), `8,696,621` bytes; generated output contains `yami_probe_qpc` and `native_qpc`.
- Actual MSVC representative Core unit: `third_party/zlib/zutil.c`, compiled with MSVC 14.51.36231 x64, short child `TEMP`/`TMP=E:\cqf-c1ef066\tmp-compile`, exit 0; `zutil.obj` is `2,955` bytes.
- Direct compile of patched `cygrpc.cpp` reached source resolution but stopped because the normal grpc build generation had not produced `src/proto/grpc/channelz/v2/channelz.upb.h`. This is a bounded generation prerequisite, not a claimed compiler failure.
- At measurement: E: free `6,297,960,448` bytes. The measured lower bound for retained source plus generated C++ plus one representative object is `87,923,300` bytes, excluding generated protobuf/upb files, all Core objects, link intermediates, Python extension output, wheel staging, and peak duplicate/temp copies. It is not a complete-build allowance.

Evidence and logs are retained under `E:\cqf-c1ef066`: `src\grpcio-1.81.1.tar.gz`, `patch\grpcio-1.81.1-qpc.patch`, `generated-cygrpc.cpp`, `logs\download.txt`, `logs\sdist-sha256.txt`, `logs\cython-generate.txt`, `logs\msvc-qualification.txt`, `logs\msvc-zutil.txt`, and `logs\footprint.json`. The runnable child-temp launcher is [windows-cq-footprint-launcher.ps1](windows-cq-footprint-launcher.ps1).

## Cleanup and decision

Task-owned extracted source, Cython dependency staging, object output, and temporary directories were removed after measurement. The exact sdist, patch, launcher, generated output, logs, and verified evidence remain. No Rust build ran, so no Rust cache was created. No stock source, machine-wide configuration, official wheel, unrelated file, remote, or push was touched.

The full wheel and CQ controls remain blocked by the missing normal generated-protobuf stage plus insufficient quantitative peak allowance for a 1,545-object build on this slot. The result supersedes the old 16-object estimate with measured input and actual-unit data, but does not claim a complete-build footprint.
