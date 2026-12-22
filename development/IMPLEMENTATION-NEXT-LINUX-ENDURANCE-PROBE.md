# Linux diagnostic: interrupted upload and router-owned queues

This is the Linux implementation of the [agreed ownership plan](IMPLEMENTATION-NEXT-ENDURANCE-PROBE-PLAN.md), on the candidate at `654dd03` with driver `9c3b790`. The diagnostic needs both a router built with Cargo feature `dev-endurance-probe` and a driver run with `--dev-cleanup-probe`. The stock build has no probe; the stock driver still reports `server_cleanup: unmeasured`. This is a forced-occupancy control, not the endurance gate.

## Reproduction

From an isolated exact source archive of diagnostic commit `e732af020c6a0156ea3da73db49aea5679e2bc46`, install its `yami` wheel into a private venv with grpcio 1.81.1 and protobuf 6.33.5. Generate the corpus with `development/tooling/generate_next_bench_corpus.py --output-dir "$corpus"` or use the byte-identical verified corpus manifest. With `scratch` an existing private directory and `evidence` outside it:

```sh
python3 -m venv "$venv"
"$venv/bin/python" -m pip wheel --no-deps --wheel-dir "$wheels" .
"$venv/bin/python" -m pip install "$wheels"/yami-*.whl grpcio==1.81.1 protobuf==6.33.5
cargo check --offline --locked --release -p yami-router
cargo build --offline --locked --release -p yami-router --features dev-endurance-probe
"$venv/bin/python" -EsB development/tooling/check_next_transfer_endurance.py \
  target/release/yami-router --scratch-parent "$scratch" --corpus "$corpus" \
  --profile M --part-bytes 65536 --interruptions 3 --timeout 75 --dev-cleanup-probe \
  > "$evidence/smoke.jsonl" 2> "$evidence/smoke.stderr"
```

The driver creates a private `probe` subdirectory, passes its path in `YAMI_DEV_ENDURANCE_PROBE_DIR`, and installs `<generation>.arm.json` atomically before issuing the barrier Publish. The file contains `cycle`, `generation`, `upload_request_id`, and `barrier_id`. The router writes `<generation>.occupied.json`, `.driver_dropped.json`, and `.response_dropped.json` by rename; all echo the key. The driver copies the checked observations to stdout, then verifies readback before advancing. Missing observations time out with the exact key and event. The driver deletes the private directory when done.

The receiver poll/arm, successful slot send, and start of receiver teardown are serialized by a probe-only mutex. The first send after arming must be a `Delivery`. Positive occupancy is reported after `Permit::send`, while receiver teardown cannot race that observation. The hold never drains the frame to count it. On driver exit the probe validates that the same request still owns an incomplete staging allocation, then records after dropping the connection, small receiver/lookahead and handoff sender. The registry sender is removed during disconnect before this record. The response field order records after the receiver and its retained frame are dropped. `handed_to_tonic` counts frames returned from that response stream, including setup and barrier frames; the positive handoff observed in this control is a separate frame. The gauge does not measure tonic/h2/OS allocator disposal. Queue depth and lookahead in `occupied` are sampled at first send, not at the end of the burst; they can still change before cancellation.

## Linux smoke result

The no-feature release-profile check and the feature-enabled release build succeeded. The smoke exited 0 with empty stderr. Linux x86-64 6.18.66, Rust 1.102.0-nightly `e25a27c33`, Python 3.14.10, yami 0.1.1, grpcio 1.81.1 and protobuf 6.33.5.

| Cycle | Generation | Upload / barrier ID | Staging length / capacity, bytes | Held handoff | Tonic handoffs | Driver exit |
| --- | ---: | --- | --- | --- | ---: | --- |
| 1 | 3 | 2 / 3 | 65,536 / 65,536 | 1 `Delivery` | 3 | `inbound_eof` |
| 2 | 5 | 2 / 3 | 65,536 / 65,536 | 1 `Delivery` | 3 | `inbound_eof` |
| 3 | 7 | 2 / 3 | 65,536 / 65,536 | 1 `Delivery` | 3 | `inbound_eof` |

Each cycle confirmed the same incomplete staging at driver exit, then both drop records and generation-specific departure before hash-A readback and before advancing. Tonic handoffs remained at three through teardown. The first-send observations had small queue depth zero, no lookahead and no pending results; this run proves occupied **handoff** teardown, not that those individual queue locations held frames at the observation. The four enqueue ACKs each cycle were protocol checks. The server observed inbound EOF following client RPC cancellation; this was not a simulated link failure.

| Input | SHA-256 |
| --- | --- |
| Exact source archive | `58699174d1b0ff6314e0a2b4a01c4e7986a458a9b443c9500fa87888d5944761` |
| Diagnostic ELF | `e44e63179c04274b116cbdbcb2955df47f4c8b1a9229866eccd3dbf79391d0c2` |
| Installed wheel | `e5686a3307d797e27768dbd9f715fe7204d6df0c059302db88f78148ac4f4e79` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Endurance driver | `0fac4078fc4c575f39dc34047c81d3cd6cfd36319cfae7bc6eef711dde124cab` |

Evidence and exact wrapper commands: `E:/yami-side-work/next-bench-evidence/linux-endurance-654dd03/`. See `smoke.jsonl`, `verification.jsonl`, build logs and `SHA256SUMS`. The VM scratch `/tmp/yr.cQJ6lt1V` was removed after checks for scratch-owned processes and Unix sockets. The driver reported `gate_result: not_assessed`; the provisional 64 KiB target and these three forced cycles do not select a default or satisfy the endurance gate.
