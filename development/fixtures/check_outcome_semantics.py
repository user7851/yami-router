#!/usr/bin/env python3
"""Validate outcome-semantics fixtures and their C-06 no-replay contract."""

import json
from pathlib import Path

from jsonschema import Draft202012Validator

HERE = Path(__file__).resolve().parent
fixture = json.loads((HERE / "outcome-semantics.json").read_text(encoding="utf-8"))
schema = json.loads((HERE / "outcome-semantics.schema.json").read_text(encoding="utf-8"))
Draft202012Validator.check_schema(schema)
errors = sorted(Draft202012Validator(schema).iter_errors(fixture), key=lambda e: list(map(str, e.path)))
if errors:
    raise SystemExit("\n".join(f"{list(error.path)}: {error.message}" for error in errors))
names = [case["name"] for case in fixture]
if len(names) != len(set(names)):
    raise SystemExit("fixture names must be unique")
case = next((item for item in fixture if item["name"] == "disconnect_after_dispatch_has_no_replay"), None)
if case is None or case.get("semantic_case") != "C-06":
    raise SystemExit("missing C-06 disconnect/no-replay case")
if case["expected"] != {
    "dispatch_count_for_call_id": 1,
    "terminal_count": 0,
    "replayed_on_reconnect": False,
    "outcome": "unknown",
    "execution": "possibly_started",
}:
    raise SystemExit("C-06 expected observations changed")
print(f"PASS: {len(fixture)} outcome fixtures valid; C-06 semantics asserted (not transport-tested)")
