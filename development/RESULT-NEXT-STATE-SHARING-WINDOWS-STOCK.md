# Windows stock state-sharing A/B

## Preflight

- Host: Windows 10 IoT Enterprise LTSC 2024 (version 2009), x64.
- E: scratch/build volume: 222.92 GB total, 216.25 GB used, 6.67 GB free.
- Linux was not used; no remote writes or push.
- Historical harness document is present at `development/IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-E24FE72.md`.
- Exact revisions resolve: baseline `4462970e3a1172fa78d6fe6d0dfa72f715ff3e7d`; prototype `5ad9cee6fca0bfbbe717b60d15630b66e6d1063d`.
- Historical host runner and exact-revision benchmark tooling were available. Existing historical evidence was not reused as a result because it was from other source commits.

## Focused run

- Evidence: `E:/yami-side-work/next-bench-evidence/windows-state-sharing-stock-20261216/`.
- Per revision: 1 MiB P0 #104, then 1 MiB shared RWP/L #186; repeat 1, seed 42, loopback TCP, 1000 warmup + 3000 measured publication slots, serialized fresh router per cell.
- Both revisions: both cells exited driver/router 0, `router.stop` present, 3000/3000 ACK and delivery, zero unmatched, and 31/33 successful read/write operations in the measured 30 s window.

| Revision | P0 delivery p99 | Shared RWP/L delivery p99 | Gate budget | Shared RWP/L router RSS Δ | Read / write successful/s | Gate |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `4462970` | 15.7544 ms | 772.7212 ms | 31.5088 ms | +98.83 MiB | 1.03 / 1.03 | fail delivery |
| `5ad9cee` | 15.9347 ms | 666.8859 ms | 31.8694 ms | +64.14 MiB | 1.10 / 1.10 | fail delivery |

- RSS remained below the 256 MiB sampled-growth limit in both runs. The prototype reduced shared delivery p99 by about 13.7%, but it remained about 20.9× its paired budget; this focused A/B does not pass the release gate or establish a release default.
- Raw `setup.jsonl`, `metrics.jsonl`, `router.jsonl`, `status.json`, commands, build/install logs, corpus manifests, and SHA-256 inputs are retained under each revision directory. Task-owned E: scratch was removed after each revision (`cleanup.txt`: `Scratch removed: True`); no Rust cache outside the task scratch was removed.
- Linux was not used, no remote writes were made, and no push was made. The candidate source was not modified.
