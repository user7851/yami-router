# RouterLink Next module guide

This is the canonical guide for integrating modules and hosts with the standalone RouterLink Next (v2) candidate. The candidate's production listener serves v2 only. Use the executable and Python package from the same revision. The examples use the explicit Next Python entry points available before the coordinated switch of the default Python API.

For other languages, generate bindings from [`router_link_next.proto`](development/protocol/router_link_next.proto) and follow the [wire reference](development/protocol/routerlink-next-reference.md). The release workflow stages `MODULE-GUIDE.md`, `router_link_next.proto` and `routerlink-next-reference.md` together; in a flat artifact directory, the IDL and reference are beside this guide. For the already released v1 protocol, see the [v0.1.1 module guide](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md). The historical embedded `router_module.proto` is a separate protocol.

## Install and select a profile

Use Python 3.11 or newer. From the checkout root, in an active virtual environment, install `python -m pip install .` (or `python -m pip install '.[tools]'` for full). [Build the matching standalone executable](README.md#build-from-source) separately. The profiles are under `python/examples` in the checkout:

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
| [Minimal](python/examples/next-minimal.json) | One text turn at a time, without tools or history. |
| [Full](python/examples/next-full.json) | Adds the MCP tools and SQLite context workers. `/uppercase hello` requests a tool turn. `./disable-uppercase` toggles tool availability; history lives at `./first-turn-history.sqlite3`. Paths are relative to the inherited working directory. |
| [Monitor](python/examples/next-monitor.json) | Starts the Next model and shows lifecycle and matching publications without reading stdin or sending a turn. Subscribes to `example/*` and `first_turn/*` and explicitly seeds `example.locale` to `"en"`. This profile does not include the example echo worker below. |

Pass the full or monitor profile's path to `--config` to select it. The CLI profile takes `modules`, `subscriptions`, `seed`, and `first_turn`. Omit `first_turn` for monitor; otherwise it must be the name of a configured model. Each module specifies `command` (argv, no shell), optional `restart_limit` (0–3 extra attempts after failure; default 0), and optionally Next `access`. `publish` and `subscribe` list exact two-key channel addresses; `provide` and `call` list exact operation names. Missing rules deny that direction for managed modules. The bootstrap owner is unrestricted by these lists. `access` grants permission; it does not install any subscriptions or advertise an operation. No v1 `variables` or `read_variables` settings carry over. Replace `python` in `command` with an absolute path to the chosen interpreter if the supervisor's `PATH` does not resolve the active environment.

CLI opens the owner Connect, awaits `Ready` and the ack of each profile subscription, then writes `seed` as one explicit batch and checks all edit results. Seed addresses must be exact non-root object-key paths. A failed or uncertain seed stops startup; successful edits in the same batch are not rolled back or replayed. Workers may start before the owner writes seed. Monitor activates with no operations and displays JSON lines for initial and later presence and for deliveries. First-turn delegates to `yami.first_turn_cli_next.run(peer, model, *, tools_owner=None, lines=None, on_presence=None)` once per Connect. It installs its own response subscriptions, activates, and runs input until EOF. The optional lifecycle callback is synchronous.

## Python Peer and session setup

Use `from yami.client_next import Peer`. `Peer(target, participant, token, *, part_bytes=256*1024, handshake_timeout=5, max_pending=1024, max_deliveries=64, max_invocations=64, max_peer_changes=64)` is a single-use async context manager on one event loop. `async with` waits for `Ready`. Its properties `generation` and `peers` expose the current generation and a copy of the current presence map; `closed` is an `asyncio.Event`. The Peer reader keeps presence current; the application must consume changing presence if it stays connected. Consume each needed event stream from one task. Drain unused presence notifications on long-lived workers as well: if a bounded event queue fills, the Peer closes rather than silently losing events.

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

The bundled tools and context workers use the same environment: they open the Peer, drain presence, activate their operations, and handle each `Invoke` with `Complete`. The first-turn model instead subscribes and publishes; it activates with an empty operation list.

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

Expected output: `{'text': 'hello', 'locale': 'en'}`. Publication and call are separate operations; queueing the first does not prove that it ran before the call. An application needing that order must implement an application acknowledgment. A reconnect between presence lookup and call cannot redirect this pinned call to the replacement worker.

## Direct platform bootstrap

An external host that starts the standalone executable uses the [platform launcher contract](development/router-platform-specification.md#launcher-contract) for the bootstrap JSON, ready line and process lifetime on Linux and Windows. It then opens a v2 owner Connect with its chosen owner ID and token (first-turn expects `cli`). Profile `subscriptions`, `seed` and `first_turn` stay on the host side. The optional top-level `result_part_bytes` is a server bootstrap setting, not a CLI profile option. The [current default is 64 KiB](development/protocol/routerlink-next-reference.md#boundaries-transfers-and-failures); the cross-platform measurement matrix is still in progress.

## Reconnect and uncertain results

- Start a new Peer and consumer tasks on reconnect; discard old generations, cached catalogs, pending handlers and references. Reinstall and confirm subscriptions, then reactivate. Rebuild readiness from the new `Ready` and subsequent `PeerChanged`; do not treat `router.subscriptions` as a presence feed. On peer replacement invalidate that peer's local readiness and any turn bound to it. Application state survives Connect loss, but not router restart; seed/restore only when your application has established it is appropriate.
- `RequestRejected` carries a correlated `RequestError` code. Transport loss or invalid replies can leave a started mutation with `OutcomeUnknown`; do not blindly retry. A router `CALL_OUTCOME_UNKNOWN` is a valid terminal indicating possible execution after handoff, whereas local `OutcomeUnknown` means the client lacks a usable terminal. `FAILED` is an executor application reply; `UNAVAILABLE`, `AMBIGUOUS` and call `RESOURCE_EXHAUSTED` are distinct pre-handoff outcomes.
- Cancelling an await (including `asyncio.timeout`) does not cancel the operation or Connect. To cancel an eligible read/pre-commit write, submit `peer.cancel(operation)` and inspect both terminals. A call's `operation.result(timeout=seconds)` has a separate local wait policy: default is the requested handoff budget plus five seconds; expiry before writer start releases the queued call with `CallNotSent`, otherwise it raises `OutcomeUnknown` and continues tracking any late terminal. A timeout alone cannot prove that an effect did not occur. Neither Peer nor launcher replays commands.
