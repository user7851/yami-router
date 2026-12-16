# Module: relax same-Connect read observation order

- [x] Update `development/tooling/check_next_transfer_gate.py` so the read gate
  accepts either observed order for the same-Connect `Delivery` and final
  `ResultPart`.
- [x] Preserve correlation and integrity checks: Delivery request ID `0`, owner,
  generation, and publication payload; ResultPart request ID, contiguous indexes,
  non-empty data, final marker, and the held/new snapshot hashes.
- [x] Preserve upload pause progress, delivery deadlines, snapshot/abort/commit,
  frame, hash, and diagnostic-specific held-order assertions elsewhere in the
  harness.
- [x] Run the smallest meaningful static and harness-unit verification without a
  Rust build or production change.

