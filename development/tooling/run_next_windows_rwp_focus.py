"""Run the focused Windows RWP check using the historical matrix host unchanged."""

import argparse
import asyncio
import json
from pathlib import Path
import shutil
import sys
import tempfile
from time import perf_counter_ns

import run_windows_matrix as host


def read_jsonl(path):
    if path.exists():
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    return []


def localize_driver():
    # Loaded only in the opt-in driver process; the installed wheel stays intact.
    import focus_stock_bench as bench

    diagnostic = bench.PublicationDiagnostic()
    peer_type = bench.client_next.Peer
    enter, correlate = peer_type.__aenter__, peer_type._correlate
    publisher = bench.os.environ["YAMI_BENCH_PUBLISHER_PARTICIPANT"]

    class PublisherStream:
        def __init__(self, peer):
            self.peer = peer
            self.stream = peer._stream

        def __getattr__(self, name):
            return getattr(self.stream, name)

        async def write(self, data):
            frame = bench.wire.ClientFrame.FromString(data)
            request_id = frame.request_id
            sampled = request_id % 16 == 0 and frame.HasField("publish")
            if sampled:
                diagnostic.record("publisher_write_start", perf_counter_ns(), request_id=request_id,
                                  queued=len(self.peer._commands))
            result = await self.stream.write(data)
            if sampled:
                diagnostic.record("publisher_write_done", perf_counter_ns(), request_id=request_id,
                                  queued=len(self.peer._commands))
            return result

    async def traced_enter(peer):
        result = await enter(peer)
        if peer._participant == publisher:
            peer._stream = PublisherStream(peer)
        return result

    def traced_correlate(peer, frame):
        if peer._participant == publisher and frame.request_id % 16 == 0 and frame.HasField("publish_ack"):
            diagnostic.record("publisher_ack_reader", perf_counter_ns(), request_id=frame.request_id)
        return correlate(peer, frame)

    peer_type.__aenter__ = traced_enter
    peer_type._correlate = traced_correlate
    bench.PublicationDiagnostic = lambda: diagnostic
    output = sys.argv.index("--output")
    trace = Path(sys.argv[output + 1]).with_name("publication-diagnostic.jsonl")
    sys.argv[output:output + 2] = ["--diagnostic-output", str(trace)]
    setup = sys.argv.index("--setup-output")
    del sys.argv[setup:setup + 2]
    return bench.main()


