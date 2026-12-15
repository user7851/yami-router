# Windows F: deterministic L/8 MiB selector control

The original [Windows live L/8 on `5a1dbe0`](IMPLEMENTATION-NEXT-WINDOWS-L8-ORDER.md) remains **FAIL**: the harness observed `last` before its same-Connect `Delivery` and stopped there. This is the Windows port of the [Linux deterministic selector control](IMPLEMENTATION-NEXT-LINUX-F-ORDER-54E9F0B.md), for the exact L/8 geometry proposed in the [contract review](IMPLEMENTATION-NEXT-WINDOWS-L8-CAUSAL-CONTROL.md).

## Observed orders

The exact Windows library test passed all three schedules (`1 passed`, 54 filtered out). `pN` is result part index N; `ack` is the publish ack.

| Own `Delivery` enqueued | Observed slot-drain order |
| --- | --- |
| Before selecting part 1 | `p0 delivery p1 ack p2 p3 p4:last` |
| After selecting part 1, held in the slot | `p0 p1 delivery p2 ack p3 p4:last` |
| After selecting part 4, with `last` held in the slot | `p0 p1 p2 p3 p4:last delivery ack` |

Each schedule produced five parts, with `Chunk.data` lengths 8,388,596 / 8,388,594 / 8,388,594 / 8,388,594 / 92 bytes. The first four full protobuf envelopes were each 8,388,608 bytes; the final envelope was 102 bytes. Under these controlled schedules one already-slotted non-final part was insufficient to put `last` first. An already-slotted `last` was sufficient; this does not establish that it was already slotted in the original live failure.

## Method and reproduction

Use exact `0c05234a9d5a40a1e181b948380009dac8a5d2bd`. The evidence launcher extracts `git archive` into one private Windows scratch directory, verifies the archive commit, regenerates the published synthetic corpus, and checks the generator, manifest and `history-L-B.json` against the recorded hashes. It appends only a `#[cfg(test)]` module declaration in the archived copy of `connection.rs` and adds the test alongside it. The launcher uses the pinned Rust toolchain and the local Cargo dependency cache with `--locked --offline`.

```powershell
& 'E:/yami-side-work/next-bench-evidence/windows-l8-control-0c05234/Invoke-L8Control.ps1' `
    -Repository '<checkout with 0c05234>'
```

The probe feeds the complete read document for request 2 to `Connection::complete(Work::Read)`, then controls production `next_outbound` with a one-element channel. It completes `Work::Match` for publish request 3 with its own session as the sole matched recipient and checks both the queued `Delivery` and `PublishAck(queued=1, skipped=0)`. It explicitly fills the lookahead before the next selection. The assertion checks the entire slot-drain order, request IDs, sender generation, contiguous part indices, `last`, per-part protobuf and data lengths, and reconstructed document bytes. The fixture value is 33,554,432 bytes; the read document with its JSON envelope is 33,554,470 bytes.

The probe injects completed work and controls selection directly. It does not test live matching, the driver’s `select!` timing, tonic, TCP or Python reads. Therefore it cannot establish which event happened first in the original failure or replace the current live gate. No reference, gate or production files are modified in the repository.

## Provenance and cleanup

[Evidence directory](E:/yami-side-work/next-bench-evidence/windows-l8-control-0c05234/): `l8_control.rs`, `Invoke-L8Control.ps1`, `test.stdout.txt`, `test.stderr.txt`, `provenance.json`, `cleanup.txt` and `SHA256SUMS`. The initial `--bin` invocation selected zero tests, and its wrapper timed out; the `initial-*` logs are retained and are not test evidence. The corrected invocation selected the exact `--lib` test in the same scratch. The launcher then verified that no scratch-owned executable remained running and deleted the scratch directory. No standalone router or VM was started.

Windows `10.0.26100.0`, x64, target `x86_64-pc-windows-msvc`, Rust/Cargo `1.100.1`, CPython `3.14.7` for fixture generation. Selected SHA-256 values:

| Artifact | SHA-256 |
| --- | --- |
| Exact Git source archive | `bdd5fc46ca1aef5b7190d70e324bfd89aead4a75dc9b0a1a08a8eb55ce8fabed` |
| Published corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Published L/B value | `4354238db77eec98ef3b8fb2efab2020259ed5f199d9860812d2ab81d930cf0f` |
| Probe source | `2e2d57324b141035b008adc93b684f1cf41a7e5e4a055c793b186cc7a956539a` |
| Executed library test EXE | `e6e3bca185ddfa262fee86a74284f6d063e7d16414d7bd5807c1e1e314e1fad9` |
| Original live L/8 stderr (matches original manifest) | `c06bcd1b0fd4cf46d12a824bdf1e266a078bc23271a8fd64e6815114df494612` |
