import json
import unittest
from pathlib import Path

from consume_outcome_semantics import validate


class ConsumerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fixtures = json.loads((Path(__file__).parent / "outcome-semantics.json").read_text(encoding="utf-8"))
        cls.expected = cls.fixtures[-1]["expected"]

    def test_accepts_all_six_cases_and_matching_observation(self):
        self.assertEqual(validate(self.fixtures, self.expected), 6)

    def test_rejects_missing_semantic_case(self):
        with self.assertRaisesRegex(ValueError, "exactly the six"):
            validate(self.fixtures[:-1])

    def test_rejects_changed_case_semantics(self):
        changed = json.loads(json.dumps(self.fixtures))
        changed[0]["automatic_retry"] = True
        with self.assertRaisesRegex(ValueError, "semantic tuple mismatch"):
            validate(changed)

    def test_rejects_wrong_observed_count_or_extra_fields(self):
        wrong = dict(self.expected, dispatch_count_for_call_id=2)
        with self.assertRaisesRegex(ValueError, "observed C-06"):
            validate(self.fixtures, wrong)
        with self.assertRaisesRegex(ValueError, "observed C-06"):
            validate(self.fixtures, dict(self.expected, transport="reconnected"))


if __name__ == "__main__":
    unittest.main()
