#!/usr/bin/env python3
"""Summarize RouterLink Next benchmark JSONL as JSON, without running a benchmark."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import sys


CELL_FIELDS = ("os", "profile", "load", "part_bytes", "variant")
OUTCOMES = (
    "ok", "not_sent", "rejected", "timeout", "disconnect", "lost", "duplicate", "bad_payload",
)
OPS = ("read", "write", "publish_ack", "publish_delivery")
TIMEOUT_NS = 10_000_000_000
OP_OFFSETS = {
    "read": ("first_ns", "last_part_ns"),
    "publish_delivery": ("send_ns",),
    "publish_ack": ("send_ns",),
}
OFFSET_SERIES = {"first_ns": "first", "last_part_ns": "last_part", "send_ns": "slot_to_send"}


def text(row, name):
    value = row.get(name)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{name} must be a nonempty string")
    return value


def integer(row, name, minimum=0):
    value = row.get(name)
    if type(value) is not int or value < minimum:
        raise ValueError(f"{name} must be an integer >= {minimum}")
    return value


def validate_operation(row):
    op = row.get("op")
    status = row.get("status")
    if op not in OPS or status not in OUTCOMES:
        raise ValueError("unknown op or status")
    if status in ("ok", "timeout") or "elapsed_ns" in row:
        minimum = TIMEOUT_NS if status == "timeout" else 0
        integer(row, "elapsed_ns", minimum)

    present = []
    for field in OFFSET_SERIES:
        if field in row:
            if status != "ok" or field not in OP_OFFSETS.get(op, ()):
                raise ValueError(f"{field} does not apply to this operation")
            present.append(integer(row, field))
    ordered = present + [row["elapsed_ns"]] if present else []
    if ordered != sorted(ordered):
        raise ValueError("operation offsets must be in chronological order")
    for field in ("parts", "wire_bytes"):
        if field in row:
            integer(row, field)
    if "frame_bytes" in row:
        frames = row["frame_bytes"]
        if not isinstance(frames, list) or any(type(size) is not int or size < 0 for size in frames):
            raise ValueError("frame_bytes must be a list of nonnegative integers")


def duration_stats(values, percentiles):
    ordered = sorted(values)
    n = len(ordered)
    stats = {"n": n, "max": ordered[-1] if n else None}
    if percentiles:
        for p in (50, 95, 99):
            stats[f"p{p}"] = ordered[(p * n + 99) // 100 - 1] if n else None
    return stats


def operation_report(rows, window_ns, percentiles):
    by_op = defaultdict(list)
    for row in rows:
        by_op[row["op"]].append(row)

    report = {}
    for op, operations in sorted(by_op.items()):
        counts = Counter(row["status"] for row in operations)
        latencies = {"elapsed": []}
        timeouts = []
        for row in operations:
            if row["status"] == "timeout":
                timeouts.append(row["elapsed_ns"])
            if row["status"] != "ok":
                continue
            latencies["elapsed"].append(row["elapsed_ns"])
            for field, series in OFFSET_SERIES.items():
                if field in row:
                    latencies.setdefault(series, []).append(row[field])
            if "send_ns" in row:
                latencies.setdefault("send_to_end", []).append(row["elapsed_ns"] - row["send_ns"])
        latency_report = {
            name: duration_stats(values, percentiles) for name, values in latencies.items()
        }
        if percentiles and op == "read":
            for stats in latency_report.values():
                stats["p99_under_100"] = stats["n"] < 100
        report[op] = {
            "total": len(operations),
            "counts": {status: counts[status] for status in OUTCOMES},
            "errors": len(operations) - counts["ok"],
            "successful_per_s": (
                counts["ok"] * 1_000_000_000 / window_ns if window_ns else None
            ),
            "latency_ns": latency_report,
            "timeout_ns": {"min": min(timeouts, default=None), "max": max(timeouts, default=None)},
        }
    return report


def memory_report(rows):
    by_role = defaultdict(list)
    for row in rows:
        by_role[row["role"]].append(row)

    report = {}
    for role, samples in sorted(by_role.items()):
        phases = {
            row["phase"]: row["rss_bytes"] for row in samples if row["phase"] != "sample"
        }
        baseline = phases.get("idle")
        drain = phases.get("drain")
        peak = max(
            (row["rss_bytes"] for row in samples if row["phase"] != "idle"), default=None
        )
        hwm = max((row["hwm_bytes"] for row in samples if "hwm_bytes" in row), default=None)
        report[role] = {
            "sample_count": len(samples) - len(phases),
            "idle_bytes": baseline,
            "sampled_peak_bytes": peak,
            "peak_over_idle_bytes": (
                max(0, peak - baseline) if peak is not None and baseline is not None else None
            ),
            "drain_bytes": drain,
            "drain_over_idle_bytes": drain - baseline if None not in (drain, baseline) else None,
            "lifetime_hwm_bytes": hwm,
        }
    return report


def summarize(lines):
    cells = defaultdict(dict)
    for number, line in enumerate(lines, 1):
        try:
            row = json.loads(line)
            if not isinstance(row, dict):
                raise ValueError("expected a JSON object")
            cell = (
                text(row, "os"), text(row, "profile"), text(row, "load"),
                integer(row, "part_bytes", 1), text(row, "variant"),
            )
            repeat = integer(row, "repeat", 1)
            run = cells[cell].setdefault(repeat, {"ops": [], "mem": [], "endpoints": set()})
            kind = row.get("kind")
            if kind == "run":
                if "window_ns" in run:
                    raise ValueError("duplicate run row")
                run["window_ns"] = integer(row, "window_ns", 1) if "window_ns" in row else None
            elif kind == "op":
                validate_operation(row)
                run["ops"].append(row)
            elif kind == "mem":
                role = row.get("role")
                phase = row.get("phase")
                if role not in ("router", "client") or phase not in ("idle", "sample", "drain"):
                    raise ValueError("unknown memory role or phase")
                rss = integer(row, "rss_bytes")
                integer(row, "at_ns")
                if "hwm_bytes" in row:
                    integer(row, "hwm_bytes", rss)
                if phase != "sample":
                    endpoint = (role, phase)
                    if endpoint in run["endpoints"]:
                        raise ValueError("duplicate idle/drain memory row for role")
                    run["endpoints"].add(endpoint)
                run["mem"].append(row)
            else:
                raise ValueError("kind must be run, op or mem")
        except ValueError as error:
            raise ValueError(f"line {number}: {error}") from error

    report = []
    for cell, runs in sorted(cells.items()):
        identity = dict(zip(CELL_FIELDS, cell))
        percentiles = identity["load"] not in ("F", "boundary")
        repeats = []
        pooled_ops = []
        windows = []
        for repeat, run in sorted(runs.items()):
            if "window_ns" not in run:
                raise ValueError(f"missing run row for {identity}, repeat {repeat}")
            window = run["window_ns"]
            windows.append(window)
            pooled_ops.extend(run["ops"])
            repeats.append({
                "repeat": repeat,
                "window_ns": window,
                "operations": operation_report(run["ops"], window, percentiles),
                "memory": memory_report(run["mem"]),
            })
        total_window = None if None in windows else sum(windows)
        report.append({
            **identity,
            "repeats": repeats,
            "pooled": {
                "window_ns": total_window,
                "operations": operation_report(pooled_ops, total_window, percentiles),
            },
        })
    return {"cells": report}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path, help="UTF-8 JSONL file")
    args = parser.parse_args()
    try:
        with args.input.open(encoding="utf-8") as stream:
            report = summarize(stream)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
    json.dump(report, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
