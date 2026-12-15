import asyncio
from contextlib import asynccontextmanager, nullcontext
import json
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest

from yami import _launcher, cli, cli_next, router_link_next_pb2 as wire
from yami.client_next import ProtocolError, RequestRejected

from test_first_turn_cli_next import activated, read_lines, setup
from test_workers_next import presence, router, send


EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


def profile(name):
    return cli_next._load_config((EXAMPLES / f"next-{name}.json").read_text(encoding="utf-8"))


@pytest.mark.parametrize("name,model,tools", [("minimal", "model", None), ("full", "model", "tools"),
                                              ("monitor", None, None)])
def test_profiles(name, model, tools):
    modules, seed, subscriptions, actual_model, actual_tools = cli_next._profile(profile(name))
    assert (actual_model, actual_tools) == (model, tools)
    assert {module["command"][2] for module in modules.values()} == {
        "minimal": {"yami.first_turn_model"},
        "full": {"yami.first_turn_model", "yami.tools", "yami.context"},
        "monitor": {"yami.first_turn_model"},
    }[name]
    assert bool(seed) == bool(subscriptions) == (name == "monitor")


@pytest.mark.parametrize("config", [
    {"variables": {}}, {"first_turn": None}, {"seed": [{"address": True, "value": {}}]},
    {"seed": [{"address": {"x": {"*": True}}, "value": 0}]},
    {"modules": {"model": {"access": {"publish": ["first_turn.ready"]}}}},
    {"modules": {"model": {"access": {"read_variables": []}}}},
    {"modules": {"model": {"access": {"call": ["x.*"]}}}},
    {"modules": {"model": {"access": {"call": ["x"] * 33}}}},
])
def test_invalid_profile(config):
    with pytest.raises(ValueError):
        cli_next._profile(config)


def test_ambiguous_catalog_and_duplicate_config_keys():
    config = profile("full")
    config["modules"]["backup"] = config["modules"]["tools"]
    with pytest.raises(ValueError, match="catalog provider"):
        cli_next._profile(config)
    with pytest.raises(ValueError, match="duplicate key"):
        cli_next._load_config(r'{"modules": {}, "modul\u0065s": {}}')


@pytest.mark.parametrize("platform", ["win32", "linux"])
def test_shared_bootstrap_keeps_platform_lifetime_and_yields_after_ack(platform, monkeypatch, tmp_path):
    monkeypatch.setattr(_launcher.sys, "platform", platform)
    monkeypatch.setattr(_launcher.subprocess, "CREATE_NO_WINDOW", 0x08000000, raising=False)
    # The subprocess is mocked and never binds a socket. Keep this fixture
    # independent of the host's TEMP path length when exercising Linux bootstrap.
    monkeypatch.setattr(_launcher, "tempfile", SimpleNamespace(
        TemporaryDirectory=lambda *, prefix: nullcontext("fixture"),
    ))
    stdin = Mock(drain=AsyncMock())
    stdout = Mock(readline=AsyncMock(return_value=b"ready 127.0.0.1:43123\n" if platform == "win32" else b"ready\n"))
    process = Mock(stdin=stdin, stdout=stdout, returncode=None, wait=AsyncMock(return_value=0))
    spawn = AsyncMock(return_value=process)
    monkeypatch.setattr(_launcher.asyncio, "create_subprocess_exec", spawn)
    monkeypatch.setattr(_launcher.secrets, "token_hex", lambda _: "fixture-token")
    address = {"example": {"*": True}}
    modules = {"model": {"command": ["python", "-m", "yami.first_turn_model"], "access": {}}}
    result = AsyncMock(return_value=wire.ChangeAck(status=wire.CHANGE_STATUS_NO_CHANGE))

    @asynccontextmanager
    async def peer(target, participant, token):
        bootstrap = json.loads(stdin.write.call_args.args[0])
        assert (participant, token, bootstrap["owner"]) == ("cli", "fixture-token", "cli")
        assert bootstrap["modules"] == modules
        assert bootstrap.keys() == {"journal", "owner", "token", "modules"} | (
            {"socket"} if platform == "linux" else set())
        assert stdin.write.call_args.args[0].endswith(b"\n")
        if platform == "win32":
            assert target == "127.0.0.1:43123" and not stdin.close.called
        else:
            assert target == f"unix:{bootstrap['socket']}" and stdin.close.called
        yield SimpleNamespace(subscribe=Mock(return_value=SimpleNamespace(result=result)))

    monkeypatch.setattr(cli_next, "Peer", peer)

    async def check():
        async with cli.launch("router", tmp_path / "router.jsonl", modules, subscriptions=[address]) as opened:
            opened.subscribe.assert_called_once_with(address)
            result.assert_awaited_once()

    asyncio.run(check())
    assert spawn.call_args.args == (("router",) if platform == "win32" else ("router", str(_launcher.os.getpid())))
    assert stdin.close.called
    assert process.terminate.called == (platform == "linux")
    process.wait.assert_awaited_once()


