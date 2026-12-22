# Linux shared Connect: StateWrite multipart fast path

The fast path reduced median synchronous submit from **306.09 to 160.50 ms** and Delivery p99 from **821.52 to 416.12 ms** in one shared Linux comparison. **Delivery p99 still missed the 9.61 ms paired P0 reference, and router RSS excess increased from 469.41 to 578.73 MiB, above the 256 MiB budget.** This is a diagnostic, with no release-gate pass.

## Change and compatibility

`Peer.state_write` still materializes the edits and encodes them synchronously with the existing JSON encoder. If those immutable UTF-8 bytes alone exceed `MAX_FRAME`, it now builds the `StateWrite(upload_bytes=...)` header directly. All other lengths, including JSON equal to `MAX_FRAME`, still use the full inline protobuf `ByteSize()` with the assigned request ID to choose the framing. Exactly 8 MiB of full protobuf remains legal. Multipart still goes through the same header size check, pending entry, FIFO, `memoryview` of the encoded snapshot, and part creation with the same per-frame size, indices and `last` flag. Neither the public API nor the 1:1 writer policy changed.

The Next protocol at `e9851c3` has an inclusive per-frame cap and a positive `uint64` multipart declaration, but no separate total-document numeric upload cap. The router still enforces the declared cumulative size, per-frame cap, index and `last`; resource exhaustion and server-side JSON validation are unchanged. In particular, bytes past the declared length are invalid. No local precheck replaces a router terminal. JSON/UTF-8 errors still precede closed/full/ID-exhausted submission errors, and the same `_submit` assigns IDs and queues operations. `Cancel` still has a reserved slot; writer `started`, disconnect and `OutcomeUnknown` handling are unchanged. Removing the unnecessary allocation can eliminate a failure caused by that allocation.

Focused Python regressions exercise full protobuf exactly at the cap and one over, encoded JSON at and one over the cap, and request IDs 127/128 on either side of a varint boundary. They assert the direct constructor choice, byte-for-byte agreement with the legacy header and part generation, whole-frame bounds and caller mutation after submit. The error regression checks invalid JSON versus closed/full admission and verifies that failed submissions consume no ID or FIFO position. Existing tests cover upload interleaving, wire cancellation and lost write terminals. The autonomous suites passed 20 Peer tests and 3 wire tests before the Linux comparison.

## Linux comparison

Exact `e9851c3abdb909c37026de36a7ad253354edf368` supplied the release ELF, wheel and workload driver for both arms. A separate process for the fast arm loaded the patched `client_next.py` in memory; both arms used the same installed dependencies and the same submit-return marker in the benchmark driver. A fresh router and UDS were used for each of three sequential windows: paired publication-only `P0`, then base and fast with shared RWP/L, 1 MiB parts and unpaced state. Each used stock 1,000 warmup/3,000 timed slots at 100/s and the regular seed/readback and read hashes.

An untimed part of the same run captured SHA-256 of encoded JSON and each serialized outgoing request frame using the actual writer, for both L fixture revisions and request IDs 127/128. This checks bytes without hashing 32 MiB per write on the timed path. Timed rows also retain each write's actual frame lengths.

Both revisions matched across arms: **33,554,532 JSON bytes and 34 protobuf frames per StateWrite**. The timed frame-length vectors also matched the capture after accounting for the request-ID varint. The live ELF SHA-256 was `3cb576e66ed94eec801305a2f2f2a6d81a720be45ccf8c816893c9c5755a7ea5` in every window. All used Python 3.14.10, grpcio 1.81.1 and protobuf 6.33.5. The loaded patch matches `d8d0323e0819a14de4ba351e604f3beade552fe3` after normalizing the Windows checkout's line endings.

| Timed metric | P0 | Base | Fast path |
| --- | ---: | ---: | ---: |
| ACK p99 (ms) | 4.63 | 829.28 | 416.30 |
| Delivery p99 (ms) | 4.61 | 821.52 | 416.12 |
| Synchronous StateWrite submit median / p99 (ms) | — | 306.09 / 456.12 | 160.50 / 224.41 |
| State reads, count (ops/s) | — | 34 (1.13) | 49 (1.63) |
| State writes, count (ops/s) | — | 40 (1.33) | 51 (1.70) |
| State read / write p99 (ms) | — | 1,249.30 / 1,085.15 | 745.72 / 730.40 |
| Router RSS seeded idle / sampled peak / excess (MiB) | 96.00 / 96.04 / 0.04 | 97.30 / 566.71 / 469.41 | 95.66 / 674.39 / 578.73 |
| Client RSS seeded idle / sampled peak / excess (MiB) | 249.80 / 252.98 / 3.18 | 251.48 / 523.89 / 272.41 | 294.11 / 521.66 / 227.54 |

First failure: **none**. All seed writes and readbacks passed, each arm completed 1,000 warmup and 3,000 timed ACKs and deliveries, with no unmatched deliveries, and both driver and router exited cleanly. Delivery p99 was about 43× the paired `max(2 × P0, P0 + 5 ms)` reference even with the patch. Peak client RSS was almost flat; the lower client excess is relative to a higher seeded idle. The fast arm completed more state traffic under the unpaced workload, so the router peak comparison is not a fixed-throughput measurement. A single window per arm cannot attribute the router RSS increase or establish a repeatable tail improvement. The fast path removes the redundant oversized envelope work; synchronous JSON and the other shared-loop and router costs remain.

Raw rows, provenance, byte captures, stock and joined summaries, and replay tooling are in `E:/yami-side-work/next-bench-evidence/linux-fast-e9851c3/`. `vm-cleanup.log` records that the isolated `/tmp/yr.HQPi5waJ` scratch was removed after process and socket checks.
