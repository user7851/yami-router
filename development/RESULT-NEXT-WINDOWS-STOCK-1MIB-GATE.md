# Windows stock 1 MiB P0/shared RWP/L gate

Status: complete; the exact-stock pair ran successfully, but the delivery-budget gate failed.

## Provenance and recovery

- Windows-only, exclusive host; no Linux, remote writes, or push.
- Exact stock source SHA: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Stock router: `E:/yami-side-work/next-live-f-stock-reproduction-20261216/evidence/yami-router-stock-15a84c4.exe`.
- Router SHA-256: `D0A17748DB75463508F3EEB7E548B99D382735282A84CFF1975FA132C6174BFC`.
- Official wheel SHA-256: `DBF2A50C3B16C70C989FD3D5B07A7E61DAFBA7FF6D1067852DE27CC90B54FA9C`.
- Corpus manifest SHA-256: `DF73674C4EB1D020C666D8D16D2DC4CAA1857B4B3FF02D30A3C1166437204615`.
- Runtime: CPython 3.14.7, grpcio 1.81.1, protobuf 6.33.5, yami 0.1.1; loopback TCP; seed/order seed 42; no compression.
- Schedule: fresh router per cell; P0 #104 followed by shared RWP/L #186; 1 MiB; repeat 1; 1000 warmup and 3000 measured publication slots; 30 s window; 10 s operation timeout.
- Recovered staging: `E:/yami-side-work/windows-stock-1mib-gate-c1ef066-20261216/`.
- No task-owned process survived recovery. No build was needed, so no Rust cache was created.

## Measured result

| Cell | Measured operations | Errors / rejected / timeout | p99 | Gate detail |
| --- | --- | --- | ---: | --- |
| P0 #104, 1 MiB, S | 3000/3000 publish ACK; 3000/3000 delivery | 0 / 0 / 0 | 15.8899 ms delivery | paired budget basis |
| shared RWP/L #186, 1 MiB, L | 3000/3000 publish ACK; 3000/3000 delivery; 29/29 reads; 29/29 writes | 0 / 0 / 0 | 834.0276 ms delivery | budget failure |

The paired delivery budget is `max(2 × P0 delivery p99, P0 delivery p99 + 5 ms)` = `max(31.7798 ms, 20.8899 ms)` = **31.7798 ms**. Shared delivery p99 was **834.0276 ms**, so the delivery gate fails. This is a measured result only; it makes no native-CQ timing claim.

Measured state work validated 29 reads and 29 writes of the 32 MiB L state: 973,078,528 payload bytes read and the same number written. All validated operations were `ok`; no measured operation was rejected, timed out, disconnected, lost, duplicated, or marked bad-payload. Read p99 was 1,016.8963 ms and write p99 was 1,190.9842 ms; the read p99 is flagged `p99_under_100` by the scorer because only 29 reads were pooled, not because it meets a 100-sample threshold.

Frame envelopes in the measured state rows were 33 parts for L reads, with maximum result frame 1,048,589 bytes; the corresponding write used 33 request frames with maximum request frame 1,048,589 bytes. The measured P0 publication rows had no state frame envelope; preparation evidence retained the 1 MiB/4 MiB/32 MiB state frame rows and validation.

Router sampled RSS for shared RWP/L was 63,553,536 bytes idle and 152,158,208 bytes at sampled peak, a growth of 88,604,672 bytes (84.50 MiB), below the 256 MiB limit. Drain RSS was 66,244,608 bytes; lifetime HWM was 166,010,880 bytes.

## Evidence

Raw commands, status, setup rows, measured metrics, router journals, manifest, hashes, and runner logs are retained in `E:/yami-side-work/windows-stock-1mib-gate-c1ef066-20261216/scored-evidence/`. Failed setup attempts are retained in the sibling `evidence/` directory: the initial pip/native-stderr interruption and two pre-run launcher/parser failures; none launched a scored workload. Candidate source was preserved and no push was made.
