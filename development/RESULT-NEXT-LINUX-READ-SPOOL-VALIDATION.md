# Linux ReadSpool validation

Status: isolated diagnostic validated for focused correctness and lifecycle/race behavior; no candidate source change or push. The matched Linux performance pair remains unrun because the required exact-base control artifacts were not available.

## Provenance and isolation

- Candidate: `E:/yami-side-work/next-cutover-candidate-c1ef066`, preserved with its pre-existing dirty files and hunks. No candidate source or unrelated artifact was edited.
- Isolated worktree: `C:/Users/user/.local/share/opencode/worktree/a087cd/next-linux-bounded-spool`.
- Base: `15a84c4575d875689d16c29ed36b3d418559350b`.
- Isolated diagnostic commit: `17b4526d97d17116abfeb284ae5a04d5a16318be`.
- Archive: `E:/yami-side-work/next-linux-bounded-spool-17b4526.tar.gz`.
- Archive SHA-256: `EFD64C41F1AF3F5614BE58ACCFDCD485E4EE02CF25CC3C09CB86D5A0E0D6DBCA`.
- Changed isolated files only: `crates/yami-router/src/next_connect/connection.rs`, `crates/yami-router/src/state_codec.rs`, and `crates/yami-router/src/state_codec/tests.rs`.

The isolated variant retains the earlier byte-parity/bounded-sink test and adds the file-backed diagnostic: a 64 MiB spool ceiling, two active spools per connection, owner-private `Drop` cleanup, blocking serialization/file reads, publication only after successful serialization and validation, and one asynchronous chunk read at a time.

## Linux focused validation

First command was `vmssh status`: Linux `6.18.66`, root disk 52 GiB total, 7.6 GiB free. The isolated archive was transferred and tested only through `vmssh`.

Command:

```text
vmssh --timeout 1200 run -- sh -lc '... CARGO_TARGET_DIR=/tmp/next-linux-bounded-spool-target cargo test --offline --locked -p yami-router next_connect --lib; ... rm -rf /tmp/next-linux-bounded-spool-src /tmp/next-linux-bounded-spool-target /tmp/next-linux-bounded-spool-17b4526.tar.gz /tmp/.cargo ...'
```

Result: **14 passed, 0 failed, 0 ignored, 40 filtered out** in 1.96 seconds. This included multipart read consistency, frame-limit sizing, malformed serialization/failed upload handling, timeout, cancellation, disconnect cleanup, pending-capacity release, and admission/resource-exhaustion behavior. The active-spool counter is released through `forget` on completion, failure, timeout, cancel, and disconnect; `ReadSpool::Drop` removes the private file, including worker completion after the request has been forgotten. Chunk reads and serialization both remain in blocking workers.

Remote cleanup completed in the same command: source extraction, target directory, transferred archive, and task-owned `/tmp/.cargo` were removed. Final VM free space was 7.3 GiB. No local Rust target was created by this validation.

## Matched-pair decision

No P0/shared RWP/L pair was run. The benchmark harness requires an exact-base control and variant router binary, matching installed wheel/runtime, seeded corpus, and the preserved 1 MiB server/client setup. This pass produced and pinned only the isolated diagnostic archive; it did not produce the exact-base control binary/wheel or transfer a complete pinned benchmark bundle. Running one arm or substituting historical artifacts would not be a valid matched comparison, so there are no RSS, spool-byte, active-file, frame-size, or delivery-p99 claims here.

The existing corrected baseline remains historical evidence only: shared RWP/L at matched 1 MiB previously completed 3000/3000 but recorded approximately `+420.27 MiB` router RSS and failed the delivery/RSS gates. This diagnostic correctness pass does not establish a release or cutover decision.
