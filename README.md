# Yami Router

Yami Router connects local processes on Linux and Windows. Each router instance belongs to the application that starts it.

## Next RouterLink

The next RouterLink routes publications by nested JSON addresses and provides one shared JSON tree in memory. Modules read and change state directly; subscriptions apply only to publications. Addresses can use `*` to match every key at one level for reads, deletes, and publication subscriptions. Writes name the exact destination. Frames have an 8 MiB ceiling, and larger state values can be read and written across multiple frames. The new protocol will not support v1 clients.

- [Next RouterLink contract](development/protocol/routerlink-next.md): agreed behavior and open protocol details.
- [Implementation and migration plan](development/IMPLEMENTATION-ROUTERLINK-NEXT.md): repository changes, verification, and client migration.

## Released RouterLink v1

The instructions below describe the released implementation. It starts configured modules and routes events, request/reply calls, and variable contributions over gRPC.

## Install and run

Download the archive for your platform and its `.sha256` file from [GitHub Releases](https://github.com/user7851/yami-router/releases). Neither binary requires Rust or Python when used with your own launcher.

### Linux x86-64 (glibc 2.39+)

```sh
sha256sum -c yami-router-linux-x86_64.tar.gz.sha256
tar -xzf yami-router-linux-x86_64.tar.gz
```

To use the bundled `yami` CLI, install the Python client from a checkout of the same release tag. This step requires **Python 3.11+**, `venv`, and `pip`; it does not build the router. Set `ROUTER_BIN` to the absolute path of the extracted executable, then run these commands from the checkout:

```sh
python3 -m venv .venv
.venv/bin/python -m pip install .
.venv/bin/yami --router "$ROUTER_BIN" --journal ./yami-router.jsonl
```

### Windows x64 (Windows 11 or Windows Server 2025)

Run in PowerShell, from a checkout of the same release tag with the downloaded archive in the current directory. Python 3.11+ is needed only for the bundled CLI.

```powershell
$archive = 'yami-router-windows-x86_64.zip'
$expected = (Get-Content "$archive.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) { throw 'Checksum mismatch' }
Expand-Archive $archive -DestinationPath .\router-bin
$env:ROUTER_BIN = (Resolve-Path .\router-bin\yami-router.exe).Path
py -3 -m venv .venv
.\.venv\Scripts\python.exe -m pip install .
.\.venv\Scripts\yami.exe --router $env:ROUTER_BIN --journal .\yami-router.jsonl
```

Without `--config`, the CLI starts an instance with no modules and prints participant status. Press `Ctrl+C` to stop it. A custom launcher can start the binary directly using the [bootstrap contract](development/router-platform-specification.md#launcher-contract).

## Connect a module

1. Agree on event types, operation names, and JSON payloads with the other participants.
2. Add the module to `router.json` under `modules`. Use its participant ID as the key, give it a `command` array (executable and arguments), and grant only the `access` it needs. Set `restart_limit` to `0`–`3` additional starts after a failure; the default is `0`. Commands run without a shell and relative to the launcher's working directory. The bundled launcher reserves `cli` for itself.
3. Read `YAMI_PARTICIPANT`, `YAMI_TOKEN`, and the transport endpoint (`YAMI_SOCKET` on Linux, `YAMI_ADDRESS` on Windows). Open `RouterLink.Connect`, send `Hello` with your credentials, offered operations, and initial subscriptions, then wait for `Snapshot`. In Python, `async with Peer.from_env(operations=..., subscriptions=...) as peer:` performs the handshake.
4. Keep reading the stream. Handle events and state changes, and reply to `Invoke` using its invocation ID. If the connection closes, start a fresh session from a new snapshot. Do not automatically retry calls that may already have executed.
5. Run `yami --router "$ROUTER_BIN" --config router.json`. The [standalone module guide](MODULE-GUIDE.md) includes a ready-to-copy configuration, Python module and launcher examples, and the contract for other languages.

| Capability | Use | Required permission and behavior |
| --- | --- | --- |
| Send and receive events | `Publish`, `Subscribe`, `Unsubscribe` | `publish` and `subscribe` are separate. A publication acknowledgement reports queueing, not processing. |
| Get a result from one executor | `Call` → `Invoke` → `Reply` | `call` for the caller, `provide` for the executor. Zero executors yields `unavailable`; multiple executors yields `ambiguous`. A timeout after queueing can yield `unknown`. |
| Share current state | `SetVariable`, `Snapshot`, `Variable` | A participant can write its own contributions; `read_variables` grants access to others'. Contributions are keyed by `(name, owner)`. |
| Observe participants | `Snapshot`, `Participant` | Connection status is visible to all participants. It does not imply application readiness. |

Omitted permissions deny access. Filters accept exact names, `prefix.*`, or `*`. Messages carry UTF-8 JSON (up to 64 KiB per value) in protobuf frames (up to 1 MiB). A `Publish` request can contain 1–32 events. Queues are bounded; a slow peer can be disconnected. The router does not persist or replay messages, retry calls, or cancel work already sent to an executor. It uses a private Unix socket on Linux and a loopback-only TCP listener on Windows. Tokens authenticate participants; the router is intended for trusted local processes.

## Build from source

Install Rust with `rustup` and use the toolchain pinned in `rust-toolchain.toml`. On Windows, install the Microsoft C++ Build Tools and Windows SDK for the MSVC target. From the repository root:

```sh
cargo build --release --locked -p yami-router
```

The executable is `target/release/yami-router` (`target\release\yami-router.exe` on Windows). After installing the Python client as above, verify the build with:

```sh
cargo test --locked -p yami-router
.venv/bin/python python/smoke_router.py ./target/release/yami-router
.venv/bin/python python/smoke_reconnect.py ./target/release/yami-router
```

## Reference

- [Module integration guide](MODULE-GUIDE.md): configuration, working examples, limits, and error handling.
- [RouterLink v1 (`.proto`)](development/protocol/router_link.proto): wire contract for generating clients.
- [Router specification](development/router-platform-specification.md): launcher contract, lifecycle, and protocol guarantees.
- [Implementation plan](development/IMPLEMENTATION-PLAN.md): current work and verification status.
