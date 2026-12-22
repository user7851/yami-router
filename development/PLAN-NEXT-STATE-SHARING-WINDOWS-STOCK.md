# Module: Windows stock state-sharing A/B

- Reuse the exact-SHA sources `4462970` and `5ad9cee` and the historical Windows stock harness documented in `IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-E24FE72.md`. Work in isolated E: scratch. Do not change the candidate.
- Reproduce one focused 1 MiB P0 + shared RWP/L pair per revision (cells 104/186, seed 42, original timings and gate), runner serialized and the same checked dependencies/corpus. Validate P0, artifact hashes and comparable completed state work; preserve raw failures. Include delivery p99 and gate, RSS, counts, and hashes. If the historical host inputs are unavailable or disk is insufficient, record the blocker rather than substituting an incomparable run.
- Write progress and result in candidate `development/RESULT-NEXT-STATE-SHARING-WINDOWS-STOCK.md`, preserve evidence and clean your task-owned Rust caches. No remote writes. This focused A/B cannot replace the release matrix. If Linux is later authorized, use `vmssh` only.
