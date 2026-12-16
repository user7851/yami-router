# Windows live F fixture controls

Windows diagnostic verification completed from isolated worktree `E:/yami-side-work/next-live-f-fixture`, starting at `a41aad991edb246abe8cfa37635ae07e6d8c654c`. A feature-enabled debug router was built and run over real Connect. The isolated harness reserved the targeted read request ID and added a no-publication control.

| Diagnostic | Result |
| --- | --- |
| M / 8 MiB, real same-Connect publication | `Delivery` arrived before the held final `ResultPart`. Upload abort/commit and both snapshot hashes validated. |
| M / 8 MiB, no publication | No final result was handed off during the five-second observation. The harness then cancelled the connection. This tests the hold through client cancellation; it does not establish server transfer-timeout behavior. |

Full commands and verification details: `E:/yami-side-work/next-live-f-fixture/development/RESULT-NEXT-LIVE-F-FIXTURE-VERIFY.md`. Raw evidence: `E:/yami-side-work/next-live-f-fixture-verify-evidence/`, including `build.txt`, `positive-M8.txt` and `negative-no-publication-M8.txt`. Task-owned Rust scratch was removed after evidence collection.

This verifies the test-only barrier's controlled interleaving. Historical stock failures and the uninstrumented release gate are unchanged.
