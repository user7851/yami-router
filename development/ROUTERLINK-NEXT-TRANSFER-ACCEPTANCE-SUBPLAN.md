# RouterLink v2: practical transfer acceptance at 64 KiB

## Scope

Own practical acceptance on Windows x64 and Linux x86_64 (`vmssh` when needed), through the actual router and installed Python client. Own transfer correctness fixes if evidence calls for them; leave CI workflow and release packaging changes to their owners.


- [x] Windows x64 and NixOS Linux x86_64 (kernel 6.18.66) fixed-part practical matrix passed via real router and installed yami client: `--part-bytes 65536` with exact JSON payloads 262144 / 1048576 / 2097152 bytes. Each platform reported 4 / 16 / 32 parts respectively. Payload A/B are distinct values at their own note address; a separately addressed neighbor sentinel was seeded and read back unchanged.
- [x] Every matrix case verified EOF abort preserves A, resumed upload commits B, and a held read snapshot returns B while a subsequent read returns A. Same-Connect overlap is causally established by a barrier: after first non-final ResultPart, the same Connect publishes; the observer commits its state edit; the client then requires Delivery on that exact generation, publish ack, and final ResultPart. No timing delay is used as proof.
- [x] Existing 100-cycle-per-OS abandonment runs remain functional evidence: 64-KiB upload first part, four queued 1-MiB deliveries per cycle, disconnected observation and stable original-state hash readback. Endurance output said server cleanup unmeasured; no live RSS/resource telemetry is claimed.
- [x] Focused internal cleanup assertions passed: 9 `upload_staging` tests (including zero preallocation at declared `u64::MAX`, growth bounded by declared size, cancel clears staging, malformed/extra parts discard bytes, and independent cancellation/disconnect/completion) and `rpc_pending_capacity_is_released_when_the_caller_disconnects` (1024 pending admitted, next exhausted, disconnected capacity reused by replacement generation). Together with the endurance series these directly establish implementation-level staging and pending-budget release, not live memory measurements.
- [x] No runtime defect indicated; only the focused acceptance probe was changed to parameterize exact payload sizes and assert fixed 64-KiB part counts / neighbor isolation.
- [x] Evidence integrated in commit `e96fdb5`; task-owned build/corpus/venv/scratch cleaned after verification.

## Corrected reproduction / provenance

Source base `94202861f8cce252a8f776cc3281e158c6c99b6a`; probe change is in `development/tooling/check_next_transfer_gate.py`. Windows: Python 3.14, grpcio 1.86.1, protobuf 6.33.6; release router SHA-256 `3d1ba2bc1c6047434254a7eee964eb76a71bda3227366aafbccf208f01034186`; wheel SHA-256 `517dc021d2f1de66a9e34ef3d9967ef444a752f644cb7b37ec117795f4453a96`. Linux: Python 3.14, grpcio 1.86.1, protobuf 6.33.6, rebuilt release router SHA-256 `c4a5ffb3f30dc7411a2b5361b9471dd8820d42e240290dd269de81ebf35c7b1b`; grpc runtime required `LD_LIBRARY_PATH=/nix/store/4xqn7w1bzyqq6sbdwsa2kq6718vj9f6g-gcc-16.2.0-lib/lib`. Both used corpus manifest SHA-256 `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`.

Windows PowerShell command, repeated for each N:

```powershell
python development\tooling\check_next_transfer_gate.py target\release\yami-router.exe f --scratch-parent .close-scratch --corpus .close-corpus --profile M --part-bytes 65536 --payload-bytes N --timeout 180
```

Linux ran the same flags with VM paths `/tmp/routerlink-close/target/release/yami-router`, `/tmp/routerlink-close/scratch`, `/tmp/routerlink-close/.close-corpus`, and `/tmp/routerlink-close/venv/bin/python`. Wheel/build packaging was not repeated as a release task; the Windows venv installed the locally built wheel and the Linux fresh venv installed the local package source. Previous larger-part runs remain historical only and do not satisfy payload-size acceptance.
Keep the checks proportionate; prefer existing tests and compact end-to-end probes. Do not stage, push, tag or publish remotely.
