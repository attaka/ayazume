from argparse import Namespace
import subprocess
from unittest import TestCase
from unittest.mock import patch

from survey import evaluate


class SurveyTest(TestCase):
    def evaluate(self, level=0):
        return evaluate("z999", "position", dict(author="a", title="b", nominal_plies_primary="3"),
                        Namespace(level=level, nodes=20, ms=10, refine_ms=0, timeout=1, moves=False))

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

    @patch("survey.subprocess.check_output")
    def test_level_statistics(self, run):
        run.return_value = ("level=3 rebuild=Replaced strict_probes=3 shorter_probes=1 rebuild_nodes=9\n"
                            "proposal=Replayed plies=3 surplus=0 pv=a b c\n"
                            "strict_dfpn=Upper(3)\nenumeration=Skipped\n")
        result = self.evaluate(3)
        self.assertEqual(run.call_args.args[0][-2:], ["--level", "3"])
        self.assertEqual(result["rebuild"], "Replaced")
        self.assertEqual(result["shorter_probes"], 1)
        self.assertEqual(result["rebuild_nodes"], 9)
