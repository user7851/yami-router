"""Read-only RSS diagnostics, separate from the RouterLink migration gate."""

import argparse
from collections import defaultdict
from contextlib import contextmanager
import json
from pathlib import Path
from statistics import median
import sys
from time import perf_counter_ns


MIB = 1024**2
ROLLUP_FIELDS = ("Rss", "Pss", "Pss_Anon", "Anonymous", "Private_Dirty", "Swap")


def json_lines(path):
    with path.open(encoding="utf-8") as stream:
        yield from map(json.loads, stream)


def matrix_rows(matrix):
    for cell in json_lines(matrix / "status.jsonl"):
        if cell["profile"] != "L" and cell["load"] != "P0":
            continue
        number = cell["number"]
        directory, = matrix.glob(f"{number:03}-*")
        raw = directory / "metrics.jsonl"
        result = {key: cell[key] for key in ("number", "size", "load", "profile", "shared", "status")}
        if not raw.is_file():
            yield result
            continue
        samples = []
        measured_start = None
        last_state_end = None
        for row in json_lines(raw):
            if row["kind"] == "mem" and row["role"] == "router":
                samples.append(row)
            if row["kind"] == "op" and row["op"] == "publish_ack":
                measured_start = row["at_ns"] if measured_start is None else min(measured_start, row["at_ns"])
            if row["kind"] == "op" and row["op"] in ("read", "write"):
                last_state_end = max(last_state_end or 0, row["at_ns"] + row["elapsed_ns"])
        idle, = (row for row in samples if row["phase"] == "idle")
        drain, = (row for row in samples if row["phase"] == "drain")
        peak = max((row for row in samples if row["phase"] != "idle"), key=lambda row: row["rss_bytes"])
        result.update(
            idle=idle["rss_bytes"], peak=peak["rss_bytes"], drain=drain["rss_bytes"],
            peak_delta=peak["rss_bytes"] - idle["rss_bytes"],
            drain_delta=drain["rss_bytes"] - idle["rss_bytes"],
            peak_to_drain=peak["rss_bytes"] - drain["rss_bytes"],
            peak_before_first_measured_slot=peak["at_ns"] < measured_start if measured_start is not None else None,
            drain_since_last_state_end_ns=drain["at_ns"] - last_state_end if last_state_end is not None else None,
        )
        yield result


def distribution(values):
    return [round(value / MIB, 2) for value in (min(values), median(values), max(values))]


def review(matrix):
    groups = defaultdict(list)
    for row in matrix_rows(matrix):
        mode = "shared" if row["shared"] else "separate"
        groups[f"{row['load']}/{row['profile']}", "all"].append(row)
        if row["load"] == "RWP":
            groups["RWP/L", mode].append(row)
            groups["RWP/L", row["status"]].append(row)
    report = {}
    for (load, subset), rows in sorted(groups.items()):
        observed = [row for row in rows if "peak" in row]
        report[f"{load}:{subset}"] = {
            "n": len(observed),
            "missing": [row["number"] for row in rows if "peak" not in row],
            "mib_min_median_max": {
                key: distribution([row[key] for row in observed])
                for key in ("idle", "peak", "drain", "peak_delta", "drain_delta", "peak_to_drain")
            } if observed else {},
        }
    return report


@contextmanager
def open_rollup(pid):
    """Keep one proc entry across phase boundaries; exit/reuse fails closed."""
    if sys.platform != "linux" or pid <= 0:
        raise ValueError("smaps_rollup requires Linux and a positive router PID")
    with Path(f"/proc/{pid}/smaps_rollup").open(encoding="ascii") as stream:
        def sample(phase):
            start = perf_counter_ns()
            stream.seek(0)
            fields = {}
            for line in stream:
                key, _, value = line.partition(":")
                if key in ROLLUP_FIELDS:
                    number, unit = value.split()
                    if unit != "kB":
                        raise ValueError("unexpected smaps_rollup unit")
                    fields[key] = int(number) * 1024
            if not {"Rss", "Anonymous", "Private_Dirty"} <= fields.keys():
                raise OSError("router smaps_rollup no longer available")
            return dict(phase=phase, pid=pid, at_ns=start, duration_ns=perf_counter_ns() - start,
                        bytes=fields)

        yield sample


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--matrix", type=Path, help="existing Linux matrix directory")
    source.add_argument("--pid", type=int, help="Linux router PID; sample named phases from stdin")
    parser.add_argument("--cells", action="store_true", help="emit per-cell records for offline review")
    args = parser.parse_args()
    if args.matrix:
        result = list(matrix_rows(args.matrix)) if args.cells else review(args.matrix)
        print(json.dumps(result, indent=2))
    else:
        if args.cells:
            parser.error("--cells requires --matrix")
        with open_rollup(args.pid) as sample:
            for line in sys.stdin:
                phase = line.strip()
                if phase not in {"seeded_idle", "driver_drain", "peers_closed", "quiet_1s", "quiet_10s", "quiet_30s"}:
                    parser.error("unexpected phase label")
                print(json.dumps(sample(phase)), flush=True)


if __name__ == "__main__":
    main()
