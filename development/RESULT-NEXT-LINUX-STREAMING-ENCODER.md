# Linux streaming StateRead encoder prototype

Status: isolated prototype verified; no candidate integration or push.

## Scope and provenance

- Candidate worktree: `E:/yami-side-work/next-cutover-candidate-c1ef066`.
- Exact base: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Isolated worktree: `E:/yami-side-work/next-cutover-streaming-scratch`, detached at the same SHA.
- Candidate worktree source edits were preserved and remain untouched. The scratch changes were not committed or pushed.
- The scratch implementation is the retained ResultPart design applied to this exact base: `state_codec::read_into` serializes through `serde_json::to_writer`; `PartWriter` owns bounded payload buffers; prepared buffers move directly into `Chunk.data`; old buffered splitting remains for small part sizes and write/delete.
- Scratch archive SHA-256 used for the VM run: `51D8DA0F8477C738019EB2652E2FC2C995C242145CCBE29CA355C5971956DA3E`.

## Why this representation

The base path creates one complete JSON `Vec<u8>` in the blocking read worker, retains it in `ResultParts`, and copies each emitted slice into a second `Chunk.data` allocation. The isolated representation changes ownership before serialization: it keeps one fill buffer at a time, queues completed owned buffers, and moves each buffer into the existing outbound frame. It preserves the existing request-ID result queue, one output slot, snapshot capture, deadlines, cancellation, error mapping, and scheduling path.

This is bounded per chunk, not bounded for the complete response: all prepared chunks remain private until serialization succeeds so malformed commands/serializer failures cannot publish a partial result. The prior ResultPart measurements quantify that limit: for one 33,554,470-byte L result at 1 MiB parts, prepared payload capacity was 33,554,560 bytes versus 37,749,192 bytes for the historical monolithic buffer, with a 4 MiB ready-capacity reduction and a 5 MiB first-emission reduction. The follow-up diagnostic remained above the 256 MiB RSS gate, so this prototype does not establish an RSS fix.

## Focused correctness verification

Linux was accessed only through `vmssh`. Initial VM disk state was 7.1 GiB free, 86% used. The complete modified scratch tree was extracted under `/tmp/next-cutover-streaming-src` with `CARGO_TARGET_DIR=/tmp/next-cutover-streaming-target`.

Command:

```text
CARGO_TARGET_DIR=/tmp/next-cutover-streaming-target cargo test --offline --locked -p yami-router next_connect --lib
```

Result: **17 passed, 0 failed, 0 ignored, 39 filtered out**.

The focused set covered:

- byte-for-byte and per-frame equality against the legacy splitter;
- exact-size large output containing UTF-8, escaping, and arbitrary-precision digits;
- request-ID and chunk-index varint transitions;
- inclusive frame cap and the `R-1 + 1` final-chunk rule;
- malformed, duplicate-key, empty-command, and depth-limit errors;
- prepared-buffer pointer transfer into `Chunk.data`;
- held output-slot ordering, cancellation, and suppression of late completion;
- existing `next_connect` frame-limit, snapshot, multipart, deadline, and cleanup tests.

The VM cleanup trap removed the task-owned source extraction, Cargo target/cache, archive, and patch files after the build. Final VM disk state was 7.1 GiB free, 86% used; no task-owned compiler processes or `/tmp/next-cutover-streaming*` paths remained.

## Decision and limits

The isolated experiment demonstrates a viable internal representation and preserves the wire/scheduling semantics in focused tests. It is not a bounded-RSS solution because all chunks are collected before publication, and the retained Linux follow-up did not pass the RSS gate. No fixed RWP/L diagnostic was repeated here: without a release-ready candidate and with prior matched-work evidence already showing the all-chunks design above the RSS budget, another run would not distinguish allocator retention or transport effects. Keep this as design evidence; do not integrate from this scratch result without a new matched diagnostic and release review.
