"""Unscored Windows probe of publisher write occupancy and gRPC callback dispatch."""

import argparse
import asyncio
import json
from pathlib import Path
import shutil
import sys
from time import perf_counter_ns as now

import run_windows_matrix as host


def driver():
    import stock_bench as bench

    diagnostic = bench.PublicationDiagnostic(limit=32000)
    peer_type = bench.client_next.Peer
    enter = peer_type.__aenter__
    run_benchmark = bench.run_benchmark
    active = None
    previous = None

    class Stream:
        def __init__(self, peer):
            self.peer = peer
            self.stream = peer._stream

        def __getattr__(self, name):
            return getattr(self.stream, name)

        async def write(self, data):
            nonlocal active, previous
            # Large upload parts don't need decoding to account for occupancy.
            kind, request_id = "bulk", None
            if len(data) < 65536:
                frame = bench.wire.ClientFrame.FromString(data)
                kind, request_id = frame.WhichOneof("body"), frame.request_id
            started = now()
            entry = {"task": asyncio.current_task()}
            active = entry
            try:
                return await self.stream.write(data)
            finally:
                ended = now()
                active = None
                diagnostic.record("write", started, end_ns=ended, command=kind, request_id=request_id,
                                  previous_end_ns=previous, queued=len(self.peer._commands),
                                  posted_ns=entry.get("posted"), callback_ns=entry.get("ran"),
                                  callback_end_ns=entry.get("done"))
                previous = ended

    async def traced_enter(peer):
        result = await enter(peer)
        role = "SHARED" if "--shared" in sys.argv else "PUBLISHER"
        if peer._participant == bench.os.environ[f"YAMI_BENCH_{role}_PARTICIPANT"]:
            peer._stream = Stream(peer)
        return result

    async def traced_benchmark(*args, **kwargs):
        loop = asyncio.get_running_loop()
        original = loop.call_soon_threadsafe

        def post(callback, *args, context=None):
            if getattr(callback, "__name__", None) != "_handle_callback_wrapper" or active is None:
                return original(callback, *args, context=context)
            posted = now()

            def dispatch():
                entry = active
                waiter = None if entry is None else entry["task"]._fut_waiter
                pending = waiter is not None and not waiter.done()
                ran = now()
                callback(*args)
                if pending and waiter.done():
                    entry.update(posted=posted, ran=ran, done=now())

            return original(dispatch, context=context)

        loop.call_soon_threadsafe = post
        try:
            return await benchmark(*args, **kwargs)
        finally:
            loop.call_soon_threadsafe = original

    def traced_run(args, corpus, run, identity):
        path = args.output.with_name("writer.jsonl")
        with path.open("x", encoding="utf-8", newline="\n") as output:
            try:
                return run_benchmark(args, corpus, run, identity)
            finally:
                diagnostic.write(output, {**identity, "shared": args.shared})

    # Attach publication timestamps without using the separate-only diagnostic CLI,
    # and keep the normal warmup/setup and measured operation rows.
    traffic_init = bench.PublicationTraffic.__init__

    def traced_traffic(self, publisher, subscriber, name, limit, unused=None):
        traffic_init(self, publisher, subscriber, name, limit, diagnostic)

    peer_type.__aenter__ = traced_enter
    bench.PublicationTraffic.__init__ = traced_traffic
    benchmark = bench.benchmark
    bench.benchmark = traced_benchmark
    bench.run_benchmark = traced_run
    return bench.main()


async def main(args):
    sys.path.insert(0, str(args.tooling))
    from run_next_bench import file_digest

    fixture = json.loads(args.fixture.read_text(encoding="utf-8"))
    actual = {"wheel_sha256": file_digest(args.wheel),
              "corpus_manifest_sha256": file_digest(args.corpus / "manifest.json"),
              "python": host.platform.python_version(), "grpcio": host.version("grpcio"),
              "protobuf": host.version("protobuf"), "yami": host.version("yami")}
    assert all(fixture[key] == value for key, value in actual.items())
    plan = {cell["number"]: cell for cell in host.schedule()}
    historical = json.loads(args.historical.read_text(encoding="utf-8"))
    cells = [plan[number] for number in (74, 112, 186)]
    historical_plan = {cell["number"]: cell for cell in historical["plan"]}
    assert all(cell == historical_plan[cell["number"]] for cell in cells)
    host.store(args.out / "manifest.json", actual | {
        "source_commit": args.commit, "router_sha256": file_digest(args.router), "seed": host.SEED,
        "scored": False, "plan": cells, "platform": host.platform.platform(),
        "matrix_runner_sha256": file_digest(Path(host.__file__)),
    })
    tooling = Path(__file__).parent / "probe-tooling"
    tooling.mkdir()
    shutil.copyfile(args.tooling / "run_next_bench.py", tooling / "stock_bench.py")
    for name in ("next_bench_memory.py", "generate_next_bench_corpus.py", "summarize_next_bench_metrics.py"):
        shutil.copyfile(args.tooling / name, tooling / name)
    shutil.copyfile(__file__, tooling / "run_next_bench.py")
    shutil.copyfile(host.__file__, tooling / "run_windows_matrix.py")
    args.tooling = tooling
    args.preflight = False
    for cell in cells:
        directory = args.out / f"{cell['number']:03}"
        directory.mkdir()
        status = await host.run_cell(args, cell, directory)
        print(f"{directory.name}: {status['status']}", flush=True)


if __name__ == "__main__":
    if "--endpoint" in sys.argv:
        raise SystemExit(driver())
    parser = argparse.ArgumentParser()
    for name in ("tooling", "router", "wheel", "corpus", "out", "historical", "fixture"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    asyncio.run(main(parser.parse_args()))
