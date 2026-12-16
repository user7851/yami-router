# Windows CQ recovery result

## Outcome

The exact-version diagnostic route remains blocked. No `grpcio 1.81.1` / CPython 3.14.7 x64 diagnostic wheel linked, so no native completion-queue timestamp, serial idle control, or worst-cell comparison was collected. This does not justify a product change or a release conclusion.

## Evidence and diagnosis

- The retained `build-response-fix.log` shows MSVC `14.51.36231` invoking `cl.exe` successfully, then failing on the first patched retry with C1083 while opening the compiler intermediate-code file (`_CL_...ex`). The failing command uses the task's deeply nested E: path; the `/Fo` argument is also emitted as a path with the drive prefix lost (`yami-side-work\...`), making this an invocation/path-environment failure rather than a C/C++ diagnostic.
- The prior full transcript and the response-fix transcript were archived before cleanup under `development/windows-cq-recovery-evidence-20261216/logs/`. The preserved source SHA record remains alongside the archived logs.
- A bounded control using the same installed MSVC toolchain and an explicit short E: scratch path (`E:/cq-recovery-c1ef066-probe`) compiled a grpcio zlib C source successfully (`cl.exe` exit 0; `a.obj` 6,249 bytes). This confirms the compiler/toolchain can compile the source class when the invocation has a short, explicit output path.
- The first control attempt initially lacked zlib's local include directory and failed on `zutil.h`; after adding that include path, it succeeded. This was a probe setup correction, not a source or toolchain failure.

## Limits and cleanup

The short-path control bounds the actionable failure but does not prove that a full rebuild would complete; rebuilding 1,545 objects was not justified with only about 4.37 GiB free and no corrected, verified build launcher available. The exact build route is therefore stopped at the compiler-invocation blocker.

Task-owned `pip-cache`, source/build intermediates, temporary files, and wheel output were removed from `cq-build-scratch` after the logs were archived. The retained log files and provenance metadata were not removed. No Rust build was used, so no Rust cache cleanup was required. Existing dirty source files and unrelated worktree files were preserved.

