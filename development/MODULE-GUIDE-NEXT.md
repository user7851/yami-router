# RouterLink Next module guide — draft

**Status at `5a1da9d`:** The installed `yami` package contains the opt-in Next Peer, launcher and demo workers described here. Their separate tests do not establish end-to-end compatibility with the standalone executable: the production listener and normal entry points still use [RouterLink v1](../MODULE-GUIDE.md). The Next examples below require the integrated Next executable and Python package from the same revision. There is no fallback. For the IDL and the agreed runtime contract, see the [draft wire reference](protocol/routerlink-next-reference.md).

## Install and select a profile

Use Python 3.11 or newer. From the checkout root, in an active virtual environment, install `python -m pip install .` (or `python -m pip install '.[tools]'` for full). The package installs the Python clients; obtain the matching standalone executable separately. The checked-in profiles are under `python/examples`, not in the installed package. The following are cutover commands, once the matching executable exists:

```sh
# Linux, from the checkout root
python -m yami.cli_next --router ./target/release/yami-router --journal ./yami-next.jsonl --config ./python/examples/next-minimal.json
```

```powershell
# Windows, from the checkout root
python -m yami.cli_next --router .\target\release\yami-router.exe --journal .\yami-next.jsonl --config .\python\examples\next-minimal.json
```

| Profile | What it starts and does |
| --- | --- |
| [Minimal](../python/examples/next-minimal.json) | `yami.first_turn_model_next`; one text turn at a time, no tools or history. |
| [Full](../python/examples/next-full.json) | Adds `yami.tools_next` (MCP) and `yami.context_next` (SQLite). `/uppercase hello` requests a tool turn. `./disable-uppercase` toggles tool availability; history lives at `./first-turn-history.sqlite3`. Paths are relative to the inherited working directory. |
| [Monitor](../python/examples/next-monitor.json) | Starts the Next model and shows lifecycle and matching publications without reading stdin or sending a turn. Subscribes to `example/*` and `first_turn/*` and explicitly seeds `example.locale` to `"en"`. This profile does not include the example echo worker below. |

Pass the full or monitor profile's path to `--config` to select it. The CLI profile takes `modules`, `subscriptions`, `seed`, and `first_turn`. Omit `first_turn` for monitor; otherwise it must be the name of a configured model. Each module specifies `command` (argv, no shell), optional `restart_limit` (0–3 extra attempts after failure; default 0), and optionally Next `access`. `publish` and `subscribe` list exact two-key channel addresses; `provide` and `call` list exact operation names. Missing rules deny that direction for managed modules. The bootstrap owner is unrestricted by these lists. `access` grants permission; it does not install any subscriptions or advertise an operation. No v1 `variables` or `read_variables` settings carry over. Replace `python` in `command` with an absolute path to the chosen interpreter if the supervisor's `PATH` does not resolve the active environment.

CLI opens the owner Connect, awaits `Ready` and the ack of each profile subscription, then writes `seed` as one explicit batch and checks all edit results. Seed addresses must be exact non-root object-key paths. A failed or uncertain seed stops startup; successful edits in the same batch are not rolled back or replayed. Workers may start before the owner writes seed. Monitor activates with no operations and displays JSON lines for initial and later presence and for deliveries. First-turn delegates to `yami.first_turn_cli_next.run(peer, model, *, tools_owner=None, lines=None, on_presence=None)` once per Connect. It installs its own response subscriptions, activates, and runs input until EOF. The optional lifecycle callback is synchronous.

## Python Peer and session setup

Use `from yami.client_next import Peer` (the default `yami.client.Peer` at this revision is v1). `Peer(target, participant, token, *, part_bytes=256*1024, handshake_timeout=5, max_pending=1024, max_deliveries=64, max_invocations=64, max_peer_changes=64)` is a single-use async context manager on one event loop. `async with` waits for `Ready`. Its properties `generation` and `peers` expose the current generation and a copy of the current presence map; `closed` is an `asyncio.Event`. The Peer reader keeps presence current; the application must consume changing presence if it stays connected. Consume each needed event stream from one task. Drain unused presence notifications on long-lived workers as well: if a bounded event queue fills, the Peer closes rather than silently losing events.

