from __future__ import annotations

import json

from modular_agent import cli
from modular_agent.protocol import Block, Event


def test_cli_prints_block_then_finished_json(monkeypatch, capsys):
    class FakeRouter:
        def __init__(self, config):
            pass
        def run(self, request):
            yield Event("block", block=Block("answer", "hello", {}))
            yield Event("finished", status="completed", metadata={"run_id": "r"})

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    assert cli.main(["hello", "--json"]) == 0
    rows = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [row["event"] for row in rows] == ["block", "finished"]
    assert rows[-1]["status"] == "completed"
