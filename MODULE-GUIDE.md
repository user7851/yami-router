# RouterLink v1 module integration guide

This guide applies to the released protocol. For the planned replacement, see the [next RouterLink contract](development/protocol/routerlink-next.md).

Use this guide to write a module, user interface, adapter (such as Yami MCP Client), or model core without reading the router implementation. All are ordinary RouterLink v1 participants. Agree on event types, operation names, JSON shapes, and domain errors with the other participants. The router has no built-in application roles; it does not interpret payloads or orchestrate workflows. Carry your own correlation ID in JSON when several events belong to the same application request.

## 1. Install and configure

Run on **x86-64 Linux with glibc 2.39+** for the prebuilt binary. Download `yami-router-linux-x86_64.tar.gz` and its `.sha256` file from [GitHub Releases](https://github.com/user7851/yami-router/releases), then verify and extract it:

```sh
sha256sum -c yami-router-linux-x86_64.tar.gz.sha256
tar -xzf yami-router-linux-x86_64.tar.gz
```

The binary does not require Rust or Python. For the Python examples below, install Python 3.11+ with `venv` and `pip`. From a checkout of the same release tag:

```sh
python3 -m venv .venv
.venv/bin/python -m pip install .
```

Set `ROUTER_BIN` to the absolute path of the extracted binary. Alternatively, build with the pinned Rust toolchain (`cargo build --release --locked -p yami-router`) and use `target/release/yami-router` (add `.exe` on Windows).

On Windows x64, use `yami-router-windows-x86_64.zip` instead. Run in PowerShell:

```powershell
$archive = 'yami-router-windows-x86_64.zip'
$expected = (Get-Content "$archive.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) { throw 'Checksum mismatch' }
Expand-Archive $archive -DestinationPath .\router-bin
$env:ROUTER_BIN = (Resolve-Path .\router-bin\yami-router.exe).Path
py -3 -m venv .venv
.\.venv\Scripts\python.exe -m pip install .
```

In `router.json` below, use `"command": [".venv/Scripts/python.exe", "worker.py"]` on Windows.

Save this as `router.json` in the launcher's working directory, next to `worker.py`:

```json
{
  "subscriptions": ["example.*"],
  "variables": {"example.locale": "en"},
  "modules": {
    "worker": {
      "command": [".venv/bin/python", "worker.py"],
      "restart_limit": 1,
      "access": {
        "publish": ["example.ready"],
        "subscribe": ["example.request"],
        "read_variables": ["example.locale"],
        "provide": ["example.echo"],
        "call": []
      }
    }
  }
}
```

| Setting | Meaning |
| --- | --- |
| `subscriptions` | Initial subscriptions for the bundled CLI. Modules declare their own in `Hello` or add them with `Subscribe`. |
| `variables` | Initial values written by the CLI after it connects. A module may see them in the snapshot or in subsequent updates. |
| `modules.<id>.command` | Required executable and arguments. Runs in the launcher's working directory, without a shell. Standard input and output are discarded; stderr is inherited. A user-facing process that needs terminal input can be the launcher. |
| `modules.<id>.restart_limit` | `0`–`3` additional starts after spawn failure or nonzero/abnormal exit. Defaults to `0`; a successful exit is not restarted. |
| `modules.<id>.access` | `publish` sends events, `subscribe` receives matching events, `read_variables` reads other participants' contributions, `provide` declares operations, and `call` invokes operations. Omitted rights deny access. Writing and reading your own contributions needs no extra permission. |

The top-level fields above are optional. The bundled launcher uses `cli` as the instance owner, with full permissions; do not reuse that ID for a module. Names and request IDs are case-sensitive, 1–128 ASCII characters, with nonempty dot-separated segments made from letters, digits, `_`, and `-`. Filters accept an exact name, `prefix.*` (matches `prefix.name`, not `prefix`), or `*`. A subscription does not grant permission by itself.

## 2. Write and run a module

Save this as `worker.py`:

```python
import asyncio
import json
import sys

from yami.client import ConnectionClosed, Peer


async def main():
    async with Peer.from_env(
        operations=["example.echo"], subscriptions=["example.request"]
    ) as peer:
        locale = "en"
        for variable in peer.snapshot.variables:
            if (variable.name, variable.owner) == ("example.locale", "cli"):
                locale = json.loads(variable.json)

        (ready,) = await peer.publish([("example.ready", {"ready": True})])
        if ready.outcome != "accepted":
            raise RuntimeError(f"example.ready rejected: {ready.reason}")

        async for frame in peer.events():
            if frame.HasField("variable"):
                variable = frame.variable
                if (variable.name, variable.owner) == ("example.locale", "cli"):
                    locale = "en" if variable.removed else json.loads(variable.json)
            elif frame.HasField("event"):
                print(f"received {frame.event.message.type}", file=sys.stderr)
            elif frame.HasField("invoke") and frame.invoke.operation == "example.echo":
                request = json.loads(frame.invoke.json)
                if not isinstance(request, dict) or not isinstance(request.get("text"), str):
                    await peer.reply(frame.id, {"error": "invalid_text"}, succeeded=False)
                else:
                    await peer.reply(frame.id, {"text": request["text"], "locale": locale})


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except ConnectionClosed as error:
        raise SystemExit(str(error)) from error
```

```sh
.venv/bin/yami --router "$ROUTER_BIN" --config router.json --journal ./yami-router.jsonl
```

On Windows: `.\.venv\Scripts\yami.exe --router $env:ROUTER_BIN --config router.json --journal yami-router.jsonl`.

Expect a status with `"participant": "worker"` and `"connected": true`. The CLI prints `example.ready` only if it subscribed before the worker published it. `accepted` with `queued: 0` is valid. The CLI's monitor mode does not send test calls; stop it with `Ctrl+C` before trying the next example.

### Launch from your own interface or model core

Save as `host.py` and run `ROUTER_BIN="$ROUTER_BIN" .venv/bin/python host.py` (PowerShell: `.\.venv\Scripts\python.exe host.py` with `$env:ROUTER_BIN` set). This starts its own instance and verifies both publication and request/reply. Call `launch()` from the main thread. It accepts `modules` and optional `subscriptions`; unlike the CLI, it does not read `router.json` or apply its `variables` for you. Long-running hosts should arrange to exit the context cleanly on shutdown.

```python
import asyncio
from contextlib import aclosing
import json
import os
from pathlib import Path

from yami.cli import launch


async def wait_for_worker(peer):
    def available(participant):
        return (participant.id == "worker" and participant.connected
                and "example.echo" in participant.operations)

    if any(available(p) for p in peer.snapshot.participants):
        return
    async with asyncio.timeout(5), aclosing(peer.events()) as events:
        async for frame in events:
            if frame.HasField("participant") and available(frame.participant):
                return
    raise RuntimeError("worker did not connect")


async def main():
    config = json.loads(Path("router.json").read_text(encoding="utf-8"))
    async with launch(os.environ["ROUTER_BIN"], "yami-router.jsonl", config["modules"]) as peer:
        await wait_for_worker(peer)
        (sent,) = await peer.publish([("example.request", {"text": "hello"})])
        if sent.outcome != "accepted" or sent.queued != 1:
            raise RuntimeError(f"event was not queued: {sent}")
        result = await peer.call("example.echo", {"text": "hello"}, timeout_ms=2000)
        if result.outcome != "succeeded":
            raise RuntimeError(f"{result.outcome}: {result.reason}")
        print(json.loads(result.json))


if __name__ == "__main__":
    asyncio.run(main())
```

Expected output: `{'text': 'hello', 'locale': 'en'}`. To set initial variables as the host, call `peer.set_variable(name, value, instance_lifetime=True)` and check its outcome. A launcher written in another language can start the binary directly using the [launcher contract](development/router-platform-specification.md#launcher-contract).

## 3. Connect from any language

Generate your client from [`router_link.proto`](development/protocol/router_link.proto) from the router release. If you received this guide by itself, get the `.proto` (or the source archive) from [the release](https://github.com/user7851/yami-router/releases). The unrelated `router_module.proto` is not wire-compatible.

1. Read `YAMI_PARTICIPANT` (ID) and `YAMI_TOKEN` (credential) from the environment. On Linux, use `YAMI_SOCKET` to open a local gRPC channel over the Unix socket (for example `unix:/path/to/router.sock` with HTTP/2 authority `localhost`). On Windows, use `YAMI_ADDRESS` as the gRPC target (`127.0.0.1:<port>`). Neither transport uses TLS.
2. Open the bidirectional `/yami.router.v1.RouterLink/Connect` stream. Within five seconds, send `ClientFrame.hello` with `participant`, `token`, `operations` (exact names permitted by `provide`), and `subscriptions` (filters). The `Hello` frame can have an empty ID. The first successful response is `Snapshot`, listing participants and visible variables. Duplicate simultaneous connections for the same ID are rejected; reconnects get a new `generation`.
3. Keep both directions of the stream open. Read continuously and separate responses (`Ack`, `Reply`, `ProtocolError`) from unsolicited frames (`Event`, `Variable`, `Participant`, `Invoke`). After `Hello`, assign each request a valid nonempty ID unique among in-flight requests. To answer `Invoke`, send `ClientFrame.reply` with the **ID from that Invoke**, not an ID you generated. The router correlates the response with the caller's original request ID. The executor receives no acknowledgement for its `Reply`.
4. Encode `json` as one UTF-8 JSON value, without `NaN` or `Infinity`. Router-generated errors may omit JSON. A `ProtocolError` with an ID applies to that request; without an ID it applies to the connection. Invalid handshake declarations and authentication failures are gRPC status errors.

In Python, `Peer.from_env(...)` handles the transport, handshake, and request IDs. Use only one `peer.events()` consumer. Treat `peer.snapshot` as the initial view, not a live cache. Offload slow work from the consumer to bounded tasks so it can keep draining events.

## 4. Use events, calls, and state correctly

### Events

- `Publish` / `peer.publish([(type, value), ...])` accepts 1–32 items. A valid-size batch is processed in order, independently per item, without rollback. Each eligible connected subscriber can get at most one copy per item even if multiple filters match. The publisher can receive its own event if subscribed and permitted.
- `Ack.outcomes` has one result per item in input order: `accepted` or `rejected` with `reason`, `queued` (successful queue placements), and `skipped` (failed placements among matching peers). Queueing is not delivery or application processing. An empty or oversized batch instead gets one correlated `ProtocolError` with `invalid_batch_size`, with no deliveries; Python raises `RequestRejected` with a `reason` attribute.
- `Subscribe` and `Unsubscribe` (Python `peer.subscribe` and `peer.unsubscribe`) return a single item outcome and affect future publications on the current connection only. Status changes, variable changes, and invocations are not routed by event subscriptions.

### Calls

Use `peer.call(operation, value, timeout_ms=...)` to request one result. The caller needs `call`; the executor must declare the operation with `provide` permission. Validate the payload before executing. An executor sends `succeeded` or `failed`; put domain error details in JSON. `reason` is reserved for the router.

| Outcome | Meaning |
| --- | --- |
| `succeeded` | The executor confirmed success. |
| `failed` | The executor reported a domain error, or the router rejected the request (`invalid_call`, `permission_denied`). Check `reason` before decoding JSON. |
| `unavailable` | No eligible executor, or the invocation could not be queued to it. |
| `ambiguous` | More than one eligible executor; no invocation was sent. |
| `resource_exhausted` | The router reached its pending-call limit. |
| `unknown` | The invocation was queued, then its deadline elapsed or the executor disconnected. The action may have run. |

The timeout is 1–300,000 ms from queueing the `Invoke`. An elapsed timeout or caller disconnect does not cancel execution; late replies do not restore the result. Do not automatically retry side effects on `unknown`, `ConnectionClosed`, or local `TimeoutError`. If the application needs retries, agree on idempotency and an application-level way to check the prior outcome.

### State and readiness

- `SetVariable` / `peer.set_variable(name, value)` updates your contribution. Contributions use `(name, owner)` as the key; same-name values from multiple owners are not merged. With `remove=True`, remove your own contribution. On `Variable.removed`, remove the key locally without decoding JSON.
- Connection-lifetime contributions disappear on disconnect. Only the instance owner may set `instance_lifetime=True`. All values are in memory; use a separate component for durable history.
- `Participant.connected` is a transport status. For readiness visible to late joiners, use a readable state contribution or a check operation. A one-off event can only notify participants who are already subscribed.

## 5. Plan for limits and disconnects

| Resource | Limit |
| --- | --- |
| Participants | 64 including the owner |
| Filters and declarations | Up to 32 entries per permission list, 32 subscriptions, and 32 declared operations per connection |
| JSON and protobuf | 64 KiB per JSON value; 1 MiB per protobuf message, including a full batch |
| Server outgoing queue | 64 frames per connection; overflow disconnects the slow peer |
| Pending calls | 1024 per instance |
| State contributions | 256 entries and 512 KiB combined, including protobuf overhead |

After disconnect, stop old session handlers and rebuild from a fresh snapshot. Reapply subscriptions and state as appropriate. A still-running module can reconnect with its current token after the old connection closes; a supervised restart receives a fresh token. `Peer` instances are single-use and have no automatic reconnect or retry. There is no message replay or durable delivery.

Cancelling a Python task waiting for a `Peer` request stops the local wait. If the write has already started, the router may still receive and act on the request; cancellation does not retract it or close the shared connection.

Use the router's JSONL journal and the module's stderr to diagnose startup and delivery. The journal records metadata and outcomes without tokens or message bodies. This profile assumes trusted local processes: a private socket and tokens do not isolate code running under the same UID. Do not put secrets in shared variables or logs.
