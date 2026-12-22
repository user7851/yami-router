"""Summarize unscored writer-probe traces. All displayed durations are milliseconds."""

import argparse
from collections import Counter
import json
from pathlib import Path
from statistics import median


def quantiles(durations):
    if not durations:
        return None
    durations.sort()
    p99 = durations[(99 * len(durations) + 99) // 100 - 1]
    return [round(value / 1e6, 2) for value in (median(durations), p99, durations[-1])]


def occupancy(writes, start, end):
    totals = Counter()
    for write in writes:
        elapsed = max(0, min(end, write["end_ns"]) - max(start, write["at_ns"]))
        totals[write["command"]] += elapsed
    totals["outside_write"] = end - start - sum(totals.values())
    return totals


def callback_occupancy(writes, start, end):
    totals = Counter()
    for row in writes:
        a, b = row["at_ns"], row["end_ns"]
        if a >= end or b <= start:
            continue
        if row["posted_ns"] is None:
            intervals = [("unmatched", a, b)]
        else:
            posted, ran, done = row["posted_ns"], row["callback_ns"], row["callback_end_ns"]
            intervals = [("before_post", a, posted), ("post_to_callback", posted, ran),
                         ("callback", ran, done), ("callback_end_to_return", done, b)]
        for label, low, high in intervals:
            totals[label] += max(0, min(end, high) - max(start, low))
    return {label: round(ns / 1e6, 2) for label, ns in totals.items()}


def decode_budget(decodes):
    assert all(row["at_ns"] <= row["worker_started_ns"] <= row["worker_finished_ns"]
               <= row["returned_ns"] for row in decodes)
    return {
        "count": len(decodes),
        "input_bytes": sum(row["input_bytes"] for row in decodes),
        "submit_to_worker": quantiles([row["worker_started_ns"] - row["at_ns"] for row in decodes]),
        "strict_decode": quantiles([row["worker_finished_ns"] - row["worker_started_ns"] for row in decodes]),
        "worker_to_resume": quantiles([row["returned_ns"] - row["worker_finished_ns"] for row in decodes]),
        "submit_to_resume": quantiles([row["returned_ns"] - row["at_ns"] for row in decodes]),
    }


def operation_budget(rows, start, end):
    operations = [row for row in rows if row["kind"] == "op"]
    first_error = min((row for row in operations if row["status"] != "ok"),
                      key=lambda row: row["at_ns"] + row["elapsed_ns"], default=None)
    result = {"statuses": {op: dict(Counter(row["status"] for row in operations if row["op"] == op))
                           for op in sorted({row["op"] for row in operations})}}
    for op in ("publish_ack", "publish_delivery"):
        result[f"{op}_elapsed_ms"] = quantiles([row["elapsed_ns"] for row in operations
                                               if row["op"] == op and row["status"] == "ok"])
    if first_error:
        result["first_error"] = {key: first_error[key] for key in ("op", "status", "seq", "at_ns", "elapsed_ns")
                                 if key in first_error}
        result["first_error"]["from_window_start_ms"] = round(
            (first_error["at_ns"] + first_error["elapsed_ns"] - start) / 1e6, 2)
        if first_error["op"].startswith("publish_"):
            seq = first_error["seq"]
            result["first_error"]["paired_status"] = next(
                (row["status"] for row in operations if row.get("seq") == seq and row["op"] != first_error["op"]),
                None,
            )
    for op in ("read", "write"):
        successful = [row for row in operations if row["op"] == op and row["status"] == "ok"]
        in_window = [row for row in successful if start <= row["at_ns"] + row["elapsed_ns"] < end]
        result[op] = {
            label: {"count": len(selected),
                    "request_frame_bytes": sum(sum(row["request_frame_bytes"]) for row in selected),
                    "result_frame_bytes": sum(sum(row["result_frame_bytes"]) for row in selected)}
            for label, selected in (("nominal_window", in_window), ("including_drain", successful))
        }
    return result


def analyze(directory):
    rows = [json.loads(line) for line in (directory / "writer.jsonl").read_text(encoding="utf-8").splitlines()]
    assert rows[0]["omitted"] == 0
    events = {}
    for row in rows[1:]:
        events.setdefault(row["event"], []).append(row)
    writes = sorted(events["write"], key=lambda row: row["at_ns"])
    assert all(a["end_ns"] <= b["at_ns"] for a, b in zip(writes, writes[1:]))
    assert all(row["at_ns"] <= row["posted_ns"] <= row["callback_ns"] <= row["callback_end_ns"]
               <= row["end_ns"] for row in writes if row["posted_ns"] is not None)
    published = {row["request_id"]: row for row in writes if row["command"] == "publish"}
    submitted = {row["seq"]: row for row in events["submitted"]}
    slots = {row["seq"]: row for row in events["slot"]}
    deliveries = {row["seq"]: row for row in events.get("delivery_observed", [])}
    successful = {row["seq"] for row in events.get("delivery_wait_finished", []) if row["status"] == "ok"}
    waiting = events.get("ack_wait_failed", []) + events.get("ack_observed", [])
    result = {"slots": len(slots), "peak_commands_at_write_return": max(row["queued"] for row in writes)}
    if rows[0].get("decode_arm"):
        result["decode_arm"] = rows[0]["decode_arm"]
        result["preparation_decode_input_bytes"] = [row["input_bytes"] for row in events.get("state_read_decode", [])
                                                    if row["at_ns"] < slots[0]["planned_ns"]]
        result["decode_input_size_counts"] = dict(Counter(row["input_bytes"]
                                                         for row in events.get("state_read_decode", [])))
    for sequence in (0, 1000):
        if sequence not in slots:
            continue
        start = slots[sequence]["planned_ns"]
        end = start + (10 if sequence == 0 else 30) * 10**9
        phase = {seq for seq in slots if (seq < 1000) == (sequence == 0)}
        writes_started = [row for row in published.values() if start <= row["at_ns"] < end]
        waits = [published[row["request_id"]]["at_ns"] - row["at_ns"] for seq, row in submitted.items()
                 if seq in phase and row["request_id"] in published]
        matched = [row for row in writes_started if row["posted_ns"] is not None]
        long = [row for row in writes_started if row["end_ns"] - row["at_ns"] >= 50_000_000]
        phase_result = {
            "submitted": sum(start <= row["at_ns"] < end for row in submitted.values()),
            "publish_writes_started": len(writes_started),
            "publish_writes_returned": sum(start <= row["end_ns"] < end for row in published.values()),
            "submit_to_write": quantiles(waits),
            "matched_callbacks": len(matched),
            "before_post": quantiles([row["posted_ns"] - row["at_ns"] for row in matched]),
            "post_to_callback": quantiles([row["callback_ns"] - row["posted_ns"] for row in matched]),
            "callback_end_to_return": quantiles([row["end_ns"] - row["callback_end_ns"] for row in matched]),
            "long_publish_writes": len(long),
            "long_publish_writes_before_post_majority": sum(row["posted_ns"] is not None and
                row["posted_ns"] - row["at_ns"] > (row["end_ns"] - row["at_ns"]) / 2 for row in long),
            "write_occupancy_ms": {kind: round(ns / 1e6, 2) for kind, ns in occupancy(writes, start, end).items() if ns},
            "callback_occupancy_ms": callback_occupancy(writes, start, end),
        }
        phase_result["publish_submitted_and_returned_per_second"] = [
            [sum(low <= row["at_ns"] < low + 10**9 for row in submitted.values()),
             sum(low <= row["end_ns"] < low + 10**9 for row in published.values())]
            for low in range(start, end, 10**9)
        ]
        after_timeout = [row for row in waiting if row["seq"] in phase and row["status"] == "timeout" and
                         row["request_id"] in published and published[row["request_id"]]["at_ns"] > row["at_ns"]]
        phase_result["write_began_after_reported_ack_timeout"] = len(after_timeout)
        phase_result["ack_statuses"] = dict(Counter(row["status"] for row in waiting if row["seq"] in phase))
        phase_result["delivery_statuses"] = dict(Counter(row["status"] for row in events.get("delivery_wait_finished", [])
                                                        if row["seq"] in phase))
        phase_result["not_submitted"] = dict(Counter(row["reason"] for row in events.get("not_submitted", [])
                                                    if row["seq"] in phase))
        if after_timeout:
            worst = max(after_timeout, key=lambda row: published[row["request_id"]]["at_ns"] - submitted[row["seq"]]["at_ns"])
            enqueue = submitted[worst["seq"]]
            write = published[worst["request_id"]]
            wait = occupancy(writes, enqueue["at_ns"], write["at_ns"])
            phase_result["worst_expired_ack"] = {
                "seq": worst["seq"], "request_id": worst["request_id"],
                "wait_ms": round((write["at_ns"] - enqueue["at_ns"]) / 1e6, 2),
                "own_write_ms": round((write["end_ns"] - write["at_ns"]) / 1e6, 2),
                "prior_occupancy_ms": {kind: round(ns / 1e6, 2) for kind, ns in wait.items() if ns},
                "prior_callback_occupancy_ms": callback_occupancy(writes, enqueue["at_ns"], write["at_ns"]),
            }
        tail = sorted(phase & successful & deliveries.keys(),
                      key=lambda seq: deliveries[seq]["at_ns"] - slots[seq]["planned_ns"], reverse=True)[:30]
        splits = {}
        for seq in tail:
            enqueue = submitted[seq]
            write = published.get(enqueue["request_id"])
            if write is None:
                continue
            assert enqueue["at_ns"] <= write["at_ns"] <= deliveries[seq]["at_ns"]
            parts = occupancy(writes, enqueue["at_ns"], write["at_ns"])
            parts.update(slot_to_submit=enqueue["at_ns"] - slots[seq]["planned_ns"],
                         submit_to_write=write["at_ns"] - enqueue["at_ns"],
                         write_to_delivery=deliveries[seq]["at_ns"] - write["at_ns"])
            for key, value in parts.items():
                splits.setdefault(key, []).append(value)
        phase_result["slow30_delivery_ms"] = {key: quantiles(values) for key, values in splits.items()}
        phase_result["slow30_matched"] = len(splits.get("submit_to_write", []))
        if "decode_arm" in result:
            path = directory / ("setup.jsonl" if sequence == 0 else "metrics.jsonl")
            metric_rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
            if sequence == 0:
                metric_rows = [row for row in metric_rows if row.get("phase") == "warmup"]
            phase_result["operations"] = operation_budget(metric_rows, start, end)
            phase_result["state_read_decode_ms"] = decode_budget([
                row for row in events.get("state_read_decode", []) if start <= row["at_ns"] < end
            ])
            phase_result["slot_start_ns"] = start
            initial_end = start + 10**10
            initial_rows = [row for row in metric_rows if row["kind"] == "op"
                            and start <= row["at_ns"] + row["elapsed_ns"] < initial_end]
            phase_result["first_10s"] = {
                "operations": operation_budget(initial_rows, start, initial_end),
                "publish_writes_returned": sum(start <= row["end_ns"] < initial_end for row in published.values()),
                "callback_occupancy_ms": callback_occupancy(writes, start, initial_end),
            }
            failure = phase_result["operations"].get("first_error")
            if failure and failure["op"].startswith("publish_"):
                cutoff = min(end, failure["at_ns"] + failure["elapsed_ns"])
                phase_result["callback_occupancy_until_first_error_ms"] = callback_occupancy(writes, start, cutoff)
        result["warmup" if sequence == 0 else "measured"] = phase_result
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    directories = sorted(trace.parent for trace in args.evidence.glob("*/writer.jsonl") if trace.stat().st_size)
    if not directories:
        parser.error("no writer traces")
    print(json.dumps({directory.name: analyze(directory) for directory in directories}, indent=2))
