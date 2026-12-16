# Linux upload-quantum execution result

Date: 2026-12-16  
Environment: exclusive Linux VM via `vmssh`  
Workload: RWP, profile L, shared client, number 186, 1 MiB payload, seed/order-seed 42  
Server result/read size: 1 MiB (`result_part_bytes=1048576`) in both arms

## Outcome

Both fresh arms are valid and directly comparable. The common router ELF, Python package, corpus, runtime, workload, schedule, server result size, and topology were held fixed; only the client upload quantum changed.

| Arm | Client upload quantum | Upload frame envelopes | Timed uploads | ACKs | Deliveries | Mean ACK total / queued | Mean delivery total / queued |
|---|---:|---:|---:|---:|---:|---:|---:|
| one-mib | 1,048,576 B | 1,048,586–1,048,589 B | 561 | 1,600 | 1,600 | 1,032.611 / 947.713 ms | 1,032.424 / 960.271 ms |
| 256k | 262,144 B | 262,154–262,157 B | 1,271 upload turns / 2,322 upload parts | 1,600 | 1,600 | 478.000 / 421.758 ms | 477.205 / 421.758 ms |

The 256 KiB arm produced smaller upload envelopes and more upload scheduling turns, while this single diagnostic run had lower mean ACK and delivery latency. The result is directional evidence for this workload, not a release-wide performance claim; repeat runs would be needed for statistical confidence and a p99 claim.

## Validity and fixed inputs

- Both statuses were `ok`; driver exit 0; router exit 0; `router_stop=true`.
- Both traces had `omitted=0`, 400 warmup operations, 1,600 timed operations, and zero unmatched deliveries.
- Both arms used the same ELF SHA-256: `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad`.
- Both arms used corpus manifest SHA-256 `df73674c4eb1d020c666d8d16d2dc4caa1857b4bff02d30a3c1166437204615` and package SHA-256 `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d`.
- The trace headers had identical `client_original` (`ad6f5c5fa142c1eeba814cbc1f66a991fbb6223bd89dc6ed7e221123d0cb9ab8`) and `driver_original` (`89c67b9aaea06028cdc610bf7248a6ea04c3dce7e1eceb863e542a891a0c4f27`) hashes.
- Both arms used Linux x86_64, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5, UDS transport, compression none, four logical CPUs, warmup 400, count 1600, and order seed 42.
- The only intended arm difference was `YAMI_UPLOAD_QUANTUM=1048576` versus `262144`; the trace headers record the corresponding upload quantum.

## State work and trace accounting

| Arm | Timed state writes | Timed state reads | Trace events | Upload turns with waiting commands | Max event-loop lateness |
|---|---:|---:|---:|---:|---:|
| one-mib | 18 | 13 | 25,883 | 561 | 504.057 ms |
| 256k | 19 | 21 | 38,298 | 1,271 | 254.600 ms |

Both arms recorded 1,600 successful `publish_ack` and 1,600 successful `publish_delivery` operations. The frame envelope check found no upload frame exceeding its configured quantum apart from the fixed protocol envelope overhead (10–13 bytes). The server result/read setting remained 1 MiB in both `command.json` records.

## Evidence

Raw VM run directories, summaries, setup records, commands, router logs, metrics, and traces are preserved in:

`E:/yami-side-work/next-bench-evidence/linux-upload-quantum-execution-20261216/runs-raw.tgz`

Archive SHA-256: `e32a03d62f8d3823345c61bae33a43aa628683ca803e41e45df448b2d310c842`

The VM task staging and retained task-owned caches were cleaned after export. No candidate source files were edited, and no build, commit, or push was performed for this execution.
