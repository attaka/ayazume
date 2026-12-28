import json
import unittest
from unittest.mock import patch

from check import differences, load_rows
from works import ORDER, check_inputs, fingerprint, evaluate
from argparse import Namespace


class BenchTest(unittest.TestCase):
    def test_inputs(self):
        boards = dict.fromkeys(ORDER, "board")
        refs = dict.fromkeys(ORDER)
        lock = dict(source="test", works={k: dict(sfen=fingerprint("board"), reference=None)
                                          for k in ORDER})
        check_inputs(boards, refs, lock)
        for source in (boards, refs):
            with self.subTest(source=source), patch.dict(source, z076="changed"):
                with self.assertRaises(ValueError):
                    check_inputs(boards, refs, lock)

    def test_incomplete(self):
        lines = [json.dumps(dict(id=k, status="Unknown")) for k in ORDER]
        for bad in (lines[:-1], lines + lines[:1], [lines[0].replace("Unknown", "Timeout")] + lines[1:]):
            with self.assertRaises(ValueError):
                load_rows(bad)
        before = load_rows(lines)
        after = load_rows(lines)
        after["z076"].update(elapsed_ms=10)
        self.assertFalse(list(differences(before, after)))
        after["z076"].update(status="NoMate")
        self.assertEqual(len(list(differences(before, after))), 1)

    def test_lines(self):
        def digest(lines):
            output = "profile=TailV1 strict_dfpn=Upper(1) lines=2\n" + "\n".join(lines)
            args = Namespace(nodes=1, eager=False, bench_one=None, kagero=None)
            with patch("works.run", return_value=(output, 1)):
                return evaluate("z076", "test", args, None)["lines_sha256"]
        a = "candidate surplus=0 hidden_tail=false G*1a"
        b = "surplus-line surplus=1 hidden_tail=true G*2a"
        self.assertEqual(digest([a,b]), digest([b,a]))
        self.assertNotEqual(digest([a,b]), digest([a,a]))
        with self.assertRaises(ValueError):
            digest([a])
