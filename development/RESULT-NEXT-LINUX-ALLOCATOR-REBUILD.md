# Linux allocator rebuild and tcache control

Status: complete. A fresh reproducible same-build diagnostic A/B ran successfully on the exclusive Linux VM. No candidate files, machine defaults, or release settings were changed; no push was performed.

## Provenance and execution

The rebuilt base was the pinned clean source `15a84c4575d875689d16c29ed36b3d418559350b` from `source-base-15a84c4.tar.gz`. The build used the source lockfile, `cargo build --locked --release -p yami-router`, one Cargo job, the VM's Rust 1.100.1/Cargo 1.100.1, and the documented libstdc++ loader directory. The initial offline attempt failed because `prost` was not cached; the authorized locked network retry completed. The source and runtime inputs were identical across both arms.

| Input | SHA-256 |
| --- | --- |
| Source archive | `6d793a12638684a03124e6d91c16e5dd5c4c2601e3c468f13c01a747299b2edb` |
| Rebuilt ELF | `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad` |
| Wheel | `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d` |
| Corpus archive | `2e4f6295c91a5b80c52465b25d57bb71834f9d8f962b50497bb8b1e5cabeb65f` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Raw evidence archive | `f1a0f924a0cd36cb5c53449e73208abe27d9425dc910554dd62ac70d412539ce` |

Runtime verification passed with Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5, Linux 6.18.66, x86_64, four logical CPUs, glibc 2.44, UDS transport, seed/order 42, 1 MiB server/client parts, 1,000 warmup and 3,000 timed publication slots. The preserved ELF was used by both arms. Rust target and task-owned Cargo registry/git caches were removed before the scored runs.

The default arm used an unset `GLIBC_TUNABLES`. The tcache arm applied only to the router process:

```text
GLIBC_TUNABLES=glibc.malloc.tcache_count=0
```

## Matched results

All four cells had driver exit 0, router exit 0, recorded `router.stop`, and zero operation errors/losses.

| Arm / cell | ACK / delivery | State read / write | Router RSS idle → peak / excess | Delivery p99 | Max frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default P0/S #104 | 3000 / 3000 | — | 90.98 → 91.03 MiB / 0.04 MiB | 4.667 ms | n/a |
| Default shared RWP/L #186 | 3000 / 3000 | 37 / 41 | 95.17 → 637.64 MiB / **542.47 MiB** | 571.820 ms | 1,048,589 B |
| tcache=0 P0/S #104 | 3000 / 3000 | — | 98.21 → 98.23 MiB / 0.03 MiB | 4.544 ms | n/a |
| tcache=0 shared RWP/L #186 | 3000 / 3000 | 37 / 38 | 101.00 → 303.59 MiB / **202.59 MiB** | 558.437 ms | 1,048,589 B |

The shared read/write p99 values were 768.624/885.854 ms for default and 793.740/941.651 ms for tcache=0; all 37/41 and 37/38 operations respectively succeeded. ACK p99 was 577.002 ms default versus 558.535 ms tcache=0. The P0 cells were valid baselines, with ACK p99 4.702 ms and 4.562 ms respectively.

## Interpretation

In this one fresh same-build pair, disabling glibc's per-thread tcache materially reduced sampled shared-router RSS excess by 339.88 MiB (542.47 → 202.59 MiB, approximately 62.7%): the default arm exceeded the existing 256 MiB budget, while the tcache arm was below it. Delivery p99 also fell by 13.383 ms. The tcache arm remains a diagnostic setting rather than a production prescription. State-write counts differed by three successful writes, so this is allocator sensitivity evidence, not a complete allocation-causality proof or a cutover authorization. Further allocator accounting or a separately approved repeat would be needed before considering any production change.

## Evidence and cleanup

Raw evidence is preserved at `E:/yami-side-work/next-bench-evidence/linux-allocator-rebuild-15a84c4-evidence.tgz`. It includes both raw runs, status/command files, metrics, setup rows, router journals, preserved ELF, wheel, corpus manifest, build/runtime logs, and the summarizer output. The VM scratch `/tmp/yr.9JLPG9ck` and temporary archive were removed after verifying no process cwd/exe or Unix socket referenced the scratch. Final `vmssh status` remained healthy with approximately 7.3 GiB free disk. No task-owned Rust build cache remained.
