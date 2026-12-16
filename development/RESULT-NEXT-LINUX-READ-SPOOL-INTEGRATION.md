# Linux bounded ReadSpool integration

Status: isolated end-to-end implementation compiles and its focused delivery test passes; pinned Linux performance experiment remains open.

## Implementation

- `crates/yami-router/src/state_codec.rs` now exposes `read_into`, preserving the buffered serializer's command validation and JSON bytes while writing through a caller-owned `Write`.
- `crates/yami-router/src/next_connect/connection.rs` adds `ReadSpool`, a unique temp-file result with `Drop` cleanup, a 64 MiB byte ceiling, and a two-active-spool per-connection ceiling.
- Serialization and every spool read run in `JoinSet::spawn_blocking`. The async connection publishes only completed chunks; it never reads the file or grows a prefetched chunk queue beyond one chunk per result.
- Publication occurs only after serialization, flush, metadata, and size validation succeed. `forget` releases the active-spool reservation; timeout, cancel, disconnect, and normal completion drop the owner-private file.
- Chunks use the configured `part_bytes` pacing and reduce against the real request ID/index envelope so full protobuf frames stay within `FRAME_LIMIT`.

## Evidence

Worktree: `E:/yami-side-work/next-cutover-candidate-c1ef066`, branch `delivery/next-cutover-candidate`, with pre-existing unrelated candidate edits preserved.

Focused command:

```text
CARGO_TARGET_DIR=cq-build-scratch/read-spool-target cargo test --offline --locked -p yami-router next_connect::tests::multipart_commit_abort_and_read_consistency_with_small_commands --lib
```

Result: `1 passed, 0 failed, 53 filtered out`. This test exercises large state delivery, small-frame progress, multipart state commit, abort, and read consistency through the integrated worker/result/scheduler path. `git diff --check` passed.

Earlier focused `next_connect --lib` run reached 14/15 before the final pacing fix; the previously failing test then passed after restoring configured `part_bytes` pacing while retaining envelope capping.

## Cleanup and blocker

After each build/test, the task-owned `cq-build-scratch/read-spool-target` was removed. E: had 6.85 GB free initially and remained available after cleanup; no `yami-read-spool-*` files remained in the local temp directory. No source was pushed.

`vmssh status` succeeded: Linux 6.18.66, `/dev/sda1` 52G total, 7.6G available, 85% used. A matched pinned 1 MiB RWP/L run was not performed because this pass did not produce and transfer a pinned Linux archive/binary to the exclusive slot. Therefore there are no valid Linux RSS, delivery-p99, spool-capacity, or frame-throughput claims. Remaining work is the Linux pinned run plus explicit cleanup/error/backpressure matrix tests.