Commands are synchronous submissions that return an `Operation` with `request_id`; use `await operation.result()` for the terminal. Inputs are Python JSON-compatible values; the client encodes them. `Delivery.json`, `Invocation.json` and successful/failed `CallResult.json` are bytes. State results are assembled, decoded Python values (JSON fractions decode to `Decimal`; convert as appropriate before writing them back through the JSON encoder).

| Peer API | Result or stream |
| --- | --- |
| `publish(value)` | `PublishAck`: queued/skipped counts, not delivery or execution. |
| `subscribe(address)`, `unsubscribe(address)`, `replace_subscription(old, new)` | `ChangeAck`: check `OK`, `NO_CHANGE`, or `NOT_FOUND` as appropriate. |
| `state_read(addresses)`, `state_write(edits)`, `state_delete(edits)` | Decoded `{"results":[...]}`; check each row. Delete edits use `{"address": A}`; write edits also carry `value`. Only state writes automatically switch to multipart upload if needed. |
| `activate(operations=())` | `ChangeAck`; do this after subscription acks and when handlers can serve. |
| `call(operation, value, *, timeout_ms=5000, target=None)` | `CallResult`; `target` is a protobuf `PeerRef`, normally taken from `peer.peers[name].peer`. |
| `complete(invocation, value, *, succeeded)` | `ChangeAck`; use the `Invocation` from this same Peer, and handle `NOT_FOUND` without rerunning the handler. |
| `cancel(target)` | `CancelAck` for a fresh command targeting an `Operation` from this Peer. The target gets its own terminal. |
| `deliveries()`, `peer_changes()`, `invocations()` | Async iterators of `Delivery`, `Presence` and `Invocation`, respectively. |

Process stdout `ready`, wire `Ready`, `ACTIVE` and application readiness are separate. For first-turn, both sides confirm their subscriptions before activation; the model publishes `first_turn.ready` for the current active CLI generation, whether the CLI was already present or became active later. The CLI checks the authenticated model name and generation and the addressed CLI generation, and correlates turn replies with `turn_id`. Full determines its catalog provider from the single configured `access.provide` entry for `chat.tools.catalog` (multiple providers are a configuration error). CLI and model retrieve catalog by calling that operation on a pinned active supplier and checking the executor and current generation. The catalog is neither a state snapshot nor proof a subsequent call will succeed. Minimal and monitor do not poll it.

State is shared and explicit: read where needed, check `not_found` separately from `ok` with `null`, and never use a value in the tree to authenticate its author. If an application requires durable state, it owns restoration. The bundled context worker keeps history in its own SQLite database and serves it through calls. Subscriptions apply to whole publications; the matched address does not limit which fields a recipient sees.

## Example: supervised Next worker

Save this as `next_echo_worker.py`. It subscribes to `example/request`, provides `example.echo`, and sends one best-effort `example/ready` publication. The worker handles locale at the point of use, so a seed written after the worker starts can still apply to the first request. The host below waits on lifecycle instead of the one-shot ready publication. This is example code, not a shipped worker.

The bundled `tools_next` and `context_next` workers use the same environment via [`_worker_next.py`](../python/yami/_worker_next.py): they open the Peer, drain presence, activate their operations, and handle each `Invoke` with `Complete`. The first-turn model instead subscribes and publishes; it activates with an empty operation list.

