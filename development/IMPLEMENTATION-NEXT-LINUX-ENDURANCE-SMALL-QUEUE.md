# Linux endurance diagnostic: small queue before cancellation

Follow-up to the [forced handoff smoke](IMPLEMENTATION-NEXT-LINUX-ENDURANCE-PROBE.md), based on `492d1c5` with probe `e732af0` applied separately. No new holds and no change to the strict gate.

## Ownership and sampling

The registry peer owns the small-channel sender. The live send paths call `Owner::enqueue` under the router owner mutex. The `Connection` task alone consumes the small receiver and owns the single-frame `waiting_small` lookahead. Once the response hold is active and the one-slot handoff has received a frame via `Permit::send`, the driver can move a frame from small queue to lookahead, but neither can advance through the occupied handoff. The observer's last burst ACK proves enqueue completed, not the location of the enqueued frames.

The Python driver waits for that ACK series and the `occupied` record, then atomically writes `<generation>.sample.json` with the same `(cycle, generation, upload_request_id, barrier_id)` key. In the diagnostic build the `Connection` task checks for that request on a bounded 10 ms wake while a held frame is present and the sample is outstanding. This wake does not change transfer deadlines. In the same driver turn it samples `small.len()` under the owner mutex, separately records lookahead presence, and confirms the existing response hold has not entered teardown. No I/O runs under the owner mutex. It publishes `<generation>.before_cancel.json`; Python requires positive small-channel depth, the occupied handoff, and the expected staging before canceling. This is an observation, not a queue freeze. After registry disconnect, which removes the sender, the driver samples its remaining queue and lookahead again, then reports after the receiver/driver resources drop. Python requires a positive small queue at exit and waits for `Responses` drop and hash-A readback before advancing. Frames handed to tonic remain a separate count.

The negative control uses one burst message in one attempt. It can fill the existing physical handoff with a `Delivery` but leaves no burst remaining for the small queue. The driver must reject zero small-channel occupancy before the intended cancel and must not emit a functional interruption or cleanup-complete report for that attempt.

## Reproduce

Build from the exact archive of `f1b2a313c690308b845fe53f961cddc2f59c28c9`, with the verified M corpus and venv from the [previous recipe](IMPLEMENTATION-NEXT-LINUX-ENDURANCE-PROBE.md#reproduction). Use an existing private `scratch` directory and retain logs outside it:

```sh
cargo check --offline --locked --release -p yami-router
cargo build --offline --locked --release -p yami-router --features dev-endurance-probe
driver=development/tooling/check_next_transfer_endurance.py
"$venv/bin/python" -EsB "$driver" target/release/yami-router \
  --scratch-parent "$scratch" --corpus "$corpus" --profile M --part-bytes 65536 \
  --timeout 75 --dev-cleanup-probe --interruptions 3 > queue-smoke.jsonl 2> queue-smoke.stderr
"$venv/bin/python" -EsB "$driver" target/release/yami-router \
  --scratch-parent "$scratch" --corpus "$corpus" --profile M --part-bytes 65536 \
  --timeout 75 --dev-cleanup-probe --interruptions 1 --dev-negative-small-queue \
  > queue-negative.jsonl 2> queue-negative.stderr
# Expect exit 1 with 'small queue not exercised' for the negative attempt.
```

## Result

All three serial M/65,536-byte cycles passed. The snapshot after the fourth burst ACK and before cancellation showed two frames in the small channel, one in lookahead, and one `Delivery` in the held output slot. The small-channel count and lookahead remained the same at driver exit after registry disconnect. The upload was incomplete with staging length and capacity both 65,536 bytes at the snapshot and at exit. The driver and response drop records were both observed before hash-A readback and the next cycle.

| Cycle | Generation | Upload / barrier ID | Small queue (sample → exit) | Lookahead (sample → exit) | Held slot at sample | Tonic handoffs (sample → response drop) |
| --- | ---: | --- | --- | --- | ---: | --- |
| 1 | 3 | 2 / 3 | 2 → 2 | 1 → 1 | 1 | 3 → 3 |
| 2 | 5 | 2 / 3 | 2 → 2 | 1 → 1 | 1 | 3 → 3 |
| 3 | 7 | 2 / 3 | 2 → 2 | 1 → 1 | 1 | 3 → 3 |

All three driver exits were `inbound_eof` following client RPC cancellation. The three tonic handoffs per generation are counted separately; their transport cleanup was not measured. The negative attempt still had an incomplete upload and a held `Delivery`, but had zero small-channel frames and no lookahead. The driver exited 1 with `small queue not exercised`, with no drop confirmation, functional interruption, or completion record in its output. The positive series reported `gate_result: not_assessed`. This is evidence for the forced-occupancy control at a provisional part size; it does not establish stock occupancy or select a default.

## Provenance

Linux x86-64 6.18.66, glibc 2.44, Rust 1.102.0-nightly `e25a27c33`; Python 3.14.10, yami 0.1.1, grpcio 1.81.1, protobuf 6.33.5. The no-feature release-profile check and diagnostic release build succeeded. The downloaded logs, reproduction wrappers and SHA-256 manifest are in `E:/yami-side-work/next-bench-evidence/linux-endurance-queue/`.

| Input | SHA-256 |
| --- | --- |
| Exact source archive | `7e0f76f9a1d4af765a5fa763d53009fd40b13bf1ce68216110b47574c4f8b5ef` |
| Diagnostic ELF | `67af11d8b1a7ca7b12d4abf11a073343fb155dfc066d753d6e2513215887d6c9` |
| Installed wheel | `4c059cb253854a5f25dde4167d74dcf80436b5b08de32ffacfe2ab52519a30e0` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Endurance driver | `be52cd45e4868b304c54ffcee1462a68649833f22fe4ff9cf5365a3d61ea4e7e` |

The evidence verifier checked the exact source, build/run hashes, and both runs. Both driver scratch directories were removed; `/tmp/yr.CrYZ4hWj` was also removed after checking for scratch-owned processes and sockets.
