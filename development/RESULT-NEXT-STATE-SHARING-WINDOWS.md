# Windows state sharing verification — `5ad9cee`

Windows verification passed for exact prototype `5ad9cee6fca0bfbbe717b60d15630b66e6d1063d` in `E:/yami-side-work/next-state-branches-windows-5ad9cee`, with Rust `1.100.1-x86_64-pc-windows-msvc`.

| Command | Result |
|---|---|
| `cargo fmt -p yami-router -- --check` | Exit 0 |
| `cargo test --locked -p yami-router --lib shared_state::tests` | Exit 0; 8 passed, 50 filtered out |
| `cargo test --locked -p yami-router` | Exit 0; 58 tests passed; binary and doc targets had no tests |

The focused tests cover snapshot isolation, branch and leaf sharing, mirror materialization, ordered edits, merge/replacement, and protected state. The per-run Cargo target on E: was removed and its absence checked. The detailed run notes are in `development/RESULT-NEXT-STATE-SHARING-WINDOWS.md` in the prototype verification worktree.

The test results establish Windows functional verification of the prototype. They do not establish stock latency or RSS improvement. Integration is still pending the matched Linux stock A/B.