```python
import asyncio
import json
import os
import sys

from yami import router_link_next_pb2 as wire
from yami.client_next import Peer

LOCALE = {"example": {"locale": True}}
REQUEST = {"example": {"request": True}}


async def read_locale(peer):
    row, = (await peer.state_read([LOCALE]).result())["results"]
    if row["status"] == "not_found":
        return "en"
    if row["status"] != "ok":
        raise RuntimeError(f"locale read failed: {row['status']}")
    return row["value"] if isinstance(row["value"], str) else "en"


async def serve_calls(peer):
    async for invocation in peer.invocations():
        data = json.loads(invocation.json)
        if (invocation.operation == "example.echo" and isinstance(data, dict)
                and isinstance(data.get("text"), str)):
            reply = {"text": data["text"], "locale": await read_locale(peer)}
            ack = await peer.complete(invocation, reply, succeeded=True).result()
        else:
            ack = await peer.complete(invocation, {"error": "expected text"}, succeeded=False).result()
        if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NOT_FOUND):
            raise RuntimeError("unexpected completion status")


async def serve_publications(peer):
    async for delivery in peer.deliveries():
        if delivery.sender == "cli":
            request = json.loads(delivery.json)["example"]["request"]
            locale = await read_locale(peer)
            print(f"received example/request ({locale}): {request!r}", file=sys.stderr)


async def drain_presence(peer):
    async for _ in peer.peer_changes():
        pass


async def main():
    target = (os.environ["YAMI_ADDRESS"] if os.name == "nt"
              else "unix:" + os.environ["YAMI_SOCKET"])
    async with Peer(target, os.environ["YAMI_PARTICIPANT"], os.environ["YAMI_TOKEN"]) as peer:
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(serve_calls(peer))
            tasks.create_task(serve_publications(peer))
            tasks.create_task(drain_presence(peer))
            ack = await peer.subscribe(REQUEST).result()
            if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                raise RuntimeError("subscription failed")
            ack = await peer.activate(["example.echo"]).result()
            if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                raise RuntimeError("activation failed")
            await peer.publish({"example": {"ready": {}}}).result()


if __name__ == "__main__":
    asyncio.run(main())
```

## Example: launch from your own host

Save this as `next_echo_host.py` beside `next_echo_worker.py` and run `python next_echo_host.py <router-binary>` with the path to the matching Next executable. `yami.cli_next.launch(binary, journal, modules, *, subscriptions=())` owns the router subprocess and opens an owner Peer named `cli`; supplied subscriptions are acknowledged before it yields. It takes the modules map, not an entire CLI profile. Seed, activation, application I/O and calls are the host's responsibility. Use `launch` from the main thread on Linux or Windows.

```python
import asyncio
import json
from pathlib import Path
import sys

from yami import router_link_next_pb2 as wire
from yami.cli_next import launch


def active_worker(peer):
    worker = peer.peers.get("worker")
    if (worker is not None and worker.phase == wire.PHASE_ACTIVE
            and "example.echo" in worker.operations):
        return worker.peer
    return None


async def wait_for_worker(peer):
    async with asyncio.timeout(10):
        target = active_worker(peer)
        if target is not None:
            return target
        async for _ in peer.peer_changes():
            target = active_worker(peer)
            if target is not None:
                return target
    raise RuntimeError("worker not active")


async def main(binary):
    modules = {"worker": {
        "command": [sys.executable, str(Path(__file__).with_name("next_echo_worker.py").resolve())],
        "access": {
            "subscribe": [{"example": {"request": True}}],
            "publish": [{"example": {"ready": True}}],
            "provide": ["example.echo"],
        },
    }}
    async with launch(binary, "./next-example.jsonl", modules) as peer:
        async with asyncio.timeout(15):
            seed = await peer.state_write([
                {"address": {"example": {"locale": True}}, "value": "en"},
            ]).result()
            if seed != {"results": [{"status": "ok"}]}:
                raise RuntimeError(f"seed rejected: {seed}")
            ack = await peer.activate().result()
            if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                raise RuntimeError("host activation failed")
            target = await wait_for_worker(peer)
            publication = await peer.publish({"example": {"request": {"text": "hello"}}}).result()
            if publication.queued != 1:
                raise RuntimeError("request not queued to worker")
            reply = await peer.call("example.echo", {"text": "hello"}, target=target).result()
            if reply.outcome != wire.CALL_OUTCOME_SUCCEEDED or reply.executor != target:
                raise RuntimeError(f"echo failed: {wire.CallOutcome.Name(reply.outcome)}")
            print(json.loads(reply.json))


if __name__ == "__main__":
    asyncio.run(main(sys.argv[1]))
```

