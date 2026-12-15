"""Start a local RouterLink Next instance and run a monitor or the first-turn CLI."""

import asyncio
from contextlib import asynccontextmanager
import json
import re
import signal
import sys

from . import first_turn_cli_next, router_link_next_pb2 as wire
from ._launcher import router_process, run_cli
from .client_next import ConnectionClosed, OutcomeUnknown, Peer, ProtocolError, RequestRejected
from .first_turn_cli import show_row
from .tools import CATALOG


_SETUP_SECONDS = 10
_CHANNEL_KEY = re.compile(r"[A-Za-z0-9_-]+")
_OPERATION = re.compile(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*")


def _address_steps(address):
    steps = []
    while address is not True:
        if not isinstance(address, dict) or len(address) != 1:
            raise ValueError("expected a one-key-per-step JSON address ending in true")
        (step, address), = address.items()
        if not isinstance(step, str):
            raise ValueError("address keys must be strings")
        steps.append(step)
    return steps


def _validate_access(modules):
    if not isinstance(modules, dict):
        raise ValueError("modules must be an object")
    for name, module in modules.items():
        if not isinstance(module, dict) or module.keys() - {"command", "restart_limit", "access"}:
            raise ValueError(f"module {name}: expected command, restart_limit and/or access")
        access = module.get("access", {})
        if not isinstance(access, dict) or access.keys() - {"publish", "subscribe", "provide", "call"}:
            raise ValueError(f"module {name}: invalid Next access object")
        for field, rules in access.items():
            if not isinstance(rules, list) or len(rules) > 32:
                raise ValueError(f"module {name}: access.{field} must be a list of up to 32 rules")
            if field in {"publish", "subscribe"}:
                for rule in rules:
                    steps = _address_steps(rule)
                    if len(steps) != 2 or not all(map(_CHANNEL_KEY.fullmatch, steps)):
                        raise ValueError(f"module {name}: access.{field} requires exact two-key channels")
            elif any(not isinstance(rule, str) or len(rule) > 128 or not _OPERATION.fullmatch(rule)
                     for rule in rules):
                raise ValueError(f"module {name}: access.{field} requires exact operation names")


async def _check_change(operation, action):
    ack = await operation.result()
    if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
        raise ProtocolError(f"{action} was not acknowledged")


async def _subscribe(peer, subscriptions):
    async with asyncio.timeout(_SETUP_SECONDS):
        for address in subscriptions:
            await _check_change(peer.subscribe(address), "initial subscription")


@asynccontextmanager
async def launch(binary, journal, modules, *, subscriptions=()):
    """Open an owner Peer and acknowledge initial subscriptions; caller activates it."""
    _validate_access(modules)
    async with router_process(binary, journal, modules) as (endpoint, token):
        target = endpoint if sys.platform == "win32" else f"unix:{endpoint}"
        async with Peer(target, "cli", token) as peer:
            await _subscribe(peer, subscriptions)
            yield peer


def _profile(config):
    if not isinstance(config, dict) or config.keys() - {"modules", "seed", "subscriptions", "first_turn"}:
        raise ValueError("Next config accepts modules, seed, subscriptions and first_turn")
    modules = config.get("modules", {})
    seed = config.get("seed", [])
    subscriptions = config.get("subscriptions", [])
    if not isinstance(seed, list) or not isinstance(subscriptions, list):
        raise ValueError("seed and subscriptions must be lists")
    _validate_access(modules)
    for edit in seed:
        if not isinstance(edit, dict) or edit.keys() != {"address", "value"}:
            raise ValueError("seed expects edits with address and value")
        steps = _address_steps(edit["address"])
        if not steps or not all(_object_key(step) for step in steps):
            raise ValueError("seed requires an exact non-root address of object keys")
    for address in subscriptions:
        _address_steps(address)

    model = config.get("first_turn")
    tools_owner = None
    if "first_turn" in config:
        if not isinstance(model, str) or model not in modules:
            raise ValueError("first_turn must name a configured model module")
        providers = [name for name, module in modules.items()
                     if CATALOG in module.get("access", {}).get("provide", [])]
        if len(providers) > 1:
            raise ValueError("first_turn requires at most one configured catalog provider")
        tools_owner = next(iter(providers), None)
    return modules, seed, subscriptions, model, tools_owner


def _object_key(step):
    if step.startswith("~"):
        return step == "~*" or step.startswith(("~#", "~~"))
    return step != "*" and not step.startswith("#")


async def _seed(peer, edits):
    if not edits:
        return
    operation = peer.state_write(edits)
    try:
        async with asyncio.timeout(_SETUP_SECONDS):
            result = await operation.result()
    except TimeoutError as error:
        raise OutcomeUnknown(operation.request_id) from error
    rows = result.get("results") if isinstance(result, dict) else None
    if not isinstance(rows, list) or len(rows) != len(edits) or any(
        not isinstance(row, dict) or not isinstance(row.get("status"), str) for row in rows
    ):
        raise ProtocolError("invalid initial seed result")
    for index, row in enumerate(rows, 1):
        if row["status"] != "ok":
            raise RuntimeError(f"initial seed edit {index} rejected: {row['status']}")


def _show_presence(presence):
    show_row({"participant": presence.peer.participant, "generation": str(presence.peer.generation),
              "phase": wire.Phase.Name(presence.phase).removeprefix("PHASE_").lower(),
              "connected": presence.phase != wire.PHASE_DISCONNECTED,
              "operations": list(presence.operations)})


async def _monitor(peer):
    async def presence():
        async for entry in peer.peer_changes():
            _show_presence(entry)

    async def deliveries():
        async for delivery in peer.deliveries():
            show_row({"sender": delivery.sender, "sender_generation": str(delivery.sender_generation),
                      "value": json.loads(delivery.json)})

    try:
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(presence())
            tasks.create_task(deliveries())
    except* ConnectionClosed as errors:
        raise ProtocolError("router disconnected") from errors
    raise ProtocolError("router disconnected")


async def _run_session(options, profile):
    modules, seed, subscriptions, model, tools_owner = profile
    async with launch(options.router, options.journal, modules) as peer:
        # Snapshot Ready before awaiting any setup commands; subsequent changes
        # are already queued by Peer and will be emitted after this snapshot.
        initial = peer.peers
        await _subscribe(peer, subscriptions)
        await _seed(peer, seed)
        for entry in initial.values():
            _show_presence(entry)
        if model is None:
            async with asyncio.timeout(_SETUP_SECONDS):
                await _check_change(peer.activate(), "monitor activation")
            await _monitor(peer)
            return

        demo = asyncio.create_task(first_turn_cli_next.run(
            peer, model, tools_owner=tools_owner, on_presence=_show_presence,
        ))
        closed = asyncio.create_task(peer.closed.wait())
        try:
            await asyncio.wait((demo, closed), return_when=asyncio.FIRST_COMPLETED)
            if demo.done():
                await demo
            if closed.done():
                raise ProtocolError("router disconnected")
        finally:
            for task in (demo, closed):
                task.cancel()
            await asyncio.gather(demo, closed, return_exceptions=True)


async def _run(options, config):
    profile = _profile(config)
    loop = asyncio.get_running_loop()
    stopped = asyncio.Event()
    signals = (signal.SIGINT, signal.SIGTERM) if sys.platform == "linux" else ()
    for sig in signals:
        loop.add_signal_handler(sig, stopped.set)
    session = asyncio.create_task(_run_session(options, profile))
    stop = asyncio.create_task(stopped.wait())
    try:
        await asyncio.wait((session, stop), return_when=asyncio.FIRST_COMPLETED)
        if session.done():
            await session
    finally:
        for task in (session, stop):
            task.cancel()
        await asyncio.gather(session, stop, return_exceptions=True)
        for sig in signals:
            loop.remove_signal_handler(sig)


def _unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate key in Next config")
        result[key] = value
    return result


def _load_config(text):
    config = json.loads(text, object_pairs_hook=_unique_keys)
    # Validate that all values can be sent as strict UTF-8 JSON before startup.
    json.dumps(config, ensure_ascii=False, allow_nan=False).encode("utf-8")
    return config


def main():
    run_cli(_run, prog="yami", description=__doc__, load_config=_load_config,
            extra_errors=(OutcomeUnknown, RequestRejected, ExceptionGroup))


if __name__ == "__main__":
    main()
