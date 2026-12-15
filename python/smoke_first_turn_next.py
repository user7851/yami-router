"""Run the published Next minimal and full profiles through the installed Next CLI."""

import json
import sys

from smoke_first_turn import Demo, EXAMPLES, launch_demo, smoke as check_profiles
from smoke_next_common import next_cli_command, run_smoke


class NextDemo(Demo):
    def is_ready(self, row):
        if not super().is_ready(row):
            return False
        assert row["sender"] == "model", row
        self.cli_generation = row["value"]["cli_generation"]
        assert str(int(self.cli_generation)) == self.cli_generation and int(self.cli_generation) > 0, row
        return True

    def is_active(self, row, participant):
        return row.get("participant") == participant and row.get("phase") == "active"

    def check_turn(self, fragments, done, metadata):
        assert all(part["cli_generation"] == self.cli_generation for part in fragments), fragments
        super().check_turn(fragments, done, {"cli_generation": self.cli_generation, **metadata})


def launch(router, profile):
    config = json.loads((EXAMPLES / f"next-{profile}.json").read_text(encoding="utf-8"))
    # Resolve the published profiles' Python command to the tested installation.
    for module in config["modules"].values():
        module["command"][0] = sys.executable
    return launch_demo(next_cli_command(router, "journal.jsonl", "config.json"), config, demo=NextDemo)


async def smoke(router, _directory):
    # Pausing the Next tools process also pauses catalog calls, before any
    # invoke handoff. Exercise deterministic post-handoff timeout in exchange.
    await check_profiles(router, start=launch, full_profile="full", v1_call_journal=False)


if __name__ == "__main__":
    run_smoke(smoke, __doc__)
