# Router Next fmt checkpoint

- Candidate source: `1cacc10e1433739e3de3461223c3e6c4492ea4a3` (verified as `HEAD` before the change).
- Initial command: `cargo fmt --all -- --check` — failed (exit 1) with a single diff in `crates/router-transport/src/tests/root_tests.rs:246`, wrapping the `assert_eq!` checking `RootState::Running` across multiple lines.
- Source ownership check: the unformatted assertion was present in the candidate's committed `root_tests.rs`; the file had no pre-existing worktree modifications. The drift is in the exact candidate source.
- Safety: a narrowly owned formatting-only fix is safe. Applied rustfmt's requested wrapping to that one assertion; no other source file changed.
- Follow-up command: `cargo fmt --all -- --check` — passed (exit 0).
