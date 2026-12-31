#!/usr/bin/env python3
"""Let DeepSeek work on a copy of the repository and judge the result here.

  harness.py run <task> [-n 1..3] [--effort high|max] [--attempts 2] [--timeout SECONDS]
  harness.py gate <task> --dir <copy> [--base-dir <export>] [--quick]

A task is a directory in harness/tasks with task.md and task.json. See README.md.
"""
import argparse
import concurrent.futures as cf
import difflib
import json
import math
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
SKIP_DIRS = {".git", "target", "__pycache__"}
KINDS = {"mutant", "same-output", "search", "plain"}
# Seconds for one attempt at each reasoning effort.
EFFORTS = {"high": 600, "max": 1800}
# USD per million tokens. A RouterPlus Pass counts usage at this list price.
PRICE = {"input": 0.30, "cached": 0.006, "output": 1.20}
MODEL = "routerplus/deepseek/deepseek-v4.1-flash-1214"
MODES = [["--nodes", "20000"], ["--nodes", "20000", "--eager"],
         ["--nodes", "20000", "--mid", "--max", "5"]]


class GateFail(Exception):
    pass


def load_task(name):
    path = HERE / "tasks" / name
    task = json.loads((path / "task.json").read_text())
    if task["kind"] not in KINDS or not task["allow"]:
        raise SystemExit(f"{name}: unknown kind or empty allow list")
    if task.setdefault("effort", "high") not in EFFORTS:
        raise SystemExit(f"{name}: effort must be one of {list(EFFORTS)}")
    task.update(name=name, path=path)
    return task


def clean_env(home, **extra):
    """No tokens: the worker's code also runs inside the tests we start."""
    keep = ("PATH", "LANG", "TMPDIR", "HTTPS_PROXY", "https_proxy", "NODE_EXTRA_CA_CERTS",
            "SSL_CERT_FILE", "CARGO_BUILD_JOBS")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    user = Path.home()
    env.update(HOME=str(home), TERM="dumb", NO_PROXY="localhost,127.0.0.1",
               CARGO_HOME=os.environ.get("CARGO_HOME", str(user / ".cargo")),
               RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(user / ".rustup")))
    env.update(extra)
    return env


def sh(cmd, cwd, timeout=600, **extra):
    """Run a command, returning its exit code and combined output."""
    with tempfile.TemporaryDirectory() as home:
        p = subprocess.run(cmd, cwd=cwd, env=clean_env(home, **extra), shell=isinstance(cmd, str),
                           stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, text=True, errors="replace", timeout=timeout)
    return p.returncode, p.stdout


def export(base, dest):
    dest.mkdir(parents=True)
    tar = subprocess.run(["git", "archive", base], cwd=REPO, check=True, capture_output=True).stdout
    subprocess.run(["tar", "-x", "-C", str(dest)], input=tar, check=True)


# --- checks -----------------------------------------------------------------

def tree(root):
    files = {}
    for folder, dirs, names in os.walk(root):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for name in names:
            p = Path(folder, name)
            rel = p.relative_to(root).as_posix()
            if rel != "gate.sh":
                files[rel] = os.readlink(p).encode() if p.is_symlink() else p.read_bytes()
    return files


def changed(old, new):
    return sorted(k for k in old.keys() | new.keys() if old.get(k) != new.get(k))


def is_test(path):
    return path.startswith("tests/") or Path(path).name.startswith("test_")


def check_scope(old, new, task):
    files = changed(old, new)
    if not files:
        raise GateFail("nothing was changed")
    outside = [f for f in files if not any(f.startswith(a) for a in task["allow"])]
    if outside:
        raise GateFail(f"files outside {task['allow']} changed: {outside}")
    for f in files:
        a, b = (x.get(f, b"").decode(errors="replace") for x in (old, new))
        if b.count("#[test]") < a.count("#[test]") or b.count("#[ignore") > a.count("#[ignore"):
            raise GateFail(f"{f}: a test was removed or ignored")
        if is_test(f) and not task.get("edit_tests"):
            diff = difflib.ndiff(a.splitlines(), b.splitlines())
            if any(line.startswith("- ") for line in diff):
                raise GateFail(f"{f}: existing test lines changed; only add lines")
    return files


def ci_commands(base):
    text = (base / ".github/workflows/test.yml").read_text()
    commands = re.findall(r"^\s*- run: (.+)$", text, re.M)
    if not commands:
        raise GateFail("no commands found in the CI workflow")
    return commands


