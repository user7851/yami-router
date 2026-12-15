"""Opt-in Linux phase wrapper for the archived f00e4d0 benchmark driver."""

import argparse
import asyncio
from contextlib import contextmanager
from hashlib import sha256
import importlib.util
import json
from pathlib import Path
import sys

from inspect_next_linux_rss import open_rollup


ARCHIVED_DRIVER_SHA256 = "4930e60f804efc7e90d8aa61c3ee5ee97c3c78cde99729c7dcb7e03edf41b0ae"


def load_driver(path):
    spec = importlib.util.spec_from_file_location("next_rss_archived_driver", path)
    driver = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = driver
    sys.path.insert(0, str(path.parent))
    spec.loader.exec_module(driver)
    return driver


def attach_phase_samples(driver, output_path):
    original_benchmark = driver.benchmark
    original_memory_samples = driver.memory_samples

    async def benchmark(args, corpus, run, **kwargs):
        with output_path.open("x", encoding="utf-8", buffering=1) as output:
            with open_rollup(args.router_pid) as sample:
                def record(phase):
                    output.write(json.dumps(sample(phase)) + "\n")

                @contextmanager
                def memory_samples(pid, rows):
                    record("seeded_idle")
                    try:
                        with original_memory_samples(pid, rows):
                            yield
                    except Exception:
                        record("driver_window_failed")
                        raise
                    record("driver_drain")

                driver.memory_samples = memory_samples
                try:
                    result = await original_benchmark(args, corpus, run, **kwargs)
                except Exception:
                    record("client_benchmark_failed")
                    raise
                finally:
                    driver.memory_samples = original_memory_samples
                # Client channels have closed; remote worker completion is not implied.
                loop = asyncio.get_running_loop()
                start = loop.time()
                record("client_scope_exited")
                for delay in (1, 10, 30):
                    await asyncio.sleep(max(0, start + delay - loop.time()))
                    record(f"after_client_exit_{delay}s")
                return result

    driver.benchmark = benchmark


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archived-driver", required=True, type=Path)
    parser.add_argument("--rss-phase-output", required=True, type=Path)
    options, passthrough = parser.parse_known_args()
    if sys.platform != "linux":
        parser.error("phase wrapper requires Linux")
    if options.rss_phase_output.exists():
        parser.error("phase output must not exist")
    path = options.archived_driver.resolve()
    if sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest() != ARCHIVED_DRIVER_SHA256:
        parser.error("expected the unmodified f00e4d0 driver")
    driver = load_driver(path)
    sys.argv = [str(path), *passthrough]
    attach_phase_samples(driver, options.rss_phase_output)
    return driver.main()


if __name__ == "__main__":
    sys.exit(main())