Expected after cutover: `{'text': 'hello', 'locale': 'en'}`. Publication and call are separate operations; queueing the first does not prove that it ran before the call. An application needing that order must implement an application acknowledgment. A reconnect between presence lookup and call cannot redirect this pinned call to the replacement worker.

## Direct platform bootstrap

An external host that starts the standalone executable itself uses the platform contract below, then opens an owner Connect with its chosen owner ID and token (first-turn expects `cli`). Prepare a writable journal directory. Generate a fresh cryptographically random owner token, for example 32 random bytes encoded as hex, and write one newline-terminated UTF-8 JSON object to stdin (maximum 256 KiB including newline): `journal`, `owner`, `token`, `modules`, plus `socket` on Linux only. The owner ID cannot appear as a module ID. Profile `subscriptions`, `seed` and `first_turn` stay on the host side.

For example, a Linux bootstrap with no managed modules has this shape (substitute the generated token and your paths before writing the line):

```json
{"socket":"/path/in/private-directory/router.sock","journal":"./next-example.jsonl","owner":"host","token":"<fresh-64-character-hex-token>","modules":{}}
```

| | Linux | Windows |
| --- | --- | --- |
| Start | `yami-router <parent-pid>` from the owner's main thread. Supply `socket` in a private directory; use a free path shorter than 108 bytes, socket mode `0600`. | `yami-router.exe` without args. Omit `socket`. Keep stdin's write end private to the owner. |
| Bootstrap and connect | Flush the line, close stdin, wait for `ready\n`, connect to `unix:<socket>`. | Flush the line, keep stdin open, read `ready 127.0.0.1:<port>` and connect to that address. |
| Stop | Send `SIGTERM`, await process exit before removing socket directory. Parent-death handling covers router and direct supervised processes; group shutdown does not guarantee cleanup of escaped descendants. | Close stdin and wait for exit; owner death also causes EOF. The router's kill-on-close Job Object covers remaining job members; a host that prevents job attachment can cause startup failure. |

Both local transports use insecure gRPC with authority `localhost`. The supervisor gives managed workers `YAMI_PARTICIPANT`, `YAMI_TOKEN`, and `YAMI_SOCKET` (Linux pathname) or `YAMI_ADDRESS` (Windows target). Workers inherit cwd, receive empty stdin, have stdout discarded and stderr inherited. Credentials are scoped to a managed process attempt and rotated on supervised restart; a live process may use the same credential for a fresh Connect, after the old one ends. Keep tokens out of argv, user profiles and diagnostics. The JSONL journal is diagnostic; it does not prove application readiness, delivery, or execution.

## Reconnect and uncertain results

- Start a new Peer and consumer tasks on reconnect; discard old generations, cached catalogs, pending handlers and references. Reinstall and confirm subscriptions, then reactivate. Rebuild readiness from the new `Ready` and subsequent `PeerChanged`; do not treat `router.subscriptions` as a presence feed. On peer replacement invalidate that peer's local readiness and any turn bound to it. Application state survives Connect loss, but not router restart; seed/restore only when your application has established it is appropriate.
- `RequestRejected` carries a correlated `RequestError` code. Transport loss or invalid replies can leave a started mutation with `OutcomeUnknown`; do not blindly retry. A router `CALL_OUTCOME_UNKNOWN` is a valid terminal indicating possible execution after handoff, whereas local `OutcomeUnknown` means the client lacks a usable terminal. `FAILED` is an executor application reply; `UNAVAILABLE`, `AMBIGUOUS` and call `RESOURCE_EXHAUSTED` are distinct pre-handoff outcomes.
- Cancelling an await (including `asyncio.timeout`) does not cancel the operation or Connect. To cancel an eligible read/pre-commit write, submit `peer.cancel(operation)` and inspect both terminals. A call's `operation.result(timeout=seconds)` has a separate local wait policy: default is the requested handoff budget plus five seconds; expiry before writer start releases the queued call with `CallNotSent`, otherwise it raises `OutcomeUnknown` and continues tracking any late terminal. A timeout alone cannot prove that an effect did not occur. Neither Peer nor launcher replays commands.

