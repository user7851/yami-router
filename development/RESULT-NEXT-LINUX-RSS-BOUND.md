# Linux RSS bound candidate

Status: blocker recorded; no compatible production change justified.

## Required connection and scope

The first Linux command was `vmssh status`.

Observed Linux state: kernel `6.18.66`; root disk `/dev/sda1`, 52G total, 7.6G free (85%). The completed state-sharing A/B and corrected baseline were not repeated. No push was performed.

## Candidate inspected

The concrete source-local overlap is `crates/yami-router/src/next_connect/connection.rs`, where `ResultParts` retains the complete encoded JSON while `next()` clones each outbound chunk. This preserves one-Connect ordering, snapshot consistency, timeout/error handling and wire framing, so it was the only candidate prototyped.

The attempted ownership change used `Vec::split_off` to retain a suffix. It is not a valid memory-reduction mechanism: `split_off` allocates a second buffer for the suffix while the emitted prefix retains the original allocation. During multi-part delivery this can increase, rather than reduce, concurrent allocation. It was therefore discarded and the candidate source was restored with no net code change.

## Functional regression

Before any diagnostic workload, the prototype was checked in an isolated VM source scratch with:

```text
CARGO_TARGET_DIR=/tmp/linux-rss-bound-target cargo test --offline --locked -p yami-router next_connect --lib
```

Result: 14 passed, 0 failed. This validates the existing result-part sizing, ordering, timeout/error, upload/read consistency and connection tests against the temporary prototype. No RSS diagnostic workload was run because the candidate failed the compatibility review above.

## Measured blocker and next experiment

There is no safe source-local allocation transfer in the current `ResultParts` layout: the wire chunk owns a copied slice, and moving the suffix with `split_off` creates another allocation. A valid next experiment should change the representation before encoding, or use a bounded reusable/chunked encoder whose ownership is explicit, then rerun the same focused regression followed by one fixed RWP/L diagnostic with exact source provenance, matched 1 MiB server/client part targets, unchanged gate parameters, and identical state work. The diagnostic must record peak live encode/result capacity and frame bytes; it must not use `malloc_trim` as a production prescription.

## Cleanup

Task-owned `/tmp/linux-rss-bound-src`, `/tmp/linux-rss-bound-target`, and `/tmp/linux-rss-bound-source.tar.gz` were removed after the test. The local temporary archive was removed as well. No unrelated VM paths were touched. Existing raw evidence was preserved.
