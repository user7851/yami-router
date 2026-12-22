# RouterLink v2: practical transfer acceptance at 64 KiB

## Scope

Own practical acceptance on Windows x64 and Linux x86_64 (`vmssh` when needed), through the actual router and installed Python client. Own transfer correctness fixes if evidence calls for them; leave CI workflow and release packaging changes to their owners.

- [x] Pin checkout/toolchain/package: source `45a611ab6a48b66051df89f81abb027350775e11`; rust-toolchain `1.100.1`; Windows x64; Python 3.14; installed package built from this worktree with grpcio 1.86.1. Windows binary SHA-256 `8809A1F8F0D4049F458B29B2068303BFF09B6812DE0FA48D2C5B9EC573A6DA30`. VM identified Linux x86_64, NixOS kernel 6.18.66; no Linux build/install evidence. Rust test command passed (49 router + 5 wire tests); focused Python client/worker/launcher tests passed (51 tests, 8 subtests). Installed-package real-binary `smoke_router_next.py`, `smoke_reconnect_next.py`, and `smoke_first_turn_next.py` all passed on Windows; full profile used `[tools]` extra.
- [ ] Practical 256 KiB, 1 MiB, 2 MiB transfer matrix and several distinct note sizes through installed package/router. Not completed by current smoke suite.
- [x] Rust boundary tests cover multipart read/write, coherent snapshots, commit/abort, malformed and idle-timeout cleanup, disconnect, and pending-capacity release. Real installed-package exchange/reconnect/first-turn smoke passed. A purpose-built end-to-end same-Connect publication overlap and repeated-abandonment resource observation was not run.
- [x] No practical runtime defect was evidenced by completed tests; no runtime changes made. Acceptance remains incomplete on both platform smoke scenarios. Historical ordering and absolute latency/RSS budgets were not treated as blockers.
- [ ] Commit/integration/cleanup pending; task-owned `target/` and `.venv/` remain and must be removed after evidence/integration.

Keep the checks proportionate; prefer existing tests and compact end-to-end probes. Do not stage, push, tag or publish remotely.
