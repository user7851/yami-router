#!/usr/bin/env python3
"""Run a bounded model rehearsal for the existing C-06 no-replay fixture.

This validates fixture-level rollback rules, not Router/public API behavior.
"""

import argparse
import json
from pathlib import Path


HERE = Path(__file__).resolve().parent
DEFAULT_OUTPUT = HERE / "rollback-rehearsal-output"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=DEFAULT_OUTPUT)
    args = parser.parse_args()

    fixtures = json.loads((HERE / "outcome-semantics.json").read_text(encoding="utf-8"))
    case = next(x for x in fixtures if x["name"] == "disconnect_after_dispatch_has_no_replay")
    if case.get("semantic_case") != "C-06":
        raise SystemExit("expected existing C-06 fixture")

    counters = {"legacy": 0, "next": 0}
    ledger = []

    def dispatch(path, request_id):
        counters[path] += 1
        ledger.append({"path": path, "request_id": request_id, "ordinal": counters[path]})

    events = []
    request_id = "call-1"
    # A barrier is represented by the explicit ordered release event: target
    # execution is complete before disconnect is allowed to occur.
    dispatch("next", request_id)
    events.append({"event": "target-side-effect-before-barrier-release", "request_id": request_id})
    events.append({"event": "disconnect-before-terminal", "request_id": request_id})
    events.append({"event": "reconnect-new-generation", "generation": "fixture-generation-2"})
    outcome = {"outcome": case["outcome"], "execution": case["execution"]}
    events.append({"event": "observe-retained-outcome", "request_id": request_id, **outcome})
    # Explicit test input representing rollback boundary; not a product selector.
    selected_path = "legacy"
    dispatch(selected_path, "new-after-boundary")
    events.append({"event": "new-request-after-explicit-boundary", "path": selected_path})

    old_count = sum(item["request_id"] == request_id for item in ledger)
    new_count = sum(item["request_id"] == "new-after-boundary" for item in ledger)
    observed = {
        "scope": "fixture-level deterministic reference model; not public API evidence",
        "fixture": case["name"],
        "semantic_case": case["semantic_case"],
        "expected": case["expected"],
        "observed": {
            "dispatch_count_for_call_id": old_count,
            "terminal_count": 0,
            "replayed_on_reconnect": old_count != 1,
            **outcome,
            "new_request_path": selected_path,
            "new_request_dispatch_count": new_count,
            "counters": counters,
        },
        "dispatch_ledger": ledger,
        "events": events,
        "parity_claimed": False,
        "production_selector_used": False,
    }
    expected = case["expected"]
    checks = [
        observed["observed"][key] == expected[key]
        for key in ("dispatch_count_for_call_id", "terminal_count", "replayed_on_reconnect", "outcome", "execution")
    ]
    checks += [old_count == 1, new_count == 1, counters == {"legacy": 1, "next": 1}]
    observed["result"] = "PASS" if all(checks) else "FAIL"
    args.output_dir.mkdir(parents=True, exist_ok=True)
    raw = args.output_dir / "rollback-rehearsal.json"
    log = args.output_dir / "rollback-rehearsal.log"
    raw.write_text(json.dumps(observed, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    lines = ["Bounded E5 fixture-level rollback rehearsal", f"Fixture: {case['name']} ({case['semantic_case']})"]
    lines.extend(f"{event['event']}: {json.dumps(event, sort_keys=True)}" for event in events)
    lines.extend([f"Dispatch ledger: {json.dumps(ledger, sort_keys=True)}", f"Counters: {json.dumps(counters, sort_keys=True)}", f"Result: {observed['result']}", "Parity: NOT CLAIMED; production selector: NOT USED"])
    log.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(log.read_text(encoding="utf-8"), end="")
    print(f"Raw JSON: {raw}")
    if not all(checks):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
