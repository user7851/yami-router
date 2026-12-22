# Linux allocator replication (reverse order)

Status: complete as an RSS-only replication. The p99 gate remains failed and the state-work counts were not equal, so this is not a release or allocator-setting recommendation.

## Provenance and method

The exclusive Linux slot was checked with `vmssh status` before execution (Linux 6.18.66, x86_64, 4 logical CPUs, 7.6 GiB free). The preserved artifacts were extracted from the prior raw archive rather than rebuilt:

| Input | SHA-256 |
| --- | --- |
| ELF | `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad` |
| Wheel | `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Replication evidence | `A708B639B4CE057205A685D5B3B78BADD38B5B8A751441ED5F16A191D6412F7E` |

Python runtime was 3.14.10 with grpcio 1.81.1 and protobuf 6.33.5. The unchanged stock cells were P0/S #104 and shared RWP/L #186, with 1 MiB parts, UDS, seed/order 42, 1,000 warmup slots, 3,000 timed publication slots, and the existing migration thresholds. The arm order was deliberately reversed from the earlier pair: tcache disabled first, then default. The tcache setting was applied only to the router process:

```text
GLIBC_TUNABLES=glibc.malloc.tcache_count=0
```

One setup attempt failed before starting a router because the preserved ELF had initially been staged under a subdirectory; that setup error is retained in the task log and is not a measurement. The corrected tcache-first and default-second runs both exited 0, recorded `router.stop`, and had zero publication errors, losses, or unmatched deliveries. Raw evidence is preserved at `E:/yami-side-work/next-bench-evidence/linux-allocator-replication-reverse-15a84c4-evidence.tgz`.

## Reverse-order results

| Arm / cell | ACK / delivery | State reads / writes | Router RSS idle → peak / excess | Delivery p99 | P0 delivery p99 / derived budget |
| --- | ---: | ---: | ---: | ---: | ---: |
| tcache=0 P0/S #104 | 3000 / 3000 | — | — | 4.526 ms | 4.526 ms / — |
| tcache=0 shared RWP/L #186 | 3000 / 3000 | 39 / 40 | 99.35 → 264.29 MiB / **165.06 MiB** | **528.885 ms** | 4.526 ms / **9.526 ms** |
| default P0/S #104 | 3000 / 3000 | — | — | 4.431 ms | 4.431 ms / — |
| default shared RWP/L #186 | 3000 / 3000 | 32 / 38 | 98.93 → 599.77 MiB / **500.77 MiB** | **660.283 ms** | 4.431 ms / **9.431 ms** |

The RWP delivery p99 values exceed their paired P0 budgets by approximately 55.5× and 70.0× respectively. Thus the lower-RSS tcache arm still fails the delivery p99 gate by a wide margin; the reverse run does not validate p99. The RWP ACK p99 values were 528.940 ms (tcache=0) and 662.150 ms (default).

## Completed-state accounting

Only successful validated operation terminals in the preserved RWP metrics were counted. Timed state work was not equal: tcache=0 completed 39 reads and 40 writes; default completed 32 reads and 38 writes. Each read carried 33,554,985 wire bytes and each write 33,555,005 wire bytes. Therefore the completed byte totals were:

| Arm | Read bytes | Write bytes | Total state operations |
| --- | ---: | ---: | ---: |
| tcache=0 | 1,308,644,415 | 1,342,200,200 | 79 |
| default | 1,073,759,520 | 1,275,090,190 | 70 |

The tcache arm completed 7 more reads and 2 more writes (235,544,705 more state bytes overall). This means the RSS difference is repeatable in the reversed order, but it is not a fixed-work causal comparison. The accounting is included to prevent treating the result as matched-work proof; no timed-out, `not_sent`, duplicate, disconnected, or unvalidated operation is counted.

## Interpretation and cleanup

The reversed pair reproduces the direction and scale of the earlier RSS observation: tcache disabled reduced router RSS excess from 500.77 MiB to 165.06 MiB, a reduction of 335.71 MiB (67.1%). Both values are from sampled `VmRSS` over the full workload and drain; they are not allocator-capacity measurements. Because completed state work differed, this validates RSS sensitivity only, not allocation causality or a production default.

No candidate source, system allocator setting, or release artifact was changed. No Rust build occurred. Task-owned remote venv, Cargo/cache directories, and temporary staging were removed after each run; the final VM disk check showed 7.3 GiB free. Local extraction scratch remains task-owned and is excluded from candidate contents.
