# Linux shared Connect: synchronous StateWrite submission

**Finding:** In one instrumented Linux shared window, synchronous StateWrite submit took a median **373.02 ms**. JSON checks/encoding and UTF-8 conversion accounted for **223.85 ms** of median wall time; construction and sizing of the oversized inline protobuf accounted for **136.00 ms**. Admission, switching to multipart, header serialization and queueing together took **0.124 ms**. A direct multipart header is a candidate for avoiding the second cost; the first still blocks the loop. Keep the production path and 1:1 scheduling as-is.

## Starting evidence

The prior `442745d` shared 1 MiB trace ties publish `seq 1270` (request 1308) to an earlier publication whose gRPC Future was already complete. During that publication's 338.26 ms completion→writer-resume interval, state write 1383 spent **337.890 ms** in its synchronous submit. Its own first writer entry was another **38.092 ms after** submit returned. Its request carried 34 serialized frames (10-byte header and 33 upload parts), totaling 33,554,967 protobuf bytes. Those marks establish the synchronous span and exclude actual chunk creation and sending from it; they cannot identify what occupied the span internally.

## Code and control

`Peer.state_write` materializes `list(edits)`, runs `json.dumps` (compact separators, `ensure_ascii=False`, `allow_nan=False`, including JSON encoder checks), encodes the output string as strict UTF-8, builds `StateWrite(json=data)` and embeds it in `ClientFrame`. `_submit` checks connection/pending/ID, sets the ID, sizes the full inline envelope, switches the `oneof` to `upload_bytes` for oversized envelopes, serializes/checks the resulting frame, creates the ticket and pending entry, appends the FIFO command and wakes the writer. `_Pending` holds a view of immutable encoded bytes for multipart. The writer constructs and sizes each chunk later with `_upload_frame`; it alternates commands and parts 1:1.

The existing trace cannot split the JSON and protobuf work, so one dev-only shared RWP/L 1 MiB control ran on `c6887e64a9e0fdfd804b6d38b6a5f3cc25803422`. Router, Python client and workload driver sources are unchanged from `442745d`. The control reused the corpus manifest, seed/readback and read hashes, 400 warmup and 1,600 timed slots at 100/s, UDS, one driver process, and unpaced state. In-memory marks bracketed the synchronous expressions and used monotonic wall time and current-thread CPU time. Temporary lifetimes and the marks themselves can affect attribution at expression boundaries; in particular, the envelope stage includes releasing the temporary body, and the UTF-8 stage includes releasing the JSON string. `json.dumps` validation and encoding are interleaved and measured together. Publish submit and write-entry marks tie queue delays to the same `seq`. The installed wheel and release ELF were unmodified; the short window is not scored.

## Measured stages

The 19 timed writes each encoded 33,554,532 JSON bytes and sent 34 frames totaling 33,554,967 protobuf bytes. All 34 frame lengths matched historical request 1383 in order. The corpus and unchanged encoder provide workload continuity; the trace stores lengths rather than payloads. Timed submit ranged from **285.53 to 511.78 ms** (warmup median **379.34 ms**, four writes).

| Timed stage | Median wall (ms) | Median thread CPU (ms) | Max wall (ms) |
| --- | ---: | ---: | ---: |
| Materialize edits list | 0.007 | 0.006 | 0.030 |
| `json.dumps`: encoder checks and JSON text | 175.155 | 162.345 | 311.923 |
| UTF-8 encoding / release text | 56.083 | 47.368 | 84.479 |
| Construct protobuf `StateWrite` | 4.515 | 4.180 | 32.637 |
| Construct `ClientFrame` / release temporary body | 100.001 | 93.241 | 151.042 |
| Admission and request ID | 0.030 | 0.025 | 0.047 |
| Inline envelope `ByteSize()` | 31.379 | 29.406 | 86.742 |
| Switch to multipart header | 0.030 | 0.028 | 0.048 |
| Serialize/check multipart header | 0.015 | 0.014 | 0.020 |
| Create ticket/pending entry, enqueue and wake | 0.045 | 0.045 | 0.174 |
| `_submit` return through `state_write` return mark | 0.005 | 0.005 | 0.009 |
| Return to driver mark, including local cleanup | 3.262 | 3.068 | 4.864 |

