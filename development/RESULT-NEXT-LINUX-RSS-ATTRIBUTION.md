# Linux router RSS attribution

Status: complete. Scope was limited to the Linux RSS module in `PLAN-NEXT-ACTIVE-RELEASE-BLOCKERS.md`.

## Connection and run policy

The required first command was `vmssh status`.

Recorded connection state: Linux 6.18.66; uptime `02:16:34`; load average `0.00, 0.00, 0.07`; root disk `/dev/sda1` 52G total, 43G used, 7.2G free (86%).

No new benchmark run has been started. Existing completed runs and raw evidence are being audited first; the completed A/B will not be duplicated.

## A/B part-size discrepancy

The discrepancy is confirmed, and the prior claim that both arms used the same server part size is incorrect.

Both exact source SHAs, baseline `4462970e3a1172fa78d6fe6d0dfa72f715ff3e7d` and prototype `5ad9cee6fca0bfbbe717b60d15630b66e6d1063d`, contain the same `Bootstrap.result_part_bytes` field with `#[serde(default = "default_result_part_bytes")]` and call `NextRouter::bootstrap_with_result_part_bytes(...)`. The field is therefore accepted by both arms; it is not prototype-only.

The raw completed A/B setup records show different server settings in effect:

| Arm | Bootstrap setting | Observed result frames for the L read | Interpretation |
| --- | --- | --- | --- |
| baseline `4462970e` | Field omitted; default `NextRouter::DEFAULT_RESULT_PART_BYTES` = 65,536 | 513 parts, typically 65,546 / 65,548 bytes (with varint boundary changes) | 64 KiB server target |
| prototype `5ad9cee6` | `result_part_bytes=1048576` | 33 parts, typically 1,048,586 / 1,048,588 bytes | 1 MiB server target |

Evidence: `E:/yami-side-work/next-bench-evidence/linux-state-sharing-4462970/results/{baseline-shared,prototype-shared}/setup.jsonl` and the exact-SHA source inspection above. The JSONL `part_bytes=1048576` field is the client target; it does not prove the server target. This is also consistent with the baseline raw L preparation row (`parts=513`) versus prototype (`parts=33`).

The original A/B rows are preserved: baseline shared RWP/L was 88.69 → 688.05 MiB (+599.36 MiB), prototype was 93.19 → 494.86 MiB (+401.67 MiB). Those rows are not a valid state-sharing RSS comparison because server part size, frame count, and transport buffering were changed together. No new A/B was run.

## Attribution

The largest still-unexplained overlap already has a bounded, same-PID diagnostic in `E:/yami-side-work/next-bench-evidence/linux-rss-phases-f00e4d0/` (not repeated here). After the natural quiet tail, `malloc_trim(0)` returned 1 and reduced RSS by **261.42 MiB** (about **261.43 MiB anonymous**) while the process remained alive. `malloc_info` before trim reported about 322 MiB of free `rest` and about 371 MiB of current arena system space. This measures reclaimable allocator-resident pages in that diagnostic process; it does not prove a leak or identify which live operation created them.

The exact-SHA RSS allocation evidence also records a concrete but smaller live overlap: one COW phase allocated 43.986 MiB of tracked capacity and freed 31.993 MiB from that same copy within 5 ms; tracked live capacity at one sampled peak was 227.98 MiB, including staging 64 MiB, decode-origin 63.99 MiB, COW-origin 55.98 MiB, serialized results 36 MiB, result chunks 1 MiB, and other 7.02 MiB. These categories are not additive RSS attribution and do not explain the full peak. The 261.42 MiB post-quiescence trim result is the largest measured overlap relevant to the remaining unexplained router RSS.

No fresh controlled probe was necessary or run: the existing trim diagnostic answers the targeted allocator-retention question, while repeating the completed A/B would violate the no-duplicate-run instruction.

## Smallest compatible fix

The smallest compatible correction is methodological: pass and record the same explicit server `result_part_bytes` in both A/B arms, and retain both `server_part_bytes` and observed `result_frame_bytes` in each raw run. Re-measure only after that matched control exists. No production change, allocator replacement, gate change, or state-sharing conclusion is justified by the current A/B.

## Raw evidence

Existing evidence remains in its original locations. No raw evidence has been overwritten. No remote scratch, benchmark, or Rust cache was created by this module; therefore there was no task-owned Rust cache to remove. No push was performed.