async def main(args):
    sys.path.insert(0, str(args.tooling))
    from run_next_bench import file_digest
    from summarize_next_bench_metrics import operation_report, summarize
    from yami import client_next

    assert Path(client_next.__file__).resolve().is_relative_to(sys.prefix)
    historical = json.loads(args.historical.read_text(encoding="utf-8"))
    plan = {cell["number"]: cell for cell in host.schedule()}
    for number in (22, 74, 104, 131):
        assert plan[number] == next(cell for cell in historical["plan"] if cell["number"] == number)
    cells = ([plan[74]] if args.localize_separate_74 else [
        plan[22], plan[74], plan[74] | {"shared": True},
        plan[104], plan[131], plan[131] | {"shared": True},
    ])
    fixture = {"wheel_sha256": file_digest(args.wheel),
               "corpus_manifest_sha256": file_digest(args.corpus / "manifest.json"),
               "python": host.platform.python_version(), "grpcio": host.version("grpcio"),
               "protobuf": host.version("protobuf"), "yami": host.version("yami")}
    prior = json.loads(args.fixture.read_text(encoding="utf-8"))
    assert all(prior[key] == value for key, value in fixture.items())
    host.store(args.out / "manifest.json", fixture | {
        "source_commit": args.commit, "router_sha256": file_digest(args.router),
        "matrix_runner_sha256": file_digest(Path(host.__file__)), "platform": host.platform.platform(),
        "logical_cpus": host.os.cpu_count(), "plan": cells, "thresholds": historical["thresholds"],
        "scope": "separate 74 localization" if args.localize_separate_74 else "focused repeat-1 check",
        "preflight": False, "seed": host.SEED,
        "started": host.now(),
    })
    args.preflight = False
    if args.localize_separate_74:
        directory = args.out / "074-separate-diagnostic"
        directory.mkdir()
        with tempfile.TemporaryDirectory() as temporary:
            tooling = Path(temporary) / "tooling"
            tooling.mkdir()
            shutil.copyfile(args.tooling / "run_next_bench.py", tooling / "focus_stock_bench.py")
            for name in ("next_bench_memory.py", "generate_next_bench_corpus.py", "summarize_next_bench_metrics.py"):
                shutil.copyfile(args.tooling / name, tooling / name)
            shutil.copyfile(__file__, tooling / "run_next_bench.py")
            shutil.copyfile(host.__file__, tooling / "run_windows_matrix.py")
            args.tooling = tooling
            status = await host.run_cell(args, cells[0], directory)
        print(f"{directory.name}: {status['status']}", flush=True)
        return

    def collect(cell, attempt, directory, status, p0):
        metrics = directory / "metrics.jsonl"
        setup = read_jsonl(directory / "setup.jsonl")
        measured = read_jsonl(metrics)
        first = {}
        for phase, rows in (("warmup", setup), ("measured", measured)):
            failures = [row for row in rows if row["kind"] == "op" and row["status"] != "ok"
                        and row.get("phase", "measured") == phase]
            if failures:
                row = min(failures, key=lambda row: row["at_ns"] + row["elapsed_ns"])
                first[phase] = {key: row[key] for key in ("op", "seq", "status", "at_ns", "elapsed_ns") if key in row}
        warmup = operation_report([row for row in setup if row.get("phase") == "warmup" and row["kind"] == "op"], None, True)
        result = {**cell, "attempt": attempt, "status": status, "first_error": first, "warmup": warmup,
                  "warmup_unmatched": next((row["unmatched_deliveries"] for row in setup
                                            if row["kind"] == "setup" and row.get("phase") == "warmup"), None)}
        if measured:
            assert measured[0]["warmup"] == 1000 and measured[0]["count"] == 3000
            report = summarize(metrics.read_text(encoding="utf-8").splitlines())["cells"][0]["repeats"][0]
            result["measured"] = report
            result["measured_unmatched"] = measured[0].get("unmatched_deliveries")
            delivery = report["operations"].get("publish_delivery", {}).get("latency_ns", {}).get("elapsed", {}).get("p99")
            if p0 is not None and delivery is not None:
                limit = max(2 * p0, p0 + 5_000_000)
                result["paired_p0"] = {"p99_ns": p0, "limit_ns": limit, "within_limit": delivery <= limit}
        return result

    p0_by_size = {}
    with (args.out / "focused.jsonl").open("x", encoding="utf-8", buffering=1) as output:
        for cell in cells:
            topology = "shared" if cell["shared"] else "separate"
            for attempt in (1, 2):
                directory = args.out / f"{cell['number']:03}-{topology}-attempt{attempt}"
                directory.mkdir()
                status = await host.run_cell(args, cell, directory)
                result = collect(cell, attempt, directory, status, p0_by_size.get(cell["size"]))
                output.write(json.dumps(result) + "\n")
                host.os.fsync(output.fileno())
                print(f"{directory.name}: {status['status']}; first_error={result['first_error']}; "
                      f"paired_p0={result.get('paired_p0')}", flush=True)
                if status["status"] == "ok" and cell["load"] == "P0":
                    p0_by_size[cell["size"]] = result["measured"]["operations"]["publish_delivery"]["latency_ns"]["elapsed"]["p99"]
                memory = result.get("measured", {}).get("memory", {}).get("router", {})
                too_large = cell["load"] == "RWP" and (memory.get("peak_over_idle_bytes") or 0) > historical["thresholds"]["router_L_RWP_sampled_growth_bytes"]
                if status["status"] == "ok" and result.get("paired_p0", {}).get("within_limit", True) and not too_large:
                    break


if __name__ == "__main__":
    if "--endpoint" in sys.argv:
        raise SystemExit(localize_driver())
    parser = argparse.ArgumentParser()
    for name in ("tooling", "router", "wheel", "corpus", "out", "historical", "fixture"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--localize-separate-74", action="store_true")
    asyncio.run(main(parser.parse_args()))
