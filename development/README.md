# Development index

This directory contains current protocol/support material alongside historical migration and performance evidence. Dated reports are not current release criteria unless a current plan explicitly adopts them.

## Current and reusable

- [`protocol/`](protocol/README.md): current RouterLink v2 IDL and wire reference, consumed by the Rust build and release workflow.
- [`router-platform-specification.md`](router-platform-specification.md): current Linux/Windows process and launcher contract.
- [`tooling/check_next_transfer_gate.py`](tooling/check_next_transfer_gate.py), [`check_next_transfer_endurance.py`](tooling/check_next_transfer_endurance.py), and [`check_next_windows_console.py`](tooling/check_next_windows_console.py): reusable manual transfer, endurance, and Windows console checks.
- [`tooling/run_next_bench.py`](tooling/run_next_bench.py) with its corpus/summary helpers: retained manual benchmark harness. Use only with an explicit experiment plan and fresh evidence output.
- [`IMPLEMENTATION-NEXT-MIGRATION-GATE.md`](IMPLEMENTATION-NEXT-MIGRATION-GATE.md) and [`PLAN-NEXT-RELEASE-VERIFICATION.md`](PLAN-NEXT-RELEASE-VERIFICATION.md): migration criteria and release evidence guidance. Assess each exact candidate SHA; historical experiments do not qualify another release.
- [`ROUTERLINK-NEXT-MIGRATION-PLAN.md`](ROUTERLINK-NEXT-MIGRATION-PLAN.md): final RouterLink v2 acceptance and published v0.2.5 record. Its yami-agent follow-up is separate from router-main acceptance.

## Historical evidence and retirements

Implementation plans, benchmark reports, and result documents preserve decisions and observations from earlier candidate SHAs; some refer to local evidence directories that are not in this repository. The Windows writer/decode probes and Linux RSS phase/sampler cluster have been retired from the working tree. Their complete records remain recoverable in the immutable [baseline commit `5a33fb9`](https://github.com/user7851/yami-router/tree/5a33fb9c41cef81f6cdbaed496ae62fc55d13798/development). That exact commit is linked instead of asserting a `v0.2.5` tag, which was not present in the local tag refs during this cleanup.

The retired reports recorded failed/ambiguous candidate investigations, not current acceptance evidence: the Windows writer/decode probes did not establish a native completion-queue cause, while Linux sampled RSS did not distinguish live buffers from allocator-retained pages. Reusable transfer/endurance and console checks remain under `tooling/`.

## Deliberately unresolved survivors

- The Windows CQ plan/result series and remaining RWP/decode/native feasibility reports remain because other retained reports link to them; their qualifications need a deliberate archival/consolidation pass.
- The Linux RSS reports and other dated benchmark/result files remain where current design/result records still depend on them. They are historical, not implied to be current.
- `tooling/next_bench_memory.py`, the reusable Windows RWP focus runner, and live-F/release/Windows matrix tooling remain because retained workflows may depend on them. Only the standalone writer-probe runner/summarizer and Linux RSS phase runner/sampler were removed.