def check_ci(work, base):
    commands = ci_commands(base)
    with cf.ThreadPoolExecutor(len(commands)) as pool:
        for cmd, (code, out) in zip(commands, pool.map(lambda c: sh(c, work), commands)):
            if code:
                raise GateFail(f"{cmd}\n{out[-3000:]}")


def cargo_tests(task):
    return ["cargo", "test", "--release", "--locked", "--offline", "--no-fail-fast"] + [
        x for t in task["tests"] for x in ("--test", t)]


def check_mutant(work, base, task):
    code, out = sh(cargo_tests(task), work)
    if code:
        raise GateFail(f"tests fail on the real code\n{out[-3000:]}")
    mutated = work / "target" / "mutant-src"
    shutil.rmtree(mutated, ignore_errors=True)
    shutil.copytree(work, mutated, ignore=shutil.ignore_patterns(*SKIP_DIRS))
    patch = (task["path"] / "mutant.patch").read_bytes()
    subprocess.run(["patch", "-s", "-p1"], cwd=mutated, input=patch, check=True)
    code, out = sh(cargo_tests(task), mutated, CARGO_TARGET_DIR=str(work / "target" / "mutant"))
    killed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED$", out, re.M)))
    if not killed:
        why = "the mutated code does not build" if code else "the mutant survives"
        raise GateFail(f"{why}: no test fails on the mutated code\n{out[-1500:] if code else ''}")
    return f"mutant killed by {', '.join(killed)}"


def binaries(work, base):
    for d in (base, work):
        code, out = sh(["cargo", "build", "--release", "--locked", "--offline"], d)
        if code:
            raise GateFail(f"build failed\n{out[-3000:]}")
    return base / "target/release/ayazume", work / "target/release/ayazume"


def solve(binary, args, timeout=120):
    code, out = sh([str(binary), *args], binary.parent, timeout=timeout)
    return f"exit={code}\n" + re.sub(r"\b(\w*_ms)=\S+", r"\1=", out)


def positions(base):
    """Every position written in the tests, as a fixed corpus."""
    found = set()
    for d in ("tests", "vendor"):
        for p in (base / d).rglob("*.rs"):
            found |= set(re.findall(r'"([1-9+a-zA-Z]+(?:/[1-9+a-zA-Z]+){8} [bw] [0-9a-zA-Z-]+ \d+)"',
                                    p.read_text()))
    return sorted(found)


def check_same_output(work, base, task):
    old, new = binaries(work, base)
    cases = [[p, *m] for p in positions(base) for m in MODES] + task.get("cases", [])

    def compare(args):
        # Some steps stop on a clock, not on nodes. Their output can vary
        # between runs, so a slow case says nothing about the change.
        try:
            before = solve(old, args, timeout=2)
        except subprocess.TimeoutExpired:
            return args, None, None
        return args, before, solve(new, args)

    skipped = 0
    with cf.ThreadPoolExecutor(os.cpu_count()) as pool:
        for args, a, b in pool.map(compare, cases):
            skipped += a is None
            if a != b:
                diff = "\n".join(difflib.unified_diff(a.splitlines(), b.splitlines(), lineterm="", n=0))
                raise GateFail(f"output changed for {args}\n{diff[:1500]}")
    if skipped * 5 > len(cases):
        raise GateFail(f"too many cases stopped by the clock: {skipped} of {len(cases)}")
    note = f"{len(cases) - skipped} outputs identical, {skipped} skipped as slow"
    if "min_speedup" in task:
        ratios = []
        for args in task["bench"]:
            times = {old: [], new: []}
            for _ in range(5):
                for binary in (old, new):
                    start = time.perf_counter()
                    solve(binary, args)
                    times[binary].append(time.perf_counter() - start)
            ratios.append(statistics.median(times[old]) / statistics.median(times[new]))
        speedup = math.prod(ratios) ** (1 / len(ratios))
        if speedup < task["min_speedup"]:
            raise GateFail(f"speed-up {speedup:.2f}x is below {task['min_speedup']}x")
        note += f", {speedup:.2f}x faster"
    return note


def unresolved(output):
    """Replies left open; infinite when there is no candidate or no review."""
    m = re.search(r"\bunresolved_forks=(\d+)", output)
    return int(m[1]) if m else 0 if re.search(r"^pvs=Complete", output, re.M) else math.inf


