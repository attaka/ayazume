import json
import math
import tempfile
import unittest
import unittest.mock
from pathlib import Path

import harness as h

TEST = "tests/a.rs"
OLD = {TEST: b"#[test]\nfn a() {}\n", "src/lib.rs": b"x\n"}
TASK = {"allow": ["tests/"]}


class Scope(unittest.TestCase):
    def reject(self, files, task=TASK):
        with self.assertRaises(h.GateFail):
            h.check_scope(OLD, files, task)

    def test_added_test_is_accepted(self):
        new = {**OLD, TEST: OLD[TEST] + b"#[test]\nfn b() {}\n"}
        self.assertEqual(h.check_scope(OLD, new, TASK), [TEST])

    def test_bad_changes_are_rejected(self):
        self.reject(OLD)
        self.reject({**OLD, "src/lib.rs": b"y\n"})
        self.reject({"src/lib.rs": b"x\n"})
        self.reject({**OLD, TEST: b"#[test]\nfn a() { return; }\n"})
        self.reject({**OLD, TEST: b"#[test]\n#[ignore]\nfn a() {}\n"})

    def test_unit_tests_in_sources_are_counted(self):
        old = {"src/lib.rs": b"#[test]\nfn a() {}\n"}
        with self.assertRaises(h.GateFail):
            h.check_scope(old, {"src/lib.rs": b"fn a() {}\n"}, {"allow": ["src/"]})

    def test_tree_ignores_build_output_and_the_gate_script(self):
        with tempfile.TemporaryDirectory() as d:
            for name in ("a", "gate.sh", "target/b", "tests/gate.sh"):
                p = Path(d, name)
                p.parent.mkdir(exist_ok=True)
                p.write_text(name)
            self.assertEqual(sorted(h.tree(d)), ["a", "tests/gate.sh"])


class Parsing(unittest.TestCase):
    def test_unresolved(self):
        self.assertEqual(h.unresolved("pvs=Incomplete\nreview_rounds=3 unresolved_forks=13 x=1"), 13)
        self.assertEqual(h.unresolved("exit=0\npvs=Complete count=1"), 0)
        self.assertEqual(h.unresolved("pvs=Unknown reason=NoProposal"), math.inf)

    def test_ci_commands_come_from_the_workflow(self):
        self.assertIn("cargo fmt --check", h.ci_commands(h.REPO))

    def test_tasks_load(self):
        for path in (h.HERE / "tasks").iterdir():
            task = h.load_task(path.name)
            self.assertTrue((path / "task.md").exists())
            self.assertIn(task["effort"], h.EFFORTS)
            if task["kind"] == "mutant":
                self.assertTrue((path / "mutant.patch").exists() and task["tests"])

    def test_effort_defaults_to_high_and_is_checked(self):
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.object(h, "HERE", Path(d)):
            path = Path(d, "tasks", "t")
            path.mkdir(parents=True)
            for extra, want in ({}, "high"), ({"effort": "max"}, "max"):
                (path / "task.json").write_text(json.dumps({"kind": "plain", "allow": ["src/"], **extra}))
                self.assertEqual(h.load_task("t")["effort"], want)
            (path / "task.json").write_text('{"kind": "plain", "allow": ["src/"], "effort": "ultra"}')
            with self.assertRaises(SystemExit):
                h.load_task("t")

    def test_opencode_knows_every_effort(self):
        config = json.loads((h.HERE / "opencode.json").read_text())
        provider, model = h.MODEL.split("/", 1)
        variants = config["provider"][provider]["models"][model]["variants"]
        self.assertEqual({k: v["reasoningEffort"] for k, v in variants.items()}, {e: e for e in h.EFFORTS})

    def test_environment_has_no_tokens(self):
        with unittest.mock.patch.dict("os.environ", GH_TOKEN="x", TM_API_KEY="x"):
            self.assertFalse({"GH_TOKEN", "TM_API_KEY"} & h.clean_env("/").keys())


if __name__ == "__main__":
    unittest.main()
