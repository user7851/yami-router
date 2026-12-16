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
- The private-value runner returned `values_unavailable`; no password was supplied to the script. The coordinator provided a local masked-input command for the read-only probe. No duplicate run, VM write, or cleanup has been performed pending VM-state recovery.
