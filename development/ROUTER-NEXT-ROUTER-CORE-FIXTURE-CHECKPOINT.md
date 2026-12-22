# Router-core shared fixture check

- Candidate baseline: `1cacc10e1433739e3de3461223c3e6c4492ea4a3`.
- Updated `crates/router-core/src/outcome.rs` to expect six shared semantic fixtures and explicitly verify C-06's retry hint is true while automatic retry is false.
- `cargo test -p router-core --locked --offline`: **passed**, 86 passed, 0 failed; doc-tests 0 passed, 0 failed.
- `cargo fmt --all -- --check`: **failed** due to a pre-existing formatting difference in `crates/router-transport/src/tests/root_tests.rs:246` (rustfmt requests a multiline `assert_eq!`). That unrelated file was not modified.
