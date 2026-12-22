# Module: replicate the Linux allocator effect and quantify memory/latency tradeoffs

Use the exclusive Linux slot via `vmssh`. Read `RESULT-NEXT-LINUX-ALLOCATOR-REBUILD.md`; its evidence archive contains the exact ELF and wheel, so verify/extract those instead of rebuilding. The first pair crossed the RSS threshold with tcache disabled but still missed the delivery gate and completed three fewer writes.

- [x] Recreate the pinned user-space runtime from the preserved artifacts. Predeclared and executed the reverse-order replication (tcache=0 first, default second), retaining the stock scored schedule and thresholds. The fixed-work check is an accounting comparison because the arms did not complete equal state work.
- [x] Execute the controls with tcache changes only in the router process. Both reverse-order arms completed cleanly with zero publication errors/losses/unmatched deliveries. Recorded RSS, validated read/write counts and byte totals, paired P0/RWP delivery p99, and ACK p99. RSS direction replicated; p99 remained far over gate.
- [x] Write `RESULT-NEXT-LINUX-ALLOCATOR-REPLICATION.md` and preserve the raw evidence archive. No candidate edits, system changes, Rust rebuild, or push.
