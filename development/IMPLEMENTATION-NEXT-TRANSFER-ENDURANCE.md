# RouterLink Next: F endurance driver and cleanup evidence

The [F audit](IMPLEMENTATION-NEXT-MIGRATION-GATE-AUDIT.md#L37) requires 100 interruptions with proof of staging and queue release at the selected default. [`check_next_transfer_endurance.py`](tooling/check_next_transfer_endurance.py) supplies the live stimulus and protocol checks. It reports `server_cleanup: unmeasured` and `gate_result: not_assessed` even after 100 successful functional cycles. This change neither selects a default nor changes the gate.

## Stock standalone run

Use the release executable and installed wheel from one tracked-source archive. Record source commit, executable and wheel SHA-256, corpus manifest SHA-256, Python/dependency versions, tooling revision and command alongside stdout/stderr. From the tooling checkout, with `$python` from the isolated venv, `$scratch` an existing private directory, and `$selectedPartBytes` set explicitly:

```powershell
$corpus = Join-Path $scratch corpus
& $python -E -s -B development/tooling/generate_next_bench_corpus.py --output-dir $corpus
& $python -E -s -B development/tooling/check_next_transfer_endurance.py $router `
    --scratch-parent $scratch --corpus $corpus --profile M `
    --part-bytes $selectedPartBytes --interruptions 100
```

The same Python options work on Linux with a short private scratch path for the Unix socket. The driver owns and removes its run subdirectory; the caller owns the generated corpus and the release/venv scratch. `--interruptions 1` through `99` are smoke only. Save the JSONL outside temporary scratch. The driver reuses the F launcher, cap-aware upload splitter and wheel readback on a single router process, with the normal bootstrap, listener, module supervisor and transport. The interruption is cancellation of one bidirectional RPC, not a TCP-link failure or router restart.

Each cycle seeds or reads the same committed A, opens a new owner generation, subscribes for an observer burst, sends `StateWrite(upload_bytes=…)` for B and sends only non-final part 0. A same-stream publish and exact ack verify the router handled a later input, and a managed observer receives the cycle-tagged delivery. The observer then gets four correlated `PublishAck(queued=1, skipped=0)` responses for 1 MiB payloads addressed to the owner while the owner application stops reading. The owner cancels before the transfer idle deadline; the still-connected observer waits for `DISCONNECTED` for that exact owner generation. A fresh `Peer` verifies hash A before the next cycle. The server accepts each burst publication for enqueue; the ack does not measure how many frames remain resident at cancellation. The barrier is ordered after the part on the wire and any upload error observed before its ack fails the cycle; it does not inspect the staging buffer. Router stop and scratch removal are reported separately from per-cycle observations.

## Existing coverage and observability gap

- The [single F harness](tooling/check_next_transfer_gate.py#L218-L237) half-closes an unfinished upload, verifies a subsequent small publication and drains to EOF. It does not retain live server counters across 100 abrupt RPC cancellations.
- [`multipart_commit_abort_and_read_consistency_with_small_commands`](../crates/yami-router/src/next_connect/tests.rs#L1007) verifies explicit cancel and read consistency on a test listener. `malformed_upload_and_idle_timeout_leave_no_state_change` covers malformed parts and expiry. [`UploadStaging` unit tests](../crates/yami-router/src/upload_staging.rs#L244) cover independent uploads and cancel/complete/drop behavior; [`full_small_queue_gives_ready_responses_a_turn`](../crates/yami-router/src/next_connect/scheduling_tests.rs#L44) controls router polling and exercises a full small queue. These are complementary checks, not standalone release endurance evidence.
- The [Next service journal](../crates/yami-router/src/service.rs#L86-L139) records router/module lifecycle, with no per-generation staging or queue ownership metrics. [`Connection::run`](../crates/yami-router/src/next_connect/connection.rs#L157-L171) announces departure before all connection-local ownership is necessarily dropped. `DISCONNECTED`, ack counts, reconnect and readback do not prove destruction of those values. Application read pauses also do not bound tonic/h2/gRPC buffering. Process RSS is allocator- and transport-dependent and cannot substitute for ownership evidence.

## Bounded server evidence needed before assessment

An approved diagnostic companion build from the same source, with default-build production unchanged and normal bootstrap/configuration, could record bounded, generation-tagged ownership events. A server-side observation must be taken **while the router stays alive**, before counting the next interruption; shutdown alone would hide retention. A sufficient trace would show:

1. **Staging exercised:** accepted part 0 at the expected request ID and generation; server-side `UploadStaging` length and allocated capacity both positive. Record release of that exact allocation (capacity/ownership returns to zero), even if its owner moves. The interruption path should leave no pending upload/edit for the generation and must not transfer the buffer to a commit worker.
2. **Queues exercised and released:** observe positive outstanding frames at interruption in the router-owned outbound path. Instrument ownership separately for the small channel, driver lookahead and the one-slot outbound channel (including its `Responses` receiver), plus pending/result queues if occupied. Check every location returns to zero and both channel endpoints/driver have dropped; a frame handed to tonic is a transfer, not a drop. If the stock burst drains before interruption, record `queue not exercised`, not a cleanup pass. Proving cleanup of handed-off transport buffers would additionally require observing RPC/body teardown or ownership in that layer; router counters alone do not measure it.
3. **Correlate and bound:** tag by generation, interruption and request ID, record termination reason, distinguish hand-off from drop and report a timeout, missing event or missing precondition for the exact cycle. Establish a baseline before the first cycle and require all 100 old generations to reach zero before the next cycle or final shutdown. Record observer/control resources separately. Log counts and capacities only; no payloads, tokens or unbounded tracing.

No such instrumentation is shipped by the current release. A diagnostic trace must disclose its build and collection method; it must not be presented as evidence from an uninstrumented release. Deliberately pausing server output to force nonempty queues would be a separate control, not the stock series. No instrumentation, production changes, or gate assessment are included here.

## Validation

Autonomous Windows checks covered Python 3.11 syntax, control flow through the non-final part and publish barrier, 64 KiB and cap-aware 8 MiB upload framing, and refusal to count an invalid publish ack. A separate three-cycle Windows smoke used M and explicit 65,536 bytes with the verified `5a1dbe0` Windows release pair from the [original F evidence](IMPLEMENTATION-NEXT-TRANSFER-WINDOWS-5A1DBE0.md), CPython 3.14.7, grpcio 1.81.1 and protobuf 6.33.5. Generations 3, 5 and 7 each had four enqueue acks, observed departure and A readback (`1522ecb3f2e96da72841343cfc2d984b3b5ad61582e07b07b8b6b8164ebf6cf4`). Router stop and scratch deletion were verified, with no scratch-owned processes remaining. The smoke does not qualify the future default or verify server buffer release. No L/8 rerun or Linux VM work was performed.
