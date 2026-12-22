# Yami Router

Yami Router connects trusted local processes on Linux and Windows. Each router instance belongs to the application that starts it.

This repository also includes the in-process Rust Router/Core, exposed to Python through `router_native` over `ModuleLink`. See the [native build instructions](python/README.md) and [integration plan](development/ROUTERLINK-NEXT-MIGRATION-PLAN.md). It uses a different protocol from the standalone listener below.

The standalone candidate serves **RouterLink Next (v2)** on its production listener, with no v1 fallback. It routes JSON publications by nested addresses, supports request/reply calls pinned to a peer generation, and provides one volatile shared JSON tree. Clients read and edit state explicitly. Multipart state transfers can span frames; each complete protobuf envelope is limited to 8 MiB.

For the already released RouterLink v1, use the [v0.1.1 release archives](https://github.com/user7851/yami-router/releases/tag/v0.1.1) and the [v0.1.1 module guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md). The instructions below are for building the Next candidate from source.

## Build from source

Install Rust with `rustup` and use the toolchain pinned in `rust-toolchain.toml`. On Windows, install the Microsoft C++ Build Tools and Windows SDK for the MSVC target. From the repository root:

```sh
cargo build --release --locked -p yami-router
cargo test --locked -p yami-router -p router-protocol
```

The executable is `target/release/yami-router` (`target\release\yami-router.exe` on Windows). A custom host can run it without Python using the [platform launcher contract](development/router-platform-specification.md#launcher-contract). For the demo profiles, install the Python package from the same checkout.

## Install and run

With Python 3.11+ in an active virtual environment, run `python -m pip install .` from the repository root. See the [module guide](MODULE-GUIDE.md#install-and-select-a-profile) for the explicit Next CLI commands for Linux and Windows and for the minimal, full and monitor profiles. Use `python -m pip install '.[tools]'` for the full profile.

## Reference

- [Canonical Next module guide](MODULE-GUIDE.md): configure a module, run a demo, or write your own worker and host.
- [Next IDL](development/protocol/router_link_next.proto) and [wire reference](development/protocol/routerlink-next-reference.md): generate bindings and implement a client.
- [Platform specification](development/router-platform-specification.md): Linux UDS, Windows loopback, bootstrap and process lifetime.
- [Python package](python/README.md) and [cutover plan](development/IMPLEMENTATION-NEXT-CUTOVER.md).
