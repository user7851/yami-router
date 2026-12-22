# Linux result encoding memory

Status: complete; no compatible production change justified.

## Scope and provenance

- Candidate worktree: `E:/yami-side-work/next-cutover-candidate-c1ef066`.
- Exact source base tested: `15a84c4575d875689d16c29ed36b3d418559350b`.
- No candidate commit or push was made. Existing worktree changes were preserved.
- Required first Linux command: `vmssh status`.
- Linux observed before the run: kernel `6.18.66`, root `/dev/sda1`, 52G total, 42G used, 7.6G free (85%). After cleanup: 43G used, 7.3G free (86%).

## Ownership review and decision

The actual result path is `crates/yami-router/src/next_connect/connection.rs`:

1. A completed `StateRead` produces one complete `Vec<u8>` and `ready_result` stores it in `ResultParts`.
2. `ResultParts::next` slices the retained JSON and calls `.to_vec()` to create the owned `wire::Chunk.data` payload.
3. The result queue stores request IDs, preserving ordering, snapshot isolation, deadlines, cancellation/error behavior, and frame scheduling.

The wire contract in `development/protocol/router_link_next.proto` defines `Chunk.data` as protobuf `bytes`, represented by an owned `Vec<u8>` in Rust. Consequently, each outbound frame must own its payload while the complete source remains available for later chunks. There is no source-local ownership transfer in the current layout that both avoids a second full-size allocation and preserves the API/wire behavior.

The previously rejected `Vec::split_off` approach was not repeated: it allocates a new suffix buffer while the original allocation remains attached to the emitted prefix. Shrinking or pre-chunking has the same fundamental problem (or retains the complete source plus all parts). A bounded/chunked encoder would need to change the representation before serialization, which is outside this smallest compatible source-local module and requires a separate design/provenance exercise.

## Focused Linux regression

The exact-base archive was uploaded to the VM, extracted in `/tmp/linux-chunked-src`, and tested with an isolated target directory. Disk capacity was checked before the build/run.

Repeatable command:

```text
vmssh status
vmssh put <candidate>/\.linux-chunked-15a84c4.tar.gz /tmp/linux-chunked-15a84c4.tar.gz
vmssh --timeout 1200 run -- sh -lc 'rm -rf /tmp/linux-chunked-src /tmp/linux-chunked-target; mkdir /tmp/linux-chunked-src; tar -xzf /tmp/linux-chunked-15a84c4.tar.gz -C /tmp/linux-chunked-src; cd /tmp/linux-chunked-src; df -h /; CARGO_TARGET_DIR=/tmp/linux-chunked-target cargo test --offline --locked -p yami-router next_connect --lib; status=$?; rm -rf /tmp/linux-chunked-src /tmp/linux-chunked-target /tmp/linux-chunked-15a84c4.tar.gz; df -h /; exit $status'
```

Result: build succeeded; **14 passed, 0 failed, 0 ignored, 39 filtered out**. The regression covered result-part sizing against Prost, full-frame limits, ordering/scheduling, deadlines and cancellation, snapshot/read consistency, multipart behavior, and RPC cleanup. The task-owned source extraction, Rust target/cache, archive, and test log were removed after the run.

## Paired diagnostic decision

No new RWP/L diagnostic was run. The required diagnostic would have been meaningful only for a defensible candidate implementation. This review found none without changing the upstream result representation or introducing a second full-size allocation. Existing corrected matched evidence already records baseline shared RWP/L at 1 MiB server/client targets with 3000/3000 completed operations, 33 result parts, 4823.892 ms delivery p99, and +420.27 MiB router RSS; it fails both the paired delivery and 256 MiB RSS gates. See `RESULT-NEXT-LINUX-AB-CORRECTION.md` lines 28–39.

This module therefore closes as a precise implementation blocker, not as a passing memory optimization. A future experiment must serialize into bounded reusable chunks before the complete JSON `Vec<u8>` exists, or revise the wire/result ownership design while revalidating frame bytes, ordering, snapshot isolation, deadlines, failures, matched state work, and exact provenance.
