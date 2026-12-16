# Linux state-sharing A/B correction

Status: complete. This report preserves the original evidence and records only the missing corrected baseline arm.

## Scope and provenance

- Required arm: baseline `4462970e3a1172fa78d6fe6d0dfa72f715ff3e7d`.
- Cells: P0 `#104` and shared RWP/L `#186`, repeat 1, seed 42, order seed 42.
- Server and client result part target: explicitly `1048576` bytes.
- Linux transport: UDS; original roles, state loop, warmup/timed windows, deadlines and gate are retained.
- Existing baseline/prototype A/B evidence remains at `E:/yami-side-work/next-bench-evidence/linux-state-sharing-4462970/` and is not overwritten. Its baseline used the 64 KiB server default and is not treated as matched.

Raw corrected results are stored separately from the original A/B. Candidate source and scheduled publication slots were unchanged.

## Run status

The first corrected attempt completed with both requested cells failing before scoring:

| Cell | Status | Driver | Router | Scored result |
| --- | --- | ---: | ---: | --- |
| shared RWP/L `#186` | `driver_failed` | 1 | 0 / clean `router.stop` | none |
| P0 `#104` | `driver_failed` | 1 | 0 / clean `router.stop` | none |

The raw attempt was collected from `/tmp/ys.jO8TeMvl/runs/correction-20261216/`; it has no benchmark measurements. `vmssh status` was recorded before inspection: Linux `6.18.66`, root disk 52G total / 43G used / 7.2G free.

The failure was an environment loader issue: both driver logs report `ImportError: libstdc++.so.6`. The documented VM-only loader path was applied (`LD_LIBRARY_PATH=$(dirname "$(cc -print-file-name=libstdc++.so.6)")`) and the exact two cells were rerun without other changes.

## Corrected scored run

Distinct raw evidence: `E:/yami-side-work/next-bench-evidence/linux-state-sharing-correction-20261216/`.

| Cell | Completed | Delivery p99 | Router RSS idle → peak | Growth | Result frames | Gate |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| baseline P0 `#104` | 3000 / 3000 | 5.469 ms | 91.35 → 91.41 MiB | 0.05 MiB | n/a | valid paired control |
| baseline shared RWP/L `#186` | 3000 / 3000 | 4823.892 ms | 99.78 → 520.05 MiB | 420.27 MiB | 16 reads, 33 parts; max 1,048,589 B | fail: latency + RSS |

All scored operations completed successfully with zero recorded errors, losses, unmatched deliveries or state-operation failures. The 33-part read result and approximately 1 MiB observed frames verify that the server and client were configured to the same 1 MiB target; the few bytes above 1 MiB are envelope overhead.

The paired delivery limit from corrected P0 is `max(2 × 5.469 ms, 5.469 ms + 5 ms) = 10.938 ms`; shared delivery p99 exceeds it. The original sampled router RSS limit remains 256 MiB; corrected shared growth is 420.27 MiB. This confirms the corrected baseline still fails both gates. It does not establish causation from one pair and does not authorize a cutover.

Task-owned VM Rust scratch/cache cleanup: the task-owned `/tmp/ys.jO8TeMvl/target` (314 MiB) and `/tmp/ys.jO8TeMvl/tmp` were removed after collection; retained raw evidence was copied out first. The task-owned virtualenv was retained only long enough to collect results and then removed. No unrelated VM paths were touched. No push was performed.
