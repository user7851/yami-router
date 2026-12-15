"""Run the first-turn CLI on an opened RouterLink Next owner Peer."""

import asyncio
from contextlib import aclosing
from dataclasses import dataclass
import json
from uuid import uuid4

from . import router_link_next_pb2 as wire
from .client_next import OutcomeUnknown, ProtocolError, RequestRejected
from .first_turn import READY, REQUEST, RESPONSES
from .first_turn_cli import TurnInput, accept_response, show_error, show_row, stdin_lines
from .tools import CATALOG
from .tools_next import read_catalog


_TURN_SECONDS = 10
_CATALOG_INTERVAL = 0.25
_CATALOG_WAIT_SECONDS = 1.5


def _channel(kind, value):
    namespace, leaf = kind.split(".")
    return {namespace: {leaf: value}}


@dataclass
class _PendingTurn:
    turn_id: str
    cli_generation: int
    model_generation: int
    completed: asyncio.Future


class _FirstTurn(TurnInput):
    def __init__(self, model, tools_owner):
        self.model = model
        self.tools_owner = tools_owner
        self.ready = asyncio.Event()
        self.model_generation = None
        self.pending = None
        self.catalog = None

    def _sync_model(self, peer):
        model = peer.peers.get(self.model)
        current = model.peer.generation if model is not None and model.phase == wire.PHASE_ACTIVE else None
        if self.model_generation != current:
            self.ready.clear()
            self.model_generation = None
        pending = self.pending
        if pending is not None and pending.model_generation != current and not pending.completed.done():
            pending.completed.set_result("model_disconnected")
        return current

    def _set_catalog(self, catalog):
        if self.catalog != catalog:
            self.catalog = catalog
            show_row({"variable": CATALOG, "owner": self.tools_owner, "value": None if catalog is None else catalog[1]})

    async def poll_catalog(self, peer):
        while True:
            try:
                async with asyncio.timeout(_CATALOG_WAIT_SECONDS):
                    catalog = await read_catalog(peer, self.tools_owner, timeout_ms=1000)
            except TimeoutError:
                catalog = None
            self._set_catalog(catalog)
            await asyncio.sleep(_CATALOG_INTERVAL)

    async def watch_presence(self, peer, on_presence):
        async for change in peer.peer_changes():
            if on_presence is not None:
                on_presence(change)
            if change.peer.participant == self.model:
                self._sync_model(peer)
            if change.peer.participant == self.tools_owner and self.catalog is not None:
                provider = peer.peers.get(self.tools_owner)
                if provider is None or provider.peer != self.catalog[0]:
                    self._set_catalog(None)

    async def display(self, peer):
        async for delivery in peer.deliveries():
            if delivery.sender != self.model or delivery.sender_generation != self._sync_model(peer):
                continue
            try:
                document = json.loads(delivery.json)
            except (ValueError, RecursionError):
                continue
            if not isinstance(document, dict) or document.keys() != {"first_turn"}:
                continue
            channel = document["first_turn"]
            if not isinstance(channel, dict) or len(channel) != 1:
                continue
            leaf, value = next(iter(channel.items()))
            kind = f"first_turn.{leaf}"
            if kind not in RESPONSES or not isinstance(value, dict):
                continue
            if kind == READY:
                if value != {"cli_generation": str(peer.generation)} or self.ready.is_set():
                    continue
                self.model_generation = delivery.sender_generation
                self.ready.set()
            else:
                pending = self.pending
                if (pending is None or pending.model_generation != delivery.sender_generation
                        or value.get("cli_generation") != str(pending.cli_generation)
                        or not accept_response(kind, value, pending.turn_id, pending.completed)):
                    continue
            show_row({"sender": delivery.sender, "type": kind, "value": value})

    async def turn(self, peer, text, *, tool=None):
        turn_id = uuid4().hex
        try:
            async with asyncio.timeout(_TURN_SECONDS):
                while True:
                    await self.ready.wait()
                    self._sync_model(peer)
                    if self.ready.is_set():
                        break
        except TimeoutError:
            show_error("model_not_ready", turn_id)
            return

        completed = asyncio.get_running_loop().create_future()
        self.pending = _PendingTurn(turn_id, peer.generation, self.model_generation, completed)
        request = {"turn_id": turn_id, "text": text, "model_generation": str(self.model_generation)}
        if tool is not None:
            request["tool"] = tool
        try:
            reason = await self._await_turn(peer, request, completed)
            if reason is not None:
                show_error(reason, turn_id)
        finally:
            self.pending = None

    async def _await_turn(self, peer, request, completed):
        # Await the application terminal and publication ack independently.
        # Cancelling the waiter preserves wire correlation for a late ack.
        operation = peer.publish(_channel(REQUEST, request))
        publication = asyncio.create_task(operation.result())
        try:
            async with asyncio.timeout(_TURN_SECONDS):
                await asyncio.wait((publication, completed), return_when=asyncio.FIRST_COMPLETED)
                if completed.done():
                    return completed.result()
                ack = publication.result()
                if not ack.queued:
                    return "request_not_queued"
                return await asyncio.shield(completed)
        except TimeoutError:
            return completed.result() if completed.done() else "turn_timeout"
        except RequestRejected as error:
            return wire.ErrorCode.Name(error.code).removeprefix("ERROR_CODE_").lower()
        except OutcomeUnknown:
            return "request_unknown"
        finally:
            if not completed.done():
                completed.cancel()
            publication.cancel()
            await asyncio.gather(publication, return_exceptions=True)


async def run(peer, model, *, tools_owner=None, lines=None, on_presence=None):
    """Install demo subscriptions, activate, and run sequential input until EOF.

    The caller owns Connect and supplies the trusted model and optional catalog
    owner names. The optional synchronous callback observes lifecycle changes.
    Call once per Connect; no subscriptions or turns are replayed.
    """
    async with asyncio.timeout(_TURN_SECONDS):
        for kind in RESPONSES:
            ack = await peer.subscribe(_channel(kind, True)).result()
            if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                raise ProtocolError("first-turn CLI subscription was not acknowledged")
        ack = await peer.activate().result()
        if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
            raise ProtocolError("first-turn CLI activation was not acknowledged")

    demo = _FirstTurn(model, tools_owner)
    async with asyncio.TaskGroup() as tasks:
        background = [tasks.create_task(demo.display(peer)), tasks.create_task(demo.watch_presence(peer, on_presence))]
        if tools_owner is not None:
            background.append(tasks.create_task(demo.poll_catalog(peer)))
        try:
            if lines is None:
                async with aclosing(stdin_lines()) as stdin:
                    await demo.run(peer, stdin)
            else:
                await demo.run(peer, lines)
        finally:
            for task in background:
                task.cancel()
