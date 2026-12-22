"""Check default and cap-aware result parts on a standalone Windows router."""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
from tempfile import TemporaryDirectory

from yami.client_next import MAX_FRAME, Peer

from run_next_bench import Fixture, StateTraffic, address, digest, json_bytes


def bootstrap(journal, token, size):
    config = {"journal": str(journal), "owner": "bench", "token": token, "modules": {}}
    if size is not None:
        config["result_part_bytes"] = size
    return (json.dumps(config) + "\n").encode()


async def check_read(endpoint, token):
    value = "x" * (9 * 1024 * 1024)
    fixture = Fixture(address("next_bench", "scalar"), (value,), (digest(json_bytes(value)),))
    async with Peer(endpoint, "bench", token, part_bytes=MAX_FRAME) as peer:
        traffic = StateTraffic(peer)
        write = await traffic.operation("write", fixture)
        assert write["status"] == "ok", write["status"]
        read = await traffic.operation("read", fixture)
        assert read["status"] == "ok", read["status"]
        return read["result_frame_bytes"]


async def check_size(router, directory, size, expected):
    journal = directory / f"{expected}.jsonl"
    token = secrets.token_hex(32)
    proc = await asyncio.create_subprocess_exec(
        str(router), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW,
    )
    try:
        proc.stdin.write(bootstrap(journal, token, size))
        await proc.stdin.drain()
        ready = await asyncio.wait_for(proc.stdout.readline(), 10)
        assert re.fullmatch(rb"ready 127\.0\.0\.1:[0-9]+\r?\n", ready), "router did not report readiness"
        frames = await check_read(ready.decode().split()[1], token)
    finally:
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 10)
        except TimeoutError:
            proc.kill()
            await proc.wait()
            raise

    assert proc.returncode == 0
    assert json.loads(journal.read_bytes().splitlines()[-1])["action"] == "router.stop"
    assert (len(frames), max(frames)) == expected, frames
    print(f"result_part_bytes={size if size is not None else 'omitted'}: "
          f"count={len(frames)}, max_protobuf_bytes={max(frames)}, router.stop")


async def check(router, directory):
    for size in (0, -1, MAX_FRAME + 1, "65536"):
        journal = directory / "invalid.jsonl"
        result = subprocess.run(
            [str(router)], input=bootstrap(journal, secrets.token_hex(32), size),
            capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=10,
        )
        assert result.returncode != 0 and not result.stdout and not journal.exists()
        expected_error = b"invalid bootstrap JSON" if size in (-1, "65536") else b"result_part_bytes must be"
        assert expected_error in result.stderr
    print("invalid bootstrap sizes rejected before readiness")
    await check_size(router, directory, None, (145, 65549))
    await check_size(router, directory, MAX_FRAME, (2, MAX_FRAME))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("router", type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("this check uses Windows bootstrap lifetime")
    with TemporaryDirectory(prefix="next-result-parts-") as directory:
        asyncio.run(check(args.router.resolve(), Path(directory)))
