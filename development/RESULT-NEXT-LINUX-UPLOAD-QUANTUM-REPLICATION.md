# Linux upload-quantum replication result

Date: 2026-12-16  
Environment: exclusive Linux VM via `vmssh`  
Order: reverse scored shape, RWP/L first, paired P0 second  
Server result/read size: 1 MiB (`result_part_bytes=1048576`) in every arm

## Outcome

The fresh scored-shape replication is valid and repeats a large quantum-dependent difference, but neither upload quantum approaches the paired P0 delivery gate. The 256 KiB arm is substantially better than 1 MiB on RWP/L delivery p99 in this replication, while both fail the release gate. Do not promote the override to a release default.

| Arm | RWP/L delivery p99 | Paired P0 delivery p99 | Gate `max(2×P0, P0+5 ms)` | Gate | RWP/L ACK p99 | RWP/L ACKs / deliveries | Errors/losses |
|---|---:|---:|---:|---|---:|---:|---:|
| 1 MiB | 1,284.298 ms | 3.851 ms | 8.851 ms | FAIL | 1,284.693 ms | 1,600 / 1,600 | 0 / 0 |
| 256 KiB | 376.754 ms | 3.740 ms | 8.740 ms | FAIL | 376.346 ms | 1,600 / 1,600 | 0 / 0 |

P99 uses nearest-rank selection over 1,600 successful timed observations. The scored windows were 400 warmup and 1,600 timed operations. The P0 controls are reported separately from RWP/L; no matched-work substitution is used for the gate.

## Envelope, state, and RSS accounting

| Arm | RWP/L upload envelopes | Upload trace turns | Validated reads / writes | State frame bytes | State wire/payload bytes | Router RSS max |
|---|---|---:|---:|---:|---:|---:|
| 1 MiB | 1,048,586–1,048,589 B (plus 110/111 B control frames) | 904 | 21 / 20 | 1,375,754,785 B | 1,375,754,785 B | 454,742,016 B |
| 256 KiB | 262,154–262,157 B (plus 110–112 B control frames) | 3,274 | 22 / 19 | 1,375,778,496 B | 1,375,778,496 B | 517,459,968 B |

The server result frames remained 1 MiB in both arms. P0 had no state read/write operations; its maximum router RSS was 96,129,024 B for the 1 MiB arm and 99,004,416 B for the 256 KiB arm. RWP/L metrics had zero non-OK records and both traces recorded `omitted=0`.

State work is close but not identical at the operation-count level (41 versus 41 total validated reads/writes, with different read/write splits), so the state-byte comparison is reported descriptively and is not used as a gate. The full scored delivery comparison remains the primary result.

## Fixed inputs and provenance

- Both quantum pairs completed in reverse order: RWP/L first, then P0; every driver and router exited 0 with `router_stop=true`.
- Common router ELF SHA-256: `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad`.
- Corpus manifest SHA-256: `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`.
- Package SHA-256: `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d`.
- Trace `client_original`: `ad6f5c5fa142c1eeba814cbc1f66a991fbb6223bd89dc6ed7e221123d0cb9ab8`.
- Trace `driver_original`: `89c67b9aaea06028cdc610bf7248a6ea04c3dce7e1eceb863e542a891a0c4f27`.
- Linux x86_64, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5, UDS, compression none, four logical CPUs, seed/order-seed 42.
- Only intended arm difference: `YAMI_UPLOAD_QUANTUM=1048576` versus `262144`; the scored trace headers record the corresponding value.

## Commands and evidence

The task-owned runner is `tooling/run_upload_quantum_replication.py`; it runs cells `number=2002` (RWP/L) and `number=2001` (P0), each with `size=1048576`, `warmup=400`, and `count=1600`. Raw isolated evidence was archived from `/tmp/uqrep-20261216` as:

`/tmp/uqrep-final-20261216.tgz`

Archive SHA-256: `962579c3c602edab810fda0c732d62fb31ff91d5c96b3ee64c7a97776ff8362e`

No build was required, no candidate source was changed, and no commit or push was performed. The live VM process check found no remaining benchmark or router process after export.