## Documentation review and cutover handoff

Source review at `5a1da9d`; no build or runtime verification was done for this documentation slice.

- **Standalone v1:** [root guide](../MODULE-GUIDE.md), [README](../README.md), [platform specification](router-platform-specification.md) and [v1 IDL](protocol/router_link.proto) remain the released-profile references. The standalone [`service.rs`](../crates/yami-router/src/service.rs) still registers v1, and [`pyproject.toml`](../pyproject.toml) still points `yami` to `yami.cli:main`. The published tag `v0.1.1` retains its own guide and IDL. These documents do not need Next semantics inserted into their v1 sections.
- **Historical embedded profile:** [the protocol index](protocol/README.md) correctly separates `router_module.proto` and [its conformance fixtures](protocol/conformance/README.md) from standalone RouterLink. The [`router_native` Python facade](../python/router_native/__init__.py) and [Rust extension](../crates/router-python/src/lib.rs) are distinct from the standalone `yami` package. Keep the [config](../crates/router-config/README.md) and [transport](../crates/router-transport/README.md) docs scoped to those crates and the conformance results tied to their recorded revisions. One confirmed follow-up: [the runtime README's “Connect wiring still needed” section](../crates/router-runtime/README.md#connect-wiring-still-needed) should distinguish registry-only `router-runtime` from the historical adapter already present in [`router-transport/…/wire_work.rs`](../crates/router-transport/src/route_owner/roots/wire_work.rs) for child-runtime creation and branch-group results. Point to that adapter and its [causal-work tests](../crates/router-transport/src/tests/causal_work_tests.rs); do not infer availability in the `router_native` wheel from library wiring. This independent native-doc correction is recorded here without rewriting those documents.

### Coordinated cutover checklist

1. Wire generation-aware lifecycle, call handoff and completion, and authenticated bootstrap access into the standalone server. Register only v2 on the production listener as part of the same change. Preserve platform bootstrap, owner death and supervised process shutdown/restart behavior.
2. Switch the installed `yami` entry point, default Python Peer, launcher and bundled first-turn workers together. Migrate profiles and external hosts to explicit seed/read, post-`Ready` subscription acks and generation-aware activation/routing. Keep MCP and SQLite in their workers. Verify an old client fails cleanly against v2 without mutation or fallback.
3. Run the migrated CI and release smoke on Linux UDS and Windows loopback using the installed wheel and executable from the same revision. Cover allowed and denied ACL operations, call cancellation/timeout and disconnect semantics, multipart limits, subscriptions and state across reconnect and router restart, minimal/full first-turn and persisted history, restart budgets and owner/child cleanup. Check Windows console Unicode and Ctrl+C separately. Record commands and results against the tested revision.
4. Run the [migration measurements](IMPLEMENTATION-NEXT-MIGRATION-GATE.md) on both platforms and choose the default part size from the results. Verify Rust/Python bindings match the IDL before promoting the draft reference and guide.
5. Update [root README](../README.md), [Python README](../python/README.md) and the [protocol index](protocol/README.md) for the integrated defaults, with an explicit link to the released v1 guide and platform contract. Update the [release workflow](../.github/workflows/release.yml), [publication helper](../.github/publish_release.py) and [asset tests](../.github/test_publish_release.py) together to stage and verify the version-matched Next IDL, guide and reference alongside the two platform archives and checksums. Keep the historical embedded profile separate.

See the [coordinated cutover plan](IMPLEMENTATION-NEXT-CUTOVER.md) for the integration gate. Isolated listener and Python loopback tests do not satisfy it.
