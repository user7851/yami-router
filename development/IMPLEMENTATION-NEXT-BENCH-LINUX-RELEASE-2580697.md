# Bounded Linux release check on `2580697`

Exact source: `2580697e3adcea400df44aec336e1c1e5bbbe212`. The tree differs from the Windows scheduling candidate `45d8c36` only by the prior Linux diagnostic report. All measurements here are Linux (kernel 6.18.66 x86_64, four logical CPUs, glibc 2.44, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5). Rust and Cargo were `1.102.0-nightly`.

## Method and provenance

- Clean detached archive, `cargo build --offline --locked --release -p yami-router`, rebuilt and installed wheel. The benchmark runs the exact-source `run_next_bench.py` and checks the live `/proc/<pid>/exe` digest. Stock cells use the uninstrumented ELF, a fresh router and default glibc settings. No fixed state pacing or additional client process. The driver seeds and reads back S/M/L over UDS, then runs 1,000 warmup slots and 3,000 timed slots at 100/s with order seed 42. The RWP state roles issue requests in their original unpaced loops. Separate uses distinct Connects; shared puts publisher, reader and writer on one Connect, with a separate subscriber. P0 uses the same seed/readback but no state traffic during load.
- Two result part sizes, 1 MiB and 64 KiB (the product default, explicitly selected in the harness). The P0 at each size is the common publication baseline for both topologies at that size. The original matrix's repeat-1 IDs are 104/131/186 at 1 MiB and 106/86/37 at 64 KiB (P0/separate/shared). The bounded runner reuses `131` only as the evidence subdirectory index; each parent directory identifies the actual cell.
- Gate: zero errors/losses; delivery p99 ≤ `max(2 × P0 p99, P0 p99 + 5 ms)` at the same part size and repeat; router RSS `max(non-idle sampled VmRSS) − seeded idle ≤256 MiB`. Router sampling includes warmup/timed and drain; the gate uses sampled RSS, not HWM. Throughput is successful operations divided by the scheduled 30 seconds. p99 uses nearest rank over successes; read p99 with fewer than 100 samples is low-confidence. Failed windows are retained for diagnosis, with no gate credit.

| Artifact | SHA-256 |
| --- | --- |
| Source archive | `4a9d42d6090262c3c40a5d92f0fe4f18634ad109e04993ff30bf9cc3d2e83277` |
| Release ELF | `7a5ed936cb6b875dda3052fdaa113ea053f7141919caab37ce4c282283ad261c` |
| Wheel | `28aa57e3177e2256baaa40b20c3d718cb9c5f30426cef2bc7116bdb115233124` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

The old Linux matrix is historical context, not an A/B cell on this host state and build. At these repeat-1 IDs its RWP/L RSS excess was 586.42/662.27 MiB at 1 MiB (separate/shared) and 522.55/456.39 MiB at 64 KiB. The Windows scheduling comparison is also out of scope for a causal Linux conclusion: there is no matched pre-scheduling ELF in this run.

The first-error ordering uses `at_ns + elapsed_ns` (observed outcome). In particular, a `lost` ACK row by itself cannot distinguish a returned ACK with unexpected `queued/skipped` values from an unavailable terminal ACK. Operation timing is from the scheduled publication slot or state call start; per-slot send and read-part timings are retained separately in `summary.json`.

## Stock release results

All six cells were valid. Every cell completed 1,000/1,000 warmup and 3,000/3,000 timed ACKs/deliveries, with no first error or unmatched deliveries; each publication rate was 100/s. State counts below are timed successes. RSS values are MiB; all p99 values are ms.