def patch_launcher(monkeypatch, peer):
    @asynccontextmanager
    async def launch(binary, journal, modules):
        async with peer:
            yield peer

    monkeypatch.setattr(cli_next, "launch", launch)


def test_monitor_loopback_orders_setup_and_reports_ready_lifecycle_and_delivery(monkeypatch, capsys):
    config = profile("monitor")

    async def script(requests, context):
        for address in config["subscriptions"]:
            change = await anext(requests)
            assert json.loads(change.subscription_change.add) == address
            await send(context, request_id=change.request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
        write = await anext(requests)
        assert json.loads(write.state_write.json) == {"edits": config["seed"]}
        await send(context, request_id=write.request_id,
                   result_part=wire.Chunk(index=0, last=True, data=b'{"results":[{"status":"ok"}]}'))
        activate = await anext(requests)
        assert activate.WhichOneof("body") == "activate" and not activate.activate.operations
        await send(context, request_id=activate.request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
        model = presence("model", 7)
        model.phase = wire.PHASE_ACTIVE
        await send(context, peer_changed=model)
        await send(context, delivery=wire.Delivery(sender="model", sender_generation=7,
                                                   json=b'{"first_turn":{"ready":{}}}'))

    async def check():
        async with router("cli", script, others=[presence("model", 7)]) as peer:
            patch_launcher(monkeypatch, peer)
            with pytest.raises(ProtocolError, match="disconnected"):
                await cli_next._run(SimpleNamespace(router="router", journal="journal"), config)

    asyncio.run(check())
    rows = [json.loads(row) for row in capsys.readouterr().out.splitlines()]
    assert [row["phase"] for row in rows if row.get("participant") == "model"] == ["connected", "active"]
    assert {"sender": "model", "sender_generation": "7", "value": {"first_turn": {"ready": {}}}} in rows


@pytest.mark.parametrize("name", ["minimal", "full"])
def test_demo_uses_existing_cli_to_subscribe_and_activate(monkeypatch, name):
    config = profile(name)
    original = cli_next.first_turn_cli_next.run
    run = AsyncMock()

    async def demo(peer, model, *, tools_owner, on_presence):
        await run(model, tools_owner=tools_owner)
        await original(peer, model, tools_owner=tools_owner, lines=read_lines(), on_presence=on_presence)

    monkeypatch.setattr(cli_next.first_turn_cli_next, "run", demo)

    async def script(requests, context):
        await activated(context, await setup(requests, context), 1)
        await anext(requests, None)

    async def check():
        async with router("cli", script) as peer:
            patch_launcher(monkeypatch, peer)
            await cli_next._run(SimpleNamespace(router="router", journal="journal"), config)

    asyncio.run(check())
    run.assert_awaited_once_with("model", tools_owner="tools" if name == "full" else None)


@pytest.mark.parametrize("failure", ["subscribe", "seed", "seed-result"])
def test_failed_setup_does_not_activate_or_retry(monkeypatch, failure):
    config = {"subscriptions": [True], "seed": [{"address": {"example": True}, "value": "en"}]}

    async def script(requests, context):
        change = await anext(requests)
        if failure == "subscribe":
            await send(context, request_id=change.request_id,
                       request_error=wire.RequestError(code=wire.ERROR_CODE_PERMISSION_DENIED))
        else:
            await send(context, request_id=change.request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
            write = await anext(requests)
            assert write.WhichOneof("body") == "state_write"
            data = b'{"results":[{"status":"protected_path"}]}' if failure == "seed" else b'{"results":[]}'
            await send(context, request_id=write.request_id, result_part=wire.Chunk(index=0, last=True, data=data))
        assert await anext(requests, None) is None

    async def check():
        async with router("cli", script) as peer:
            patch_launcher(monkeypatch, peer)
            with pytest.raises({"subscribe": RequestRejected, "seed": RuntimeError, "seed-result": ProtocolError}[failure]):
                await cli_next._run(SimpleNamespace(router="router", journal="journal"), config)

    asyncio.run(check())
