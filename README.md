# Yami Router

Yami Router connects local processes on Linux. It starts configured modules and routes events, request/reply calls, and shared state over a private Unix socket. Each router instance belongs to the application that starts it.

User interfaces, adapters such as Yami MCP Client, and model cores all use the same protocol. The router does not know their roles, interpret their payloads, or decide how they work together.

## Install and run

Download `yami-router-linux-x86_64.tar.gz` and its `.sha256` file from [GitHub Releases](https://github.com/user7851/yami-agent/releases). The prebuilt binary targets **x86-64 Linux with glibc 2.39 or newer**, such as Ubuntu 24.04. No Rust or Python installation is needed to run the binary with your own launcher. For other Linux targets, see [Build from source](#build-from-source).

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

Without `--config`, the CLI starts an instance with no modules and prints participant status. Press `Ctrl+C` to stop it. A custom launcher can start the binary directly using the [bootstrap contract](development/router-platform-specification.md#launcher-contract).

## Connect a module

1. Agree on event types, operation names, and JSON payloads with the other participants.
2. Add the module to `router.json` under `modules`. Use its participant ID as the key, give it a `command` array (executable and arguments), and grant only the `access` it needs. Set `restart_limit` to `0`–`3` additional starts after a failure; the default is `0`. Commands run without a shell and relative to the launcher's working directory. The bundled launcher reserves `cli` for itself.
3. Read `YAMI_SOCKET`, `YAMI_PARTICIPANT`, and `YAMI_TOKEN` from the module's environment. Open `RouterLink.Connect` to the socket, send `Hello` with your credentials, offered operations, and initial subscriptions, then wait for `Snapshot`. In Python, `async with Peer.from_env(operations=..., subscriptions=...) as peer:` performs the handshake.
4. Keep reading the stream. Handle events and state changes, and reply to `Invoke` using its invocation ID. If the connection closes, start a fresh session from a new snapshot. Do not automatically retry calls that may already have executed.
5. Run `yami --router "$ROUTER_BIN" --config router.json`. The [standalone module guide](MODULE-GUIDE.md) includes a ready-to-copy configuration, Python module and launcher examples, and the contract for other languages.

| Capability | Use | Required permission and behavior |
| --- | --- | --- |
| Send and receive events | `Publish`, `Subscribe`, `Unsubscribe` | `publish` and `subscribe` are separate. A publication acknowledgement reports queueing, not processing. |
| Get a result from one executor | `Call` → `Invoke` → `Reply` | `call` for the caller, `provide` for the executor. Zero executors yields `unavailable`; multiple executors yields `ambiguous`. A timeout after queueing can yield `unknown`. |
| Share current state | `SetVariable`, `Snapshot`, `Variable` | A participant can write its own contributions; `read_variables` grants access to others'. Contributions are keyed by `(name, owner)`. |
| Observe participants | `Snapshot`, `Participant` | Connection status is visible to all participants. It does not imply application readiness. |

Omitted permissions deny access. Filters accept exact names, `prefix.*`, or `*`. Messages carry UTF-8 JSON (up to 64 KiB per value) in protobuf frames (up to 1 MiB). A `Publish` request can contain 1–32 events. Queues are bounded; a slow peer can be disconnected. The router does not persist or replay messages, retry calls, or cancel work already sent to an executor. The Unix socket and tokens distinguish trusted local processes; they do not isolate code running under the same UID.

## Build from source

On Linux, install Rust with `rustup` and use the toolchain pinned in `rust-toolchain.toml`. From the repository root:

```sh
cargo build --release --locked -p yami-router
```

The executable is `target/release/yami-router`. After installing the Python client as above, verify the build with:

```sh
cargo test --locked -p yami-router
.venv/bin/python python/smoke_router.py ./target/release/yami-router
.venv/bin/python python/smoke_reconnect.py ./target/release/yami-router
```

## Reference

- [Module integration guide](MODULE-GUIDE.md): configuration, working examples, limits, and error handling.
- [RouterLink v1 (`.proto`)](development/protocol/router_link.proto): wire contract for generating clients.
- [Router specification](development/router-platform-specification.md): launcher contract, lifecycle, and protocol guarantees.
