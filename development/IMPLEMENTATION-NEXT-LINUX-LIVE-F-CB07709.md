# Linux live F and frame boundaries on `cb07709`

**Linux live F: 10/12 pass; M at 4 MiB and 8 MiB fails the required same-Connect ordering. Frame boundaries pass in both directions.**

## Scope and provenance

Independent Linux run on exact `cb077093239384a38dc8bafd018ecef2b5f40d4a` from a tracked-source archive. The standalone router was built with `cargo build --offline --locked --release -p yami-router`. The existing corrected `check_next_transfer_gate.py` ran outside the source tree with the installed `yami 0.1.1` wheel in an isolated venv. Each cell starts a fresh router and Unix socket. Linux x86_64, kernel 6.18.66; Python 3.14.10, grpcio 1.81.1 and protobuf 6.33.5. Installed Python package modules were compared with the wheel and archived source. All corpus payload lengths and SHA-256 hashes were checked against the manifest.

| Artifact | SHA-256 |
| --- | --- |
| Tracked source archive | `84b339b78b4d4887621c20215dc079cab094a3c308cd7b9a19c52466ae378254` |
| Release router ELF | `e478229050f011bc347f29cad4040723bff82bd286e795d7e01e5580c0befdef` |
| Installed wheel | `66ab1a44f4909b75a7a4fbc206913c0e39893971a1262abed861d02828271a30` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

The first launcher used Python `-I`, which removed the script directory from the import path. All 13 invocations failed at `import run_next_bench` before starting a router. Those logs and the original launcher are retained. The rerun changed the launcher flags to allow sibling imports while disabling Python environment overrides and the user site. The tracked gate harness was unchanged.

## Gate observations

Each F cell targets one part size in both directions; at 8 MiB the complete serialized frame still has to fit the cap. A passing cell requires publication delivery while the upload is paused after part 0, EOF preserving A on abort, resumed upload committing B, and same-Connect `Delivery` before the final `ResultPart`. The held read must return B; a new read after the concurrent write must return A. This checks observed frame ordering and hashes; the client barrier does not measure when the router serializes a frame already buffered by gRPC.

| Part target | M status / exit / first error | L status / exit / first error |
| --- | --- | --- |
| 64 KiB (65,536) | PASS / 0 / — | PASS / 0 / — |
| 256 KiB (262,144) | PASS / 0 / — | PASS / 0 / — |
| 1 MiB (1,048,576) | PASS / 0 / — | PASS / 0 / — |
| 2 MiB (2,097,152) | PASS / 0 / — | PASS / 0 / — |
| 4 MiB (4,194,304) | FAIL / 1 / `AssertionError: final ResultPart arrived before same-Connect Delivery` | PASS / 0 / — |
| 8 MiB (8,388,608) | FAIL / 1 / `AssertionError: final ResultPart arrived before same-Connect Delivery` | PASS / 0 / — |

Abort preserved A and commit installed B in all 12 cells. The ten passing cells also verified both read hashes and delivery ordering. The two failing cells stopped at the ordering assertion, before verification of the held-read and subsequent-read hashes. The failure is an observation of frame order with this harness; this run does not establish why that order occurred. No tracked harness fix was confirmed or applied. The two live failures were retained without reruns.

`frames`: **PASS / exit 0 / no failure**. Tests exercised full protobuf envelopes of 8,388,607, 8,388,608 and 8,388,609 bytes in each direction. At cap−1 and cap, inbound writes committed and outbound deliveries arrived at the exact size with valid ACKs. At cap+1 the inbound frame caused `OUT_OF_RANGE` and readback confirmed the previous commit; the oversized outbound delivery returned correlated `FRAME_TOO_LARGE` instead of delivery.

The Linux F matrix does not pass in full. No default was selected. Slow-reader, scalar and 100-abort endurance checks were outside this run.

Per-cell status, first failure and original tracebacks are under `E:/yami-side-work/next-bench-evidence/linux-f-cb07709/`, with the failed launcher attempts kept separately. SHA-256 verification covers the exact source archive, live-run inputs and downloaded logs. Cleanup verified no processes or Unix sockets were using `/tmp/yr.8UoqQt46` before removing it.
