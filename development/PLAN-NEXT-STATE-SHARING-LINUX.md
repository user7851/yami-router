# Module: Linux state-sharing stock A/B

- Candidate baseline: `4462970`; prototype: `5ad9cee`. Read the state-sharing design and Linux stock report before claiming comparability.
- Recover any in-flight or completed runs before starting new work. Request Linux access from the coordinator if it is needed. Prefer verifying existing provenance and evidence first; run only the missing stock A/B work if feasible. Require valid P0, identical dependency/corpus/profile, same completed work and original gate limits. Report latency, peak RSS, delivery counts and errors for both sides. Independent codec allocation results do not close the stock gate.
- Record progress and exact provenance in `development/RESULT-NEXT-STATE-SHARING-LINUX.md` in the candidate worktree; do not commit there. Preserve failures and logs. Clean only Rust build caches created for this assignment. No remote writes or code changes.
