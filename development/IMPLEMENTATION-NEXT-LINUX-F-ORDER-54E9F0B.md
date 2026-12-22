# Linux F: when the snapshot publication can overtake a result

Base: exact `54e9f0b249aa20f013d71d7ffa5f0cc0809fd2cb`. This is a bounded diagnosis of the original `cb07709` M/4 MiB and M/8 MiB failures, with M/2 MiB and L/4 MiB as controls. The original two gate FAILs remain recorded in [the full matrix report](IMPLEMENTATION-NEXT-LINUX-LIVE-F-CB07709.md).

## What the live barrier does

`gated_snapshot` reads part 0, writes `Publish`, waits for an observer on another Connect to see it and commit A, then resumes reading the original Connect. The marker proves observer delivery and commit before the harness resumes reads. It does not prove that the router still had an unselected result part when the publisher wrote, when the router received `Publish`, or when matched `Delivery` entered the small queue.

The router's one-slot response handoff is upstream of tonic/gRPC and HTTP/2. Once the response stream consumes the slot, the driver may select another part even if Python is not calling `read()`. The outbound selector interleaves ready classes and cannot overtake a frame already selected for that stream. A short result can finish traversal of this boundary before a publication becomes ready; the number of parts alone does not say whether it happened.

## Measurements

Use the same M/L fixture revisions and part targets, isolated release ELF and installed wheel. The inventory drains and verifies B, recording exact protobuf and `Chunk.data` lengths. A direct trace wraps the unchanged snapshot sequence and records only application read/write calls. A separate Unix-socket relay observes the actual HTTP/2 DATA stream in both directions, without injecting a pause, throttling the connection, changing any bytes, or logging payloads. Relay timing is diagnostic: it can perturb scheduling and gives a lower bound on how many complete replies have crossed the server transport at each event, not a timestamp for admission or enqueue inside the router.

The serialized B read response is 12,582,950 bytes for M and 33,554,470 for L: fixture bytes plus a 38-byte JSON envelope. The following sizes are full protobuf messages in index order (`×N` means repeated N times); they exclude the five-byte gRPC prefix. Inventory and relay traces use read ID 2.

| Cell | Full protobuf bytes per `ResultPart` | Total parts | Unread by application at `Publish` | Direct order |
| --- | --- | ---: | ---: | --- |
| M/4 MiB | 4,194,316; 4,194,318 ×2; 48 | 4 | 3 | last before Delivery; FAIL |
| M/8 MiB | 8,388,608; 4,194,370 | 2 | 1 | last before Delivery; FAIL |
| M/2 MiB | 2,097,164; 2,097,166 ×5; 48 | 7 | 6 | Delivery before last; PASS |
| L/4 MiB | 4,194,316; 4,194,318 ×7; 48 | 9 | 8 | Delivery before last; PASS |

At 8 MiB the first part carries 8,388,596 data bytes; the second carries 4,194,354. At the other targets the full data parts are exactly the target size; the last carries 38 bytes. All cases read exactly index 0 before beginning the `Publish` write.

In the first relay trace of every case, exactly one complete result frame had crossed the relay in the response direction when the relay observed the complete `Publish` in the request direction, just before forwarding its final bytes. The last complete result frame crossed **after** that mark in all four cases. At the first `Delivery` on the response stream, the counts already across were M/4 **4 of 4**, M/8 **2 of 2**, M/2 **5 of 7**, L/4 **5 of 9**. In the M/4 failure, the relay also saw part 1 before the next application result read completed. Thus the application pause does allow transport progress, but these traces do not show an already-complete response on the wire when Python sends `Publish`. They cannot say whether last was already in the writer slot, was downstream in a partially transmitted response, or was selected while publication parsing/matching was in flight. In particular, M/4 is not a two-part fixture; its short final frame makes a late `Delivery` possible but does not by itself establish a cause.

## Causal control and gate implication

The control uses the real `Connection::complete(Work::Match)`, small queue and `Connection::next_outbound` with a one-slot handoff in a scratch-only Rust test. It drives the selector manually while holding that handoff boundary, without tonic, HTTP/2, client reads or wall-clock timing. It injects the read worker's completed document and the publication worker's matched recipients; it does not test worker timing, subscription matching, or the driver's `select!` ordering. The cut is after part 0, with three schedules: enqueue `Delivery` before another selection, after one more selection, or after the final frame is already slotted.

| When `Delivery` is enqueued | M/4 | M/8 | M/2 | L/4 |
| --- | --- | --- | --- | --- |
| Before selecting part 1 | Delivery before last | Delivery before last | Delivery before last | Delivery before last |
| Part 1 already in writer slot | Delivery before last | **Last before Delivery** | Delivery before last | Delivery before last |
| Final part already in writer slot | Last before Delivery | Last before Delivery | Last before Delivery | Last before Delivery |

All 12 controlled schedules matched the expected order. M/8 has only one post-part-0 opportunity: if that selection wins, there is no unselected result left. M/4 has three opportunities, including the tiny tail; one extra slotted part is insufficient to explain its failure, but selection of the final part before `Delivery` is ready can produce the exact failing order, even without HTTP/2. The mechanism is sufficient under the controlled schedules; the observational traces do not establish which internal transition occurred first in either original live FAIL. They neither prove a scheduler defect nor exclude one.

For the owner: keep the live F upload-abort/commit, snapshot hash checks and observed same-Connect order as separate outcomes. Make the strict `Delivery < last` criterion a controlled scheduling assertion: after selecting part 0, hold the selector before reserving/selecting another result; acknowledge internally that same-Connect `Delivery` is in the small queue, then release and assert the order. Assert separately that an already-slotted final part may precede `Delivery`. A live order check without that causal precondition can report the order it observed but cannot decide readiness-based fairness. If live `Delivery < last` is intended as an unconditional product guarantee even when `Publish` is triggered by the first client read, that is a stronger contract and needs an explicit server/protocol coordination point. A longer fixture or a slower client changes the race rather than establishing readiness.

## Evidence

Raw traces, build provenance, `summary.json`, test source, exit status and SHA-256 manifest are under `E:/yami-side-work/next-bench-evidence/linux-f-order-54e9f0b/`. The first probe logs are retained: its inventory verified B but then fell through to an inapplicable A readback; its relay could time out during teardown after the order assertion. The corrected wrapper exited 0 in all four inventory cases and reproduced both direct and both relay ordering failures with the original assertion, without the teardown timeout. The rerun reproduced the complete-frame counts at Publish and Delivery reported above. `vm-cleanup.log` records that `/tmp/yr.ALICF5C6` was removed after checking for processes and Unix sockets in the scratch.

Linux x86-64 6.18.66, Python 3.14.10, yami 0.1.1, grpcio 1.81.1 and protobuf 6.33.5. Input SHA-256: source archive `8e87daa81de3bfd5ea216ddaaa9bfc5e01d09a73e3676d691656279a85c7f45f`, release ELF `a83991bbb1d49bb48110c0a5a1a3dc4dc5d1e7b7b8dbbe8d90c2934b7c541f5f`, wheel `a32e80bf7c3805d95f5e8439396f614b7a91fbe3ff255b2677437e3494b4d456`, corpus manifest `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`. No tracked gate, corpus or router code changes.
