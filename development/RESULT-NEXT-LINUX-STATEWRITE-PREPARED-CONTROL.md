# Linux StateWrite prepared-control result

Date: 2026-12-16  
Environment: exclusive Linux VM via `vmssh`  
Status: completed matched control/prepared measurement; no release recommendation

## Outcome

The isolated live A/B completed after restoring the exact pinned benchmark runtime in a task-owned VM venv. Both control and prepared arms used the preserved stock router ELF, fresh router processes, the same corpus, seeds, targets, IDs/admission path, framing and publication schedule. No candidate API or implementation was changed.

The first launch attempt also exposed and corrected two staging-only issues: tar extraction did not preserve the ELF executable bit, and the initial archive referenced already-extracted local paths. After correction, the exact router launched and stopped cleanly; its child benchmark failed immediately at import time, before router readiness/workload measurement. The preserved failure log is in the local scratch evidence below.

## What was prepared

The isolated diagnostic harness was staged under `E:/yami-side-work/statewrite-prepared-control-20261216/`, outside the candidate. It used the retained stock benchmark driver as its base and added only a benchmark-only `--prepared-state` mode:

- preparation uses the stock `client_next.encode` contract (`json.dumps`, compact separators, `ensure_ascii=False`, `allow_nan=False`, UTF-8);
- the prepared arm would pass immutable bytes through the ordinary `_submit` path, retaining normal request-ID assignment, admission, pending/ticket transitions, upload framing, FIFO and writer behavior;
- the control arm uses the unchanged `Peer.state_write` path;
- both arms were planned for cell 186: shared RWP/L, 1 MiB client and server parts, seed 42, the retained corpus and normal 400/1,600 workload windows.

No candidate Python, Rust, wheel, ELF, host configuration, or shipped API was modified. The initial failed setup remains preserved separately and is not included in scored evidence.

## Runtime and provenance

The VM smoke test passed with CPython 3.14.10, Linux 6.18.66 x86_64, glibc 2.44, `grpcio==1.81.1`, `protobuf==6.33.5`, `typing-extensions==4.12.2`, and yami `0.1.1`. The router ELF SHA-256 is `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad`; the yami wheel is `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d`; the corpus manifest is `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`. PyPI-verified dependency hashes were recorded in the raw setup archive.

## Provenance verified before the block

The staged exact preserved ELF and inputs matched the prior clean-base artifacts:

| Artifact | SHA-256 |
| --- | --- |
| Router ELF | `372c92ddf92c818318d81b342199b5f24a25ff1aab326af9e48f557f567b46ad` |
| Wheel | `a02d66d9afd9b77d9ecd29da12cc0903b3a70e11aaf04cc726a212f771ad247d` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

The ELF is the same hash recorded by `RESULT-NEXT-LINUX-UPLOAD-QUANTUM-REPLICATION.md`. No Rust build occurred, so no Rust cache cleanup was required. Remote `/tmp/statewrite-control*` scratch was removed after the failed launch; no benchmark/router process remained and VM free disk was 6.7 GiB.

## Evidence and decision

Local failed-setup evidence is retained at `E:/yami-side-work/statewrite-prepared-control-20261216/control-failure.tgz`; it contains the command, status, router journal and the `grpc` import traceback. This is diagnostic setup evidence only and must not be combined with release gate data.

## Matched results

The scored windows were 400 warmup and 1,600 timed publication slots, with 3,000 successful delivery observations in each arm. P99 is nearest-rank over those observations. The release gate is `max(2×P0, P0+5 ms)`.

| Cell | Control delivery p99 | Prepared delivery p99 | P0-relative gate | Router HWM control/prepared | Client HWM control/prepared |
| --- | ---: | ---: | ---: | ---: | ---: |
| P0, S, 1 MiB | 4.712 ms | 4.688 ms | 9.712 ms | 135.5 / 134.3 MB | 489.0 / 621.8 MB |
| RWP/L shared, 1 MiB | 570.761 ms | 396.194 ms | 9.712 ms | 504.7 / 622.6 MB | 568.8 / 693.0 MB |

Both arms had zero unmatched deliveries and all recorded operations succeeded. The prepared arm reduced this one RWP/L delivery p99 by about 30.6%, but it remained about 40.8× above the P0-relative gate and increased peak router/client RSS by about 117.9/124.2 MB. P0, which has no StateWrite traffic, was effectively unchanged in latency and showed higher prepared-client HWM. This is not evidence that removing synchronous preparation solves the delivery-tail problem.

The prepared arm pre-encoded 100,663,896 bytes for the S/M/L fixture revisions. The byte-equality preflight passed for all revisions; the L payload was 33,554,532 bytes per revision with matching SHA-256 values. Preparation setup, request admission, upload/result targets, frame sizes and publication scheduling remained equivalent. The retained traces expose publication send/delivery timing and state operation timings; they do not establish a separate event-loop-delay improvement.

Decision: do not change the candidate API or implementation and do not promote this diagnostic prepared path. The result bounds this hypothesis: preparation removal may improve the RWP/L tail in this run, but the remaining tail and memory cost are dominated elsewhere.

No candidate edit, commit, push, or host change was made.

## Raw evidence

The complete scored raw result archive is `E:/yami-side-work/statewrite-prepared-control-20261216/statewrite-prepared-control-final-v2.tgz`, SHA-256 `e81fc5d79d2cb9307b1d33f9d6ab68d9e759e2219e800194731ca4d165f2ed31`. It contains control/prepared P0 and RWP/L metrics, setup traces, router journals, commands and statuses, with 400 warmup and 1,600 timed slots. The earlier pre-runtime failure remains separately preserved at `control-failure.tgz`; the later harness diagnostics and superseded 1,000/3,000 diagnostic pair remain in their separately named archives.
