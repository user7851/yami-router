# Linux allocator control

Status: resumed and closed as blocked; no new workload was launched.

## Scope and provenance

This task replaced the rejected ReadSpool result. It did not authorize another spool run or candidate/machine changes. The intended control was a per-router-process glibc startup setting on the exact held 1 MiB Linux workload, with the default environment as control. The selected independent follow-up after the already-settled arena slice was:

```text
GLIBC_TUNABLES=glibc.malloc.tcache_count=0
```

The hypothesis was that disabling the per-thread tcache could reduce retained anonymous RSS at the cost of allocator/free latency. The setting would have been diagnostic-only and reversible at process exit; the original default was an unset `GLIBC_TUNABLES` environment.

Held release provenance, verified from the preserved report and manifest, is:

| Artifact | SHA-256 |
| --- | --- |
| Source archive | `4a9d42d6090262c3c40a5d92f0fe4f18634ad109e04993ff30bf9cc3d2e83277` |
| Release ELF | `7a5ed936cb6b875dda3052fdaa113ea053f7141919caab37ce4c282283ad261c` |
| Wheel | `28aa57e3177e2256baaa40b20c3d718cb9c5f30426cef2bc7116bdb115233124` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Evidence manifest | `64940d7faa44faac90e1a61234085469683daf6c769256ed1e1c774d58ce9ac7` |

The evidence root is `E:/yami-side-work/next-bench-evidence/linux-release-2580697/`. Its `SHA256SUMS` covers 101 preserved files, including the prior allocator-control raw rows and the exact driver/tooling. The evidence report identifies Linux 6.18.66, glibc 2.44, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5, Rust/Cargo 1.102.0-nightly, UDS, seed/order 42, and 1 MiB server/client result parts.

## Prior control audit

The held `arena-probe` is not silently reused as a successful control. It used the same plain release artifacts and `GLIBC_TUNABLES=glibc.malloc.arena_max=1`, but disconnected during warmup at 8.029755 s. It completed 649 ACKs, 717 deliveries, 8 reads and 10 writes before stopping; the default arm completed a different amount of work. The observed lower anonymous RSS in the first 8 seconds therefore cannot be attributed at matched work. The prior report correctly excludes it from the gate and makes no production recommendation.

## Resume checks

`vmssh status` succeeded before inspection: Linux 6.18.66, root disk 52G total / 42G used / 7.6G free. Remote inspection found no surviving router/driver/Cargo/rustc process, benchmark socket, or task-owned `yr.*` directory. The prior cleanup log records `/tmp/yr.QIorkLLB` absent after its run.

The held evidence directory has raw results, scripts, hashes, and summary files, but no runnable `target/release/yami-router`, `wheels/*.whl`, corpus directory, or venv. The VM likewise has no matching held ELF/wheel/corpus. A new Rust build would be required to recreate the ELF; that would not reuse the exact held artifacts and would require new build provenance. No build was started, so no task-owned Rust cache was created and no cache cleanup was necessary in this resumed pass.

## Decision

No independent `tcache_count=0` scored control was run. This is an artifact-availability blocker, not a result. The next valid action is to arrange a new exclusive Linux slot with the exact held ELF, wheel, corpus, driver/runtime, and their hashes staged (or explicitly authorize a fresh reproducible rebuild), then run only the selected per-process setting against the held default using the same 1 MiB workload. Do not repeat ReadSpool or the already-invalid arena slice.

No candidate files, machine environment, or release defaults were changed. No push was performed.