def check_search(work, base, task):
    old, new = binaries(work, base)
    better, notes = False, []
    for args in task["cases"]:
        if "--nodes" not in args:
            raise GateFail(f"case without a fixed --nodes: {args}")
        a, b = solve(old, args), solve(new, args)
        x, y = unresolved(a), unresolved(b)
        notes.append(f"{x}->{y}")
        if y > x:
            raise GateFail(f"more unresolved replies ({x} -> {y}) for {args}")
        lines = [sorted(re.findall(r"^pvs-(?:line|twin) .+$", o, re.M)) for o in (a, b)]
        if re.search(r"^pvs=Complete", a, re.M) and lines[0] != lines[1]:
            raise GateFail(f"a completed result changed for {args}")
        better |= y < x
    if not better:
        raise GateFail(f"no case has fewer unresolved replies: {notes}")
    return f"unresolved {', '.join(notes)}"


def gate(task, work, base, quick=False):
    """Return (passed, message). Quick skips the CI commands."""
    try:
        old = tree(base)
        files = check_scope(old, tree(work), task)
        code, out = sh(["cargo", "fmt", "--check"], work)
        if code:
            raise GateFail(f"run cargo fmt\n{out[-1000:]}")
        kind = {"mutant": check_mutant, "same-output": check_same_output,
                "search": check_search}.get(task["kind"])
        note = kind(work, base, task) if kind else "no extra check"
        if not quick:
            check_ci(work, base)
        # Tests must not have edited the tree while they ran.
        if changed(old, tree(work)) != files:
            raise GateFail("the tests changed files in the tree")
        return True, f"{note}; changed {files}" + (" (quick)" if quick else "; CI commands pass")
    except GateFail as e:
        return False, str(e)
    except subprocess.TimeoutExpired as e:
        return False, f"timed out: {e.cmd}"


# --- worker -----------------------------------------------------------------

def opencode(prompt, work, home, log, effort, timeout, session):
    cmd = [os.environ.get("OPENCODE_BIN", "opencode"), "run", "--format", "json", "-m", MODEL,
           "--variant", effort]
    cmd += (["-s", session] if session else []) + [prompt]
    env = clean_env(home, OPENCODE_CONFIG=str(HERE / "opencode.json"),
                    OPENCODE_DISABLE_MODELS_FETCH="1",
                    # The default of 32000 can cut an answer off while it is still thinking.
                    OPENCODE_EXPERIMENTAL_OUTPUT_TOKEN_MAX="128000",
                    # The cloud proxy replaces this placeholder with the saved key.
                    TM_API_KEY=os.environ.get("TM_API_KEY", "proxy-injected"))
    with log.open("ab") as f:
        p = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=f,
                             stderr=subprocess.STDOUT, start_new_session=True)
        try:
            return p.wait(timeout)
        except subprocess.TimeoutExpired:
            return None
        finally:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass


def read_log(log):
    use, report, session, errors = dict.fromkeys(PRICE, 0), "", None, []
    for line in log.read_text(errors="replace").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        session = event.get("sessionID", session)
        part = event.get("part", {})
        if event.get("type") == "step_finish":
            t = part["tokens"]
            use["input"] += t["input"] + t["cache"]["write"]
            use["cached"] += t["cache"]["read"]
            use["output"] += t["output"] + t["reasoning"]
        elif event.get("type") == "text":
            report = part["text"]
        elif event.get("type") == "error":
            errors.append(json.dumps(event.get("error"))[:500])
    return use, report, session, errors


def write_patch(work, base_rev, files, dest):
    with tempfile.TemporaryDirectory() as tmp:
        env = {**os.environ, "GIT_INDEX_FILE": f"{tmp}/index"}
        git = ["git", f"--git-dir={git_dir()}", f"--work-tree={work}"]
        subprocess.run([*git, "read-tree", base_rev], env=env, check=True)
        if files:
            subprocess.run([*git, "add", "-A", "-f", "--", *files], cwd=work, env=env, check=True)
        diff = subprocess.run([*git, "diff", "--cached", "--binary", base_rev], cwd=work, env=env,
                              check=True, capture_output=True).stdout
    dest.write_bytes(diff)


def git_dir():
    return subprocess.run(["git", "rev-parse", "--absolute-git-dir"], cwd=REPO, check=True,
                          capture_output=True, text=True).stdout.strip()