Grouped medians above are computed by summing the relevant stage spans within each write before taking the median. JSON + UTF-8 took **201.43 ms** of median thread CPU; oversized body + envelope + `ByteSize()` took **127.54 ms**. The CPU measurements support substantial synchronous work on the event-loop thread in both groups. They do not identify the exact split inside historical request 1383, establish the allocator/backend breakdown, or measure the speedup of a replacement.

First failure: **none**. All three seed writes and three readbacks passed. Warmup completed 400 ACKs, 400 deliveries, four reads and four writes; timed completed 1,600 ACKs, 1,600 deliveries, 13 reads and 19 writes (0.81/1.19 state ops/s, respectively). No unmatched deliveries or trace omissions; driver and router exited cleanly. Timed ACK/Delivery p99 were **1,050.53 / 1,050.21 ms**. In this window, `seq 1176` waited **1,112.41 ms** from publish submit to write entry; **416.80 ms** overlapped synchronous StateWrite request 1283. That joins the spans on the same `seq` and shows why even removing the oversized envelope work would leave publication delays. This is a single diagnostic window, with no replay of the original `seq 1270` event and no throughput or gate claim.

## Compatibility assessment

`state_write` returns a ticket synchronously only after local preparation/admission. Caller code can reuse or mutate nested inputs after return because the pending command refers to encoded bytes, not the original graph. A shallow `list` copy alone does not freeze nested documents. Today iterator consumption, `json.dumps` checks and UTF-8 encoding happen before queue admission; they can fail synchronously (for example `TypeError`, `ValueError`, `UnicodeEncodeError`) even when the peer would also reject admission. Server-side state validation remains an operation terminal; the client JSON encoder is not the state schema validator.

- **Transparent background encode is not equivalent.** Deferring encoding permits caller mutations to change the snapshot and moves local errors past return. Taking a deep snapshot first adds synchronous traversal, allocation and potentially different user-code/validation behavior. Assigning a request ID after async preparation lets later commands overtake; reserving before preparation changes admission/error timing and either blocks later commands or requires a different ordering contract. IDs on the wire must increase. Cancel is a separate command for an existing ticket; `started` is set before the first write await and controls `OutcomeUnknown` on disconnect. A preparation job must not silently acquire those semantics. A caller that waits synchronously for a worker still blocks the event loop; thread offload can also contend for the GIL, and a process adds snapshot/IPC and completion-order costs.
- **Potential internal fast path for envelope work.** For `len(data) > MAX_FRAME` the complete inline protobuf cannot fit regardless of request ID. A direct multipart header could avoid constructing the oversized `StateWrite(json=data)` and enclosing message in this case. Keep the existing full-frame sizing for all other lengths (tags, nested length prefixes and request-ID varints matter), existing header serialization and size checks, exact encoded bytes, part slicing/limits, FIFO and pending/ticket transitions. Test byte-for-byte header and upload equivalence across part/frame and ID-varint boundaries; ensure allocator-failure timing is acknowledged if removing large copies. This does not remove JSON preparation.
- **Explicit preparation is a distinct API, if needed.** A helper could produce an immutable, validated document with the same encoder and a submit path could consume it synchronously through ordinary admission/order. Errors from preparation occur at the helper call by design; submission order is the order in which prepared or regular commands are submitted. An arbitrary raw-bytes bypass would lack the existing encoder contract. A replacement encoder inside `state_write` would need exact UTF-8 bytes, supported Python types/coercions, number/Unicode behavior and synchronous errors with the same precedence. Such changes need their own compatibility evidence, not a preencode benchmark.

The bounded follow-up candidate, if pursued, is a byte- and behavior-equivalence check for the direct multipart header with the stock encoder. Keep the existing local encoder-before-admission error precedence, cancellation slot, `started` transition and disconnect classification; exercise oversized writes on closed/full peers, plus explicit cancel and disconnect before/after first write. This control ran normal traffic and does not establish those edge-case behaviors for a proposed implementation.

## Evidence

Raw rows, replay scripts, binary/wheel/source provenance, and `summary.json` are under `E:/yami-side-work/next-bench-evidence/linux-submit-c6887e6/`. Run `tooling/yami_submit_summary.py <evidence-directory>/shared-probe` for the per-request join. `tooling/yami_peak_manifest.py <evidence-directory> --verify` verifies the bundle. `vm-cleanup.log` records removal of `/tmp/yr.cB1nKuVl` after checking for processes and sockets in that scratch.
