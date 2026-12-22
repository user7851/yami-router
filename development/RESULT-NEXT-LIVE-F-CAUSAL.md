# Live F causal trace on Windows

The M/8 MiB failure reproduced. The router handed off the final `ResultPart` about 36 ms before receiving the publication. Held and fresh snapshot hashes matched; the observed ordering check still failed.

## Starting evidence

- The bounded order investigation preserves Linux failures at M/4 and M/8 MiB and Windows failures at M/4, M/8, and L/8 MiB.
- The observed assertion is `final ResultPart arrived before same-Connect Delivery`; existing evidence establishes application-observation order only, not the server serialization instant.
- The required next trace must correlate, using request/part IDs, sizes and monotonic timestamps only: client publish write start/return; router request receipt/dispatch; `Delivery` enqueue; final-part selection; response-stream handoff; and client observation.
- The target failing cell is M/8 MiB. A control must be retained alongside it; the existing Windows causal/control material will determine the most comparable control without rerunning the stock matrix.

## Coordination boundary

Windows verification is assigned independently. I will not start a Windows build or benchmark in this module until coordination is explicitly available. No Linux access is needed for offline preparation.

## Windows causal run

The Windows release marker `E:/yami-side-work/next-bench-evidence/windows-351fa37-f00e4d0/windows-gate-release.json` was present before the diagnostic build, so the Windows slot was available. No stock workload ran concurrently. The diagnostic was built outside the candidate from the previously instrumented `8d1871bc5fd9f4bf2406dc70cf7d43383880e8e9` source archive, using the recorded Windows MSVC/Rust 1.100.1 toolchain and `grpcio==1.81.1` / `protobuf==6.33.5`. Instrumentation remained under `E:/yami-side-work/next-bench-evidence/windows-f-causal-current/`; no candidate production or harness file was edited.

The target failing case was M/8 MiB (`part_bytes=8388608`, profile M). The preserved client trace is `E:/yami-side-work/next-bench-evidence/windows-f-causal-current/attempt-1.client.jsonl`; the server trace is `attempt-1.stderr.txt`. The two result parts were 8,388,596 and 4,194,354 data bytes (8,388,608 and 4,194,370 protobuf bytes). The stock observation was FAIL: `last` was observed before same-Connect `Delivery`. `queued=2, skipped=0`; held-snapshot and fresh-after-snapshot hashes matched their expected values.

Within the server's single monotonic clock, the M/8 causal sequence was:

| Boundary | ns from diagnostic start | IDs / context |
|---|---:|---|
| part 0 selected | 2,509,783,300 | read request 2 |
| final part selected | 2,512,845,100 | read request 2, part 1 |
| final part handed to `Responses` | 2,512,858,700 | read request 2 |
| Publish received | 2,548,795,700 | publish request 3 |
| own Delivery enqueue complete | 2,548,974,400 | publish request 3 |
| own Delivery selected | 2,548,982,700 | publish request 3 |

The client trace independently records publish write begin/return, the observer commit barrier, final-part observation, then Delivery observation. Absolute values are not compared across clocks. Final selection and response-stream handoff preceded router receipt of Publish, so publication readiness could not affect that final-part choice. This reproduces the historical M/8 failure at the observation boundary without implying payload loss or snapshot corruption.

## Control and conclusion

The retained Windows L/8 direct causal trace (`E:/yami-side-work/next-bench-evidence/windows-l8-tcp-d173c8b/attempt-1.*`) is the comparable control boundary: it showed `last_selected` / `last_handoff` before `publish_receipt`, followed by enqueue and Delivery selection, with held and fresh hashes valid. The retained Windows selector control (`windows-l8-control-0c05234`) covers complementary ready-queue schedules: Delivery before part 1 gives `Delivery < last`; part 1 already in the slot gives `part 1 < Delivery < last`; final part already in the slot gives `last < Delivery`. Its Rust test passed.

This localizes the reproduced FAIL to a result already selected/handed off before Publish was received, rather than to a ready Delivery waiting behind a later selector decision. It does not establish a scheduler defect and does not justify changing production code, harness, queue limits, timeout, or gate criterion. Historical F failures remain unchanged. Diagnostic Rust build, venv, and target scratch were removed; cleanup is recorded at `E:/yami-side-work/next-bench-evidence/windows-f-causal-current/cleanup.txt`. No Linux access, push, commit, or remote write was used.