| Size / mode | RSS idle / peak / peak−idle | ACK / delivery p99 | Delivery p99 limit | Read / write count (ops/s) | Read / write p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 MiB P0 | 95.55 / 95.69 / 0.14 | 30.99 / 30.10 | — | — | — |
| 1 MiB separate | 98.43 / 668.59 / **570.16** | 441.09 / **441.05** | 60.19 | 36 / 45 (1.20 / 1.50) | 900.48 / 831.58 |
| 1 MiB shared | 93.56 / 574.79 / **481.23** | 1,172.41 / **1,172.28** | 60.19 | 20 / 31 (0.67 / 1.03) | 1,492.73 / 1,248.35 |
| 64 KiB P0 | 88.07 / 88.11 / 0.04 | 5.36 / 5.30 | — | — | — |
| 64 KiB separate | 88.20 / 564.26 / **476.06** | 527.83 / **525.79** | 10.60 | 23 / 24 (0.77 / 0.80) | 1,399.34 / 1,570.91 |
| 64 KiB shared | 88.17 / 422.16 / **333.99** | 585.75 / **569.49** | 10.60 | 23 / 23 (0.77 / 0.77) | 1,263.51 / 1,671.75 |

All four RWP/L cells exceeded both the memory and paired delivery p99 limits. The default 64 KiB parts yielded lower sampled excess in these windows, with different state throughput; they did not close either gate. Sampling cadence is nominal: 577–783 periodic router samples per RWP/L window versus 1,846–1,921 for P0. There was no borderline stock result or failure to resolve with a release repeat. Publication errors from the earlier Linux work were not reproduced here. This does not establish which earlier trigger failed or isolate the effect of the scheduling commit.

## Allocator sensitivity control (diagnostic only)

The allocator control uses 1 MiB separate because it had the largest measured excess among the valid stock RWP/L cells. It uses the same plain artifacts and single-process unpaced workload, once with the default router allocator environment and once with router-only `GLIBC_TUNABLES=glibc.malloc.arena_max=1`. Both diagnostic cells use an external ~50 ms `/proc/<router>/status` sampler for anonymous/file/shared RSS. This is a sensitivity check: a change can implicate the allocator configuration but cannot quantify fragmentation without live allocation and arena accounting, or exclude scheduling/throughput effects. The control is excluded from the gate.

- **Default:** valid. `VmRSS` idle/peak/excess/drain **89.55/602.89/513.34/565.26 MiB**. `RssAnon` idle/peak/drain **84.50/597.84/560.21 MiB**, with file RSS flat at 5.05 MiB and shared RSS zero. The observed excess was anonymous. Timed ACK/delivery p99 was 686.95/686.85 ms at 100/s each; read/write throughput was 1.23/1.33 ops/s (37/40 successes), with p99 892.86/1,148.14 ms.
- **One arena:** failed warmup. The first observed error was `publish_ack: disconnect`, seq 802 at **8.029755 s** from the first slot, then delivery disconnect (8.038106 s). The warmup completed 649 ACKs, 717 deliveries, 8 reads and 10 writes; the driver stopped before timing. The connection-close cause is unavailable from this plain run.
- **Same first 8 s, descriptive only:** default versus one arena had **428.32 versus 194.20 MiB** sampled maximum `RssAnon`, from near-start samples of **84.50 versus 69.20 MiB**. But completed ACKs/deliveries were **795/795 versus 642/642**, and reads/writes were **10/11 versus 6/7** before the cutoff. Less work was completed even before the first observed disconnect. The lower resident footprint is consistent with allocator sensitivity, but this incomplete A/B cannot attribute the excess to arenas/fragmentation at equivalent work or establish that limiting arenas is beneficial. No production change is warranted by this slice.

## Evidence

Raw evidence and replay tooling: `E:/yami-side-work/next-bench-evidence/linux-release-2580697/`. Each cell has command, status, journal, running-ELF hash, setup and timed operation/RSS rows. `tooling/yami_release_summary.py` validates artifact and window identity and uses the repository's latency/throughput and RSS aggregation. `tooling/yami_release_tables.py` renders the principal results from `summary.json`. The six existing aggregation unit tests pass. The diagnostic control additionally records router allocator settings and anonymous RSS rows; no state pacing, process split, or trim was used.

All 101 entries in `SHA256SUMS` were verified (manifest SHA-256 `64940d7faa44faac90e1a61234085469683daf6c769256ed1e1c774d58ce9ac7`). After checking for processes and Unix sockets tied to this run, cleanup removed `/tmp/yr.QIorkLLB` and verified its absence. `vm-cleanup.log` records the result.
