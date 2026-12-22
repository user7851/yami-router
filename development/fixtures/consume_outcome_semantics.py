#!/usr/bin/env python3
"""Dependency-free consumer for the six outcome fixtures and C-06 observations.

An adapter may pass its observed C-06 result as JSON on stdin. This module does
not drive a Router, connection, or reconnect sequence.
"""
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEMANTIC_CASES = {
    "deadline_before_dispatch": ("failed", "deadline", "not_started", False, False),
    "transport_loss_after_possible_dispatch": ("unknown", "transport_lost", "possibly_started", True, False),
    "target_terminal_error": ("failed", "module_error", "completed", False, False),
    "confirmed_cancellation_after_dispatch": ("cancelled", "deadline", "possibly_started", False, False),
    "unknown_outcome_never_retries_automatically": ("unknown", "deadline", "possibly_started", True, False),
    "disconnect_after_dispatch_has_no_replay": ("unknown", "transport_lost", "possibly_started", True, False),
}
C06_EXPECTED_KEYS = {"dispatch_count_for_call_id", "terminal_count", "replayed_on_reconnect", "outcome", "execution"}


def validate(fixtures, observed=None):
    """Raise ValueError on invalid fixtures/observations; return validated count."""
    if not isinstance(fixtures, list):
        raise ValueError("fixture must be an array")
    by_name = {}
    for case in fixtures:
        if not isinstance(case, dict) or not isinstance(case.get("name"), str):
            raise ValueError("each case must be an object with a string name")
        name = case["name"]
        if name in by_name:
            raise ValueError(f"duplicate case name: {name}")
        by_name[name] = case
    if set(by_name) != set(SEMANTIC_CASES):
        raise ValueError("fixture must contain exactly the six semantic cases")
    for name, expected in SEMANTIC_CASES.items():
        case = by_name[name]
        actual = tuple(case.get(k) for k in ("outcome", "cause", "execution", "retry_hint", "automatic_retry"))
        if actual != expected:
            raise ValueError(f"{name}: semantic tuple mismatch")
    c06 = by_name["disconnect_after_dispatch_has_no_replay"]
    wanted = {"dispatch_count_for_call_id": 1, "terminal_count": 0, "replayed_on_reconnect": False,
              "outcome": "unknown", "execution": "possibly_started"}
    if c06.get("semantic_case") != "C-06" or c06.get("expected") != wanted:
        raise ValueError("C-06 fixture expected result shape mismatch")
    if observed is not None:
        if not isinstance(observed, dict) or set(observed) != C06_EXPECTED_KEYS or observed != wanted:
            raise ValueError("observed C-06 result does not match the expected result shape")
    return len(fixtures)


def main():
    fixtures = json.loads((HERE / "outcome-semantics.json").read_text(encoding="utf-8"))
    observed = json.load(sys.stdin) if not sys.stdin.isatty() else None
    count = validate(fixtures, observed)
    suffix = "; C-06 observation matched" if observed is not None else "; no C-06 observation supplied"
    print(f"PASS: {count} semantic fixtures validated{suffix} (not production transport-tested)")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, json.JSONDecodeError) as exc:
        raise SystemExit(f"FAIL: {exc}")
