# Module: live F delivery order

- Start from `4462970`. Read the Linux and Windows live F reports and the authoritative migration-gate wording. Identify exactly where the `Delivery`/final `ResultPart` order can diverge and distinguish contract, harness and runtime behavior. Preserve all recorded failures and leave gate conditions intact.
- First pass is a bounded investigation of the failing cases and the next smallest defensible experiment. Do not run concurrent stock loads or change the candidate. If a deterministic local check or isolated fix is justified, report the proposed scope before a follow-up implementation module.
- Write progress and the diagnosis to `development/RESULT-NEXT-LIVE-F-ORDER.md` in the candidate worktree; do not commit there. No remote writes. Clean only Rust build caches created for this assignment; retain evidence.
