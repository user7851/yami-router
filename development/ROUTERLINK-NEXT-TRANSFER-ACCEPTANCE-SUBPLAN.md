# RouterLink v2: practical transfer acceptance at 64 KiB

## Scope

Own practical acceptance on Windows x64 and Linux x86_64 (`vmssh` when needed), through the actual router and installed Python client. Own transfer correctness fixes if evidence calls for them; leave CI workflow and release packaging changes to their owners.

- [x] Installed candidate source `94202861f8cce252a8f776cc3281e158c6c99b6a`; Windows x64, CPython 3.14.9, Rust toolchain from `rust-toolchain.toml` (1.100.1), fresh wheel `yami-0.2.5-py3-none-any.whl` SHA-256 `39fb8936e41bde410bb9c5a6014b1072a9fb05c1ca5fd1c125fad00bf3c59a0f`, grpcio 1.86.1. Release router SHA-256 `278e170d30b9a0103c791284938131731036a657bd6ba72116fefef7c10b1c0f`. NixOS Linux x86_64 kernel 6.18.66, Python 3.14.10, Rust `1.100.1` selected by repository toolchain, grpcio 1.86.1, protobuf 6.33.6; wheel bytes identical. Corpus manifest SHA-256 `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`.
- [x] Practical installed-client/router F scenarios at explicit 256 KiB, 1 MiB, and 2 MiB upload/result part targets passed on Windows and NixOS Linux using `development/tooling/check_next_transfer_gate.py`. Each run used large distinct A/B note fixtures and verified B commit, EOF abort preserving A, same-Connect Delivery observed before completion of a held snapshot read, held snapshot B and subsequent snapshot A. No runtime fix indicated.
- [x] Same-Connect concurrent publication is deterministically exercised by the gate's snapshot barrier: client sends publish on the still-active Connect while it has received only the first `ResultPart`; the observer commits state and publication fans back to the same generation before final result-part completion. All six large-size cases passed. Repeated abandonment: `check_next_transfer_endurance.py`, 100 cycles per OS at 64 KiB, four 1 MiB deliveries queued each cycle, disconnect observed and A hash readback preserved; generations 3 through 201. This is functional evidence only, not direct server staging/queue resource-bound measurement (tool explicitly reports `server_cleanup=unmeasured`).
- [ ] Practical transfer acceptance is complete for requested size/interleave/abort/commit behavior on both platforms; direct resource-bound evidence for repeated abandoned staging remains unmeasured. No runtime defect observed. Build caches and scratch are to be removed after integration.
- [ ] Integration and cleanup pending.

## Reproduction and evidence

Windows commands (PowerShell, worktree rooted at `C:\Users\user\routerlink-acceptance`):

```powershell
cargo build --release --locked -p yami-router
python development\tooling\generate_next_bench_corpus.py --output-dir .accept-corpus
python -m pip wheel --no-deps --wheel-dir .accept-dist .
# Fresh venv, install generated wheel and grpcio==1.86.1 / protobuf<7.
python development\tooling\check_next_transfer_gate.py target\release\yami-router.exe f --scratch-parent .accept-scratch --corpus .accept-corpus --profile M --part-bytes 262144 --timeout 180
# Repeat with 1048576 and 2097152; endurance runner at 65536, --interruptions 100.
```

Linux ran the same probe scripts/wheel and size flags on the VM with `LD_LIBRARY_PATH` set to its installed GCC runtime. Nix shell attempts were avoided after network failure attempting downloads; native VM Rust/Cargo toolchain built from the transferred checked-out source, and VM native `python3.14` installed the wheel into a fresh venv. The active gate scripts, runtime Python files and protocol source were from the exact source SHA above; only no workflow/docs inputs were involved. During initial Linux setup, grpcio needed the existing `/nix/store/4xqn7w1bzyqq6sbdwsa2kq6718vj9f6g-gcc-16.2.0-lib/lib` runtime path. VM task scratch: `/tmp/routerlink-acceptance-9420286`; remove after final checks.

Keep the checks proportionate; prefer existing tests and compact end-to-end probes. Do not stage, push, tag or publish remotely.
