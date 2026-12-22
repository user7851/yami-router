# Windows: legacy v1 Connect rejected by the stock Next listener

The stock Windows release pair from `f9dba79e8010868888f9172e3ac68e5c450e7942` returned **gRPC `UNIMPLEMENTED`** for a legacy v1 `Connect`. A separate Next `Connect` was admitted immediately afterward by the **same listener and router process** at `127.0.0.1:50902`. This covers the other direction from the Next-client/v1-only-endpoint test in the [local standalone CI report](IMPLEMENTATION-NEXT-WINDOWS-STANDALONE-CI-3773A43.md).

| Step | Observed result |
| --- | --- |
| `/yami.router.v1.RouterLink/Connect` | One protobuf `ClientFrame` with request ID `legacy-hello` and a `Hello` carrying the bootstrap owner and token. Client write completed; the RPC returned `UNIMPLEMENTED` in 3.984 ms, with no response frame. |
| `/yami.router.v2.RouterLink/Connect` | Same endpoint, separate Connect; `Ready` with generation `1`, followed by clean client EOF and gRPC `OK`. |
| Shutdown | One `router.start` and one `router.stop` in the journal; stock router exited `0`, probe stderr empty. |

The generic stream-stream method and message types came from the tracked [historical IDL](protocol/router_link.proto) and its v1 protobuf binding in the installed wheel. The legacy request had no publication, state or subscription commands. The client disabled gRPC retries and used a five-second deadline and one application-level legacy call. This tests wire-level method rejection; the client-side write and status do not establish that the router decoded the `Hello` body. Both calls ran inside one `router_process` context from the existing Windows bootstrap harness, with its stock defaults, empty module configuration and no dev flags. The positive control used the existing Next wire helper and clean close; the transfer scenario was not run.

`git diff --name-status f9dba79 5d0608f` showed only five documentation paths, all Markdown under `development/`. The source archive, release ZIP, `.sha256` sidecar, unpacked executable and notices, and wheel were checked against the [previous packaging provenance](IMPLEMENTATION-NEXT-WINDOWS-RELEASE-F9DBA79.md). No rebuild was required. Selected SHA-256 values:

| Artifact | SHA-256 |
| --- | --- |
| Release ZIP | `1849b077d9b6d04f92edf144b91060b3c0651720a534eede797e548e5463cfcb` |
| Unpacked `yami-router.exe` | `37c3277daa9923749275c599c1ab9c3b9508ee5fe1c00e9c8d0e1a106c2f6607` |
| Installed wheel | `51091824c5090cb0a3417a6e5ecd810c1cec6373ebbb2843bcf17e2d341df2ed` |
| Tracked v1 IDL | `2f1648df62aa52b8af4101385d1cc03e8ecf6084dc28b096799b1d924d0fcff8` |

[Evidence](E:/yami-side-work/next-bench-evidence/windows-v1-negative-5d0608f/) includes the external launcher and probe, source diff, install log, JSONL results and lifecycle journal, provenance, cleanup and `SHA256SUMS`. Windows NT `10.0.26100.0`, CPython `3.14.7`, `grpcio 1.86.1`, `protobuf 6.33.6`. The preserved `setup-attempt` stopped before bootstrap because a transitive harness import was missing from the selective archive extraction. The corrected launcher extracted the tracked tooling directory and made the only live run. Scratch cleanup confirmed zero owned processes. No packaging rerun, full CI, Linux, push or tag.

To reproduce, copy `Invoke-LegacyConnect.ps1` and `check_legacy_connect.py` into an empty evidence directory beside the previous `windows-release-f9dba79` evidence, then pass `-Repository <checkout>` to the launcher.
