"""Sequential stdin turns for the opt-in CLI demo."""

import asyncio
from concurrent.futures import Future
from contextlib import aclosing
import json
import os
from queue import SimpleQueue
import sys
from threading import Thread
from uuid import uuid4

from .first_turn import DELTA, DEMO_TOOL, DONE, ERROR, MAX_TEXT, READY, REQUEST


async def stdin_lines():
    read_chunks = _windows_stdin_chunks if sys.platform == "win32" else _posix_stdin_chunks
    encoding = sys.stdin.encoding
    buffered = bytearray()
    async with aclosing(read_chunks()) as chunks:
        async for chunk in chunks:
            buffered.extend(chunk)
            while (end := buffered.find(b"\n")) != -1:
                line = buffered[:end].removesuffix(b"\r")
                del buffered[:end + 1]
                yield line.decode(encoding, errors="replace")
    if buffered:
        yield buffered.decode(encoding, errors="replace")


async def _posix_stdin_chunks():
    # Read without blocking the event loop on a terminal or pipe, and without
    # leaving a background readline running when SIGINT cancels the demo.
    fd = sys.stdin.fileno()
    loop = asyncio.get_running_loop()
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
            return
        yield chunk


async def _windows_stdin_chunks():
    # The raw stream supports the Windows console's UTF-8 input and avoids
    # leaving the buffered stdin lock held during interpreter shutdown.
    stdin = sys.stdin.buffer.raw
    requests = SimpleQueue()

    def read_chunks():
        while (request := requests.get()) is not None:
            if not request.set_running_or_notify_cancel():
                continue
            try:
                chunk = stdin.read(4096)
            except Exception as error:
                request.set_exception(error)
                return
            request.set_result(chunk)

    # Console and redirected stdin can both block until input arrives. A
    # daemon outside asyncio's executor lets the CLI exit during that read.
    # Only request input when the previous turn is complete.
    Thread(target=read_chunks, name="yami-stdin", daemon=True).start()
    try:
        while True:
            request = Future()
            requests.put(request)
            chunk = await asyncio.wrap_future(request)
            if not chunk:
                return
            yield chunk
    finally:
        requests.put(None)


def show_row(row, *, ensure_ascii=False):
    print(json.dumps(row, ensure_ascii=ensure_ascii), flush=True)


def show_error(reason, turn_id=None):
    show_row({"turn_id": turn_id, "error": reason}, ensure_ascii=True)


def accept_response(kind, value, turn_id, completed):
    if value.get("turn_id") != turn_id or completed.done():
        return False
    if kind == DELTA:
        return isinstance(value.get("text"), str)
    if kind == DONE or (kind == ERROR and isinstance(value.get("reason"), str)):
        completed.set_result(None)
        return True
    return False


class TurnInput:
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


class FirstTurn(TurnInput):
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
        return accept_response(kind, value, *self.pending)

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
