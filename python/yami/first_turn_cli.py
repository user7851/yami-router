"""Sequential stdin turns for the opt-in CLI demo."""

import asyncio
import json
import os
import sys
from uuid import uuid4

from .first_turn import DELTA, DEMO_TOOL, DONE, ERROR, MAX_TEXT, READY, REQUEST


async def stdin_lines():
    # Read without blocking the event loop on a terminal or pipe, and without
    # leaving a background readline running when SIGINT cancels the demo.
    fd = sys.stdin.fileno()
    loop = asyncio.get_running_loop()
    buffered = bytearray()
    while True:
        readable = asyncio.Event()
        try:
            loop.add_reader(fd, readable.set)
        except PermissionError:
            # epoll cannot watch a redirected regular file or /dev/null.
            pass
        else:
            try:
                await readable.wait()
            finally:
                loop.remove_reader(fd)
        chunk = os.read(fd, 4096)
        if not chunk:
            if buffered:
                yield buffered.decode(sys.stdin.encoding, errors="replace")
            return
        buffered.extend(chunk)
        while (end := buffered.find(b"\n")) != -1:
            line = buffered[:end].removesuffix(b"\r")
            del buffered[:end + 1]
            yield line.decode(sys.stdin.encoding, errors="replace")


def show_error(reason, turn_id=None):
    print(json.dumps({"turn_id": turn_id, "error": reason}), flush=True)


class FirstTurn:
    def __init__(self, model):
        self.model = model
        self.ready = asyncio.Event()
        self.generation = None
        self.pending = None

    def participant(self, participant):
        if (participant.id == self.model and not participant.connected
                and participant.generation == self.generation):
            self.ready.clear()
            self.generation = None
            if self.pending is not None:
                _, completed = self.pending
                if not completed.done():
                    completed.set_result("model_disconnected")

    def event(self, event, value):
        """Return whether a demo message should be shown by the CLI."""
        kind = event.message.type
        if event.sender != self.model or not isinstance(value, dict):
            return False
        if kind == READY and value == {}:
            self.generation = event.generation
            self.ready.set()
            return True
        if event.generation != self.generation or self.pending is None:
            return False
        turn_id, completed = self.pending
        if value.get("turn_id") != turn_id or completed.done():
            return False
        if kind == DELTA:
            return isinstance(value.get("text"), str)
        if kind == DONE or (kind == ERROR and isinstance(value.get("reason"), str)):
            completed.set_result(None)
            return True
        return False

    async def run(self, peer, lines):
        async for text in lines:
            if not text.strip():
                continue
            tool = None
            if text == "/uppercase" or text.startswith("/uppercase "):
                tool = DEMO_TOOL
                text = text.partition(" ")[2]
                if not text.strip():
                    show_error("invalid_text")
                    continue
            if len(text) > MAX_TEXT:
                show_error("input_too_long")
                continue
            await self.turn(peer, text, tool=tool)

    async def turn(self, peer, text, *, tool=None):
        turn_id = uuid4().hex
        try:
            async with asyncio.timeout(10):
                await self.ready.wait()
        except TimeoutError:
            show_error("model_not_ready", turn_id)
            return
        completed = asyncio.get_running_loop().create_future()
        self.pending = turn_id, completed
        request = {"turn_id": turn_id, "text": text}
        if tool is not None:
            request["tool"] = tool
        try:
            async with asyncio.timeout(10):
                result, = await peer.publish([(REQUEST, request)])
                if result.outcome != "accepted":
                    show_error(result.reason, turn_id)
                elif not result.queued:
                    show_error("request_not_queued", turn_id)
                elif reason := await completed:
                    show_error(reason, turn_id)
        except TimeoutError:
            show_error("turn_timeout", turn_id)
        finally:
            self.pending = None