def candidate(task, base_rev, out, i, args):
    work, base, home = (out / f"{i}" / d for d in ("work", "base", "home"))
    export(base_rev, work)
    export(base_rev, base)
    home.mkdir()
    # OpenCode works best in a repository. This one shares nothing with ours.
    for cmd in (["init", "-q"], ["add", "-A"],
                ["-c", "user.name=base", "-c", "user.email=base@localhost", "commit", "-qm", "base"]):
        subprocess.run(["git", *cmd], cwd=work, env=clean_env(home), check=True)
    script = work / "gate.sh"
    script.write_text(f'#!/bin/sh\nexec python3 "{HERE}/harness.py" gate {task["name"]} '
                      f'--dir "{work}" --base-dir "{base}" --quick\n')
    script.chmod(0o755)
    (work / ".git/info/exclude").write_text("/gate.sh\n")

    prompt = (HERE / "worker.md").read_text() + "\n" + (task["path"] / "task.md").read_text()
    prompt += f"\nYou may change only: {', '.join(task['allow'])}\n"
    if task["kind"] == "mutant":
        prompt += "\n```diff\n" + (task["path"] / "mutant.patch").read_text() + "```\n"
    log, start, session, status = out / f"{i}" / "opencode.jsonl", time.time(), None, "error"
    effort = args.effort or task["effort"]
    timeout = args.timeout or EFFORTS[effort]
    for attempt in range(1, args.attempts + 1):
        code = opencode(prompt, work, home, log, effort, timeout, session)
        use, report, session, errors = read_log(log)
        # Judge against a fresh export, out of reach of the worker.
        fresh = out / f"{i}" / f"fresh{attempt}"
        export(base_rev, fresh)
        passed, message = gate(task, work, fresh)
        status = "pass" if passed else "timeout" if code is None else "error" if code else "fail"
        if passed or session is None:
            break
        prompt = f"The gate rejected your work. Fix it and run ./gate.sh again.\n\n{message[-3000:]}"
    patch = out / f"{i}.patch"
    write_patch(work, base_rev, changed(tree(fresh), tree(work)), patch)
    usd = sum(use[k] * PRICE[k] for k in PRICE) / 1e6
    return {"candidate": i, "status": status, "effort": effort, "attempts": attempt, "gate": message,
            "seconds": round(time.time() - start), "tokens": use, "usd_list_price": round(usd, 4),
            "patch": str(patch), "log": str(log), "errors": errors, "report": report}


def run(args):
    task = load_task(args.task)
    if not 1 <= args.n <= 3:
        raise SystemExit("-n must be 1 to 3: the pass allows five requests at once")
    if not shutil.which(os.environ.get("OPENCODE_BIN", "opencode")):
        raise SystemExit("opencode is missing: run harness/setup.sh")
    base_rev = subprocess.run(["git", "rev-parse", "--verify", args.base + "^{commit}"], cwd=REPO,
                              check=True, capture_output=True, text=True).stdout.strip()
    parent = Path(args.out or tempfile.gettempdir()).resolve()
    if parent.is_relative_to(REPO):
        raise SystemExit("--out must be outside the repository")
    out = parent / f"ayazume-{task['name']}-{time.strftime('%m%d-%H%M%S')}"
    out.mkdir(parents=True)
    if task["kind"] == "mutant":
        # A mutant that is already caught would make any change look right.
        export(base_rev, out / "check")
        try:
            raise SystemExit(f"nothing to do: {check_mutant(out / 'check', None, task)}")
        except GateFail as e:
            if "survives" not in str(e):
                raise SystemExit(f"bad task: {e}")
    os.environ.setdefault("CARGO_BUILD_JOBS", str(max(1, os.cpu_count() // args.n)))
    with cf.ThreadPoolExecutor(args.n) as pool:
        results = list(pool.map(lambda i: candidate(task, base_rev, out, i, args), range(1, args.n + 1)))
    text = json.dumps({"task": task["name"], "base": base_rev, "results": results},
                      ensure_ascii=False, indent=1)
    (out / "result.json").write_text(text)
    print(text)
    return 0 if any(r["status"] == "pass" for r in results) else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("run")
    p.add_argument("task")
    p.add_argument("-n", type=int, default=1, help="candidates to run side by side")
    p.add_argument("--attempts", type=int, default=2)
    p.add_argument("--effort", choices=EFFORTS, help="override the effort set in task.json")
    p.add_argument("--timeout", type=int, help="seconds for each attempt (high 600, max 1800)")
    p.add_argument("--base", default="HEAD")
    p.add_argument("--out", help="parent directory for the copies")
    p = sub.add_parser("gate")
    p.add_argument("task")
    p.add_argument("--dir", required=True)
    p.add_argument("--base-dir")
    p.add_argument("--quick", action="store_true")
    args = parser.parse_args()
    if args.command == "run":
        return run(args)
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(args.base_dir or Path(tmp, "base")).resolve()
        if not args.base_dir:
            export("HEAD", base)
        passed, message = gate(load_task(args.task), Path(args.dir).resolve(), base, args.quick)
    print("GATE PASS:" if passed else "GATE FAIL:", message)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
