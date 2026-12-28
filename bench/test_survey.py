from argparse import Namespace
import subprocess
from unittest import TestCase
from unittest.mock import patch

from survey import evaluate


class SurveyTest(TestCase):
    def evaluate(self):
        return evaluate("z999", "position", dict(author="a", title="b", nominal_plies_primary="3"),
                        Namespace(nodes=20, ms=10, refine_ms=0, timeout=1, moves=False))

    @patch("survey.subprocess.check_output")
    def test_no_reference_and_no_export(self, run):
        run.return_value = ("proposal=Replayed plies=3 surplus=0 pv=a b c\n"
                            "strict_dfpn=Upper(5)\nenumeration=Skipped\n")
        result = self.evaluate()
        self.assertIsNone(result["exact"])
        self.assertNotIn("moves", result)
        self.assertNotIn("sfen", result)
        self.assertIn("--proposal-only", run.call_args.args[0])

    @patch("survey.subprocess.check_output")
    def test_timeout_does_not_count_as_proof(self, run):
        run.side_effect = subprocess.TimeoutExpired("ayazume", 1)
        result = self.evaluate()
        self.assertEqual(result["strict"], "Timeout")
        self.assertNotIn("plies", result)
