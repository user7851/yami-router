# Linux state-sharing stock A/B — progress

## Initial local evidence

- Executed plan: `development/PLAN-NEXT-STATE-SHARING-LINUX.md`.
- Benchmark baseline is `4462970`; the prototype is `5ad9cee`.
- Local design evidence: `IMPLEMENTATION-NEXT-STATE-SHARING-DESIGN-AE38AB2.md` says the change is intended to share unchanged object maps/leaves across state versions, with no wire/routing/gate changes; it explicitly says no load run is included and does not predict RSS-gate passage.
- Existing Linux stock evidence is historical and not this candidate A/B: `IMPLEMENTATION-NEXT-BENCH-LINUX-RELEASE-2580697.md` reports valid stock 1 MiB and 64 KiB P0/separate/shared cells, but all four RWP/L cells missed delivery and RSS limits. Its source is `2580697e3adcea400df44aec336e1c1e5bbbe212`, not `4462970` or `5ad9cee`.
- Existing local audit likewise states no passing default was established and that state-sharing needs a fresh matched stock comparison.
- No matching result was present before this report. No source edits were made.

## Status

Local provenance recovery is complete enough to establish that no comparable Linux stock A/B result is present in the candidate checkout. No VM access, credentials, remote writes, code changes, or builds have been performed. A Linux VM run is required to obtain the requested paired P0/separate/shared stock evidence under identical dependency/corpus/profile and original gate limits.

## Approved VM access and recovery handoff

- Coordinator approved Linux VM access for `user@192.168.223.50`, with Paramiko TOFU and no plaintext credentials in chat, files, or arguments.
- Passwordless Paramiko was attempted first with `allow_agent=True`, `look_for_keys=True`, and TOFU host-key policy. The host was reached, but authentication failed with `No authentication methods available`; no password was read or supplied.
- Temporary private-value entrypoint prepared at `C:\Users\user\AppData\Local\Temp\opencode\routerlink_vm_probe.py` (approved opencode temp folder). Exact invocation for the coordinator’s private-value flow:

  `ROUTERLINK_VM_PASSWORD=<private value in environment only> python C:\Users\user\AppData\Local\Temp\opencode\routerlink_vm_probe.py`

  The script connects with Paramiko TOFU, reports host/toolchain, and lists relevant processes, logs, and Unix sockets without printing the password. It does not write remotely.

## Exact paired stock run inputs prepared (not started)

- Baseline source: `4462970e3a1172fa78d6fe6d0dfa72f715ff3e7d`; candidate source: `5ad9cee6fca0bfbbe717b60d15630b66e6d1063d`.
- Required stock pair per revision: shared `RWP/L` and paired `P0`, 1 MiB upload/result parts, repeat 1, order seed 42, Linux UDS, one client process, fresh router per cell, same seeded S/M/L corpus and dependencies/wheel, 10 s warmup + 30 s timed, 100 publication slots/s, original unpaced state loops and drain.
- Plan IDs documented by the recovered module report: shared RWP/L `#186`; paired P0 `#104` (separate RWP/L `#131` is not a substitute for the requested shared arm).
- Gate inputs: zero errors/losses; delivery p99 ≤ `max(2 × paired P0 p99, paired P0 p99 + 5 ms)`; sampled router RSS peak minus seeded idle ≤256 MiB; report delivery/ACK latency, peak RSS, read/write delivery counts/throughput, and all errors/failures.
- Intended evidence root, if a new run is necessary: `E:/yami-side-work/next-bench-evidence/linux-state-sharing-4462970/` with new provenance/status/raw metrics retained separately from the existing local structural-allocation evidence.

## Original Linux runs: server part sizes did not match

**Correction:** [raw frame and source audit](RESULT-NEXT-LINUX-RSS-ATTRIBUTION.md) verified that both SHAs accept `result_part_bytes`. The baseline omitted the setting and emitted 64 KiB result parts; the prototype used 1 MiB. The client targeted 1 MiB in both arms. The rows below are retained as individual run results; the differences cannot be attributed to state sharing. The [correction plan](PLAN-NEXT-LINUX-AB-CORRECTION.md) covers the missing 1 MiB baseline.

- VM connection was verified with `vmssh status`: Linux `6.18.66`, `/dev/sda1`, 7.2 GiB free at start. No prior matching scratch or completed run was present. Work used only `/tmp/state-share-work`; the unrelated local untracked report was preserved.
- Exact source archives were built independently with `cargo build --offline --locked --release -p yami-router`, Rust `1.102.0-nightly`, Python `3.14.10`, `grpcio==1.81.1`, and `protobuf==6.33.5`. The deterministic corpus manifest SHA-256 was `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`. The Linux wheel and router ELF were hashed per cell and retained in the raw `run` row. Baseline omitted `result_part_bytes`; prototype used `result_part_bytes=1048576`. Both used fresh routers, Linux UDS, managed router-issued role credentials, seed 42, repeat 1, client target 1 MiB, 1000 warmup / 3000 measured publications, 30 s timed window, and the unchanged original gate.
- Raw evidence was downloaded to `E:/yami-side-work/next-bench-evidence/linux-state-sharing-4462970/` (including per-cell `metrics.jsonl`, `setup.jsonl`, `summary.json`, `router.jsonl`, driver logs, and hashes). The scratch launcher’s pre-measurement failures are also retained in the VM scratch logs: baseline first rejected the prototype-only bootstrap field, then a corrected launch exposed the VM C++ loader path; neither was counted as a benchmark result.

| Revision / cell | ACK / delivery | delivery p99 | paired P0 budget | router RSS idle → peak (Δ) | read / write | gate |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| baseline `4462970e`, P0 #104 | 3000 / 3000 | 10.663 ms | — | 92.09 → 92.13 MiB (0.04) | — | valid control |
| baseline `4462970e`, shared RWP/L #186 | 3000 / 3000 | 1766.690 ms | 21.327 ms | 88.69 → 688.05 MiB (599.36) | 18 / 48 | **fail: latency + RSS** |
| prototype `5ad9cee6`, P0 #104 | 3000 / 3000 | 4.551 ms | — | 91.14 → 91.19 MiB (0.05) | — | valid control |
| prototype `5ad9cee6`, shared RWP/L #186 | 3000 / 3000 | 816.353 ms | 9.101 ms | 93.19 → 494.86 MiB (401.67) | 36 / 44 | **fail: latency + RSS** |

All four cells had zero ACK/delivery errors, losses, unmatched deliveries, or state-operation errors. Neither shared run satisfies the original gate. The mismatched server settings prevent a state-sharing comparison. No gate thresholds were changed.
- The obsolete private-value probe note predates the completed run. The actual run used `vmssh` only; task-owned VM scratch and Rust caches were cleaned after collection. No duplicate run, candidate source change, or push was made.
