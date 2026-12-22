# Linux bounded StateRead spool diagnostic

Status: isolated serializer-boundary diagnostic complete; no candidate source change or push.

## Scope and decision

- Candidate worktree: `E:/yami-side-work/next-cutover-candidate-c1ef066` (preserved; no source edits).
- Exact base: `15a84c4575d875689d16c29ed36b3d418559350b`.
- New isolated scratch worktree: `C:/Users/user/.local/share/opencode/worktree/a087cd/next-linux-bounded-spool`, detached at the exact base and retained.
- The retained all-chunks streaming prototype was not modified or repeated.

The current production path returns a complete `Vec<u8>` from the blocking read worker, stores it in `ResultParts`, and copies each outbound `Chunk.data`. A genuinely bounded design is feasible only before that `Vec` exists: validate command structure and snapshot results, serialize into owner-private temporary storage, then read one bounded frame payload at a time from blocking workers. The async router would receive only completed owned chunks. This would require explicit per-connection spool byte/concurrency limits, unique-file ownership, cleanup on success/error/cancel/drop, and a compatibility decision for filesystem behavior. It must not do blocking file I/O on the router task.

The diagnostic therefore added only `state_codec::read_into`, which uses `serde_json::to_writer` against a caller-owned `Write`. It proves the serializer can emit the same bytes without constructing the result `Vec`; it does not pretend that the full `ResultParts`/scheduler integration is complete. A file-backed integration was not forced into this module because the current `Work::Read` and `ResultParts` types, owned protobuf bytes, synchronous `next_outbound`, and cancellation/drop paths need a larger design to guarantee cleanup and backpressure semantics.

## Focused parity and boundedness evidence

Scratch changes:

- `crates/yami-router/src/state_codec.rs`: `read_into(snapshot, json, output)` validates the same command and serializes through `serde_json::to_writer`.
- `crates/yami-router/src/state_codec/tests.rs`: `read_into_matches_buffered_encoding_with_bounded_sink_writes` compares byte-for-byte output with `read` and uses a sink that accepts at most 7 bytes per write.

Scratch archive SHA-256: `F98C9AD0AD4A366BFD0BF70889785840FF1A26225C43AD24E27E0921AD7AE1C9`.

Linux connection and headroom before build:

```text
vmssh status
pc
user=user
os=Linux 6.18.66
disk=/dev/sda1        52G   42G  7.6G  85% /
```

Exact VM command:

```text
vmssh put <scratch-archive> /tmp/next-linux-bounded-spool-15a84c4.tar.gz
vmssh --timeout 1200 run -- sh -lc 'set -eu; df -h /; rm -rf /tmp/next-linux-bounded-spool-src /tmp/next-linux-bounded-spool-target; mkdir /tmp/next-linux-bounded-spool-src; tar -xzf /tmp/next-linux-bounded-spool-15a84c4.tar.gz -C /tmp/next-linux-bounded-spool-src; cd /tmp/next-linux-bounded-spool-src; CARGO_TARGET_DIR=/tmp/next-linux-bounded-spool-target cargo test --offline --locked -p yami-router state_codec --lib; status=$?; rm -rf /tmp/next-linux-bounded-spool-src /tmp/next-linux-bounded-spool-target /tmp/next-linux-bounded-spool-15a84c4.tar.gz /tmp/.cargo; df -h /; exit $status'
```

Measured result: build succeeded; **9 passed, 0 failed, 0 ignored, 45 filtered out**. The new parity test passed, along with invalid JSON atomicity, depth/resource limits, wildcard projection, escaping, and existing state codec behavior. The command's final shell status was 1 only because `/etc/bash_logout` references an unset variable under `set -u`; the test process itself completed successfully and cleanup completed.

Post-cleanup checks:

```text
Filesystem      Size  Used Avail Use% Mounted on
/dev/sda1        52G   42G  7.6G  85% /
scratch-clean
```

The task-owned source extraction, Cargo target, archive, and `/tmp/.cargo` were absent. The local temporary archive was also removed. No unrelated VM files were touched.

## Gate decision and remaining blocker

No matched 1 MiB RWP/L run was performed. The tested change is not an end-to-end result path and therefore cannot validly report RSS, latency, frame delivery, cancellation, or backpressure. Running the workload against it would not measure the proposed bounded representation. Existing corrected matched evidence remains the relevant gate: baseline shared RWP/L at matched 1 MiB server/client targets completed 3000/3000 operations but recorded about `+420.27 MiB` router RSS and failed the 256 MiB RSS and delivery gates.

The next defensible experiment is a separate isolated revision implementing a real file-backed `ReadSpool` with: a hard byte limit, bounded active spools per connection, private securely-created files, blocking reads/writes only in `spawn_blocking`, publication only after serialization closes successfully, and cleanup tests for success, serializer failure, timeout, cancellation, disconnect, and stalled output. Until those semantics are implemented and verified, this diagnostic establishes serializer feasibility and a concrete integration boundary, not a release candidate or RSS improvement.
