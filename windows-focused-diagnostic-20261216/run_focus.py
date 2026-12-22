import argparse
import asyncio
import json
import sys
from pathlib import Path

import run_windows_matrix as host


async def main(args):
    args.preflight = False
    args.tooling = args.tooling.resolve()
    args.router = args.router.resolve()
    args.wheel = args.wheel.resolve()
    args.corpus = args.corpus.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    from run_next_bench import file_digest
    from importlib.metadata import version
    import platform
    import os
    cells = [
        {"number": 1, "size": 2097152, "load": "P0", "profile": "S", "shared": False, "repeat": 1},
        {"number": 2, "size": 2097152, "load": "RWP", "profile": "L", "shared": True, "repeat": 1},
    ]
    host.store(args.out / "manifest.json", {
        "scope": "diagnostic reduced window; not a release pass",
        "source_commit": args.commit, "started": host.now(),
        "platform": platform.platform(), "cpu": os.environ.get("PROCESSOR_IDENTIFIER"),
        "logical_cpus": os.cpu_count(), "python": platform.python_version(),
        "grpcio": version("grpcio"), "protobuf": version("protobuf"), "yami": version("yami"),
        "transport": "loopback_tcp", "router_sha256": file_digest(args.router),
        "wheel_sha256": file_digest(args.wheel),
        "corpus_manifest_sha256": file_digest(args.corpus / "manifest.json"),
        "seed": host.SEED, "warmup": 3, "count": 8, "preflight": False,
        "part_bytes": 2097152, "plan": cells,
        "gate": "existing relative delivery gate 9–32 ms; diagnostic only",
    })
    with (args.out / "status.jsonl").open("x", encoding="utf-8") as log:
        for cell in cells:
            directory = args.out / f"{cell['number']:03}-{cell['load']}-2MiB-shared"
            directory.mkdir()
            status = await host.run_cell(args, cell, directory)
            log.write(json.dumps(status) + "\n")
            log.flush()
            print(json.dumps(status), flush=True)
            if status["status"] != "ok":
                return 1
    return 0


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--module":
        host.module(sys.argv[2])
    else:
        parser = argparse.ArgumentParser()
        for name in ("tooling", "router", "wheel", "corpus", "out"):
            parser.add_argument("--" + name, type=Path, required=True)
        parser.add_argument("--commit", required=True)
        raise SystemExit(asyncio.run(main(parser.parse_args())))
