"""Measure verified bounds and replayed proposals. Do not feed reference data to search."""
import argparse
import csv
import json
import re
import subprocess
import time

from works import APP, RT, ORDER, positions, reference


def corpus():
    boards = positions()
    with (RT / "bench/corpus/corpus.csv").open() as f:
        for row in csv.DictReader(f):
            key = row["id"]
            sfen = boards.get(key, row["sfen"])
            if "/" in sfen and (key.startswith("z") or key == "okamura-2004"):
                yield key, sfen, row


def evaluate(key, sfen, row, args):
    result = dict(id=key, author=row["author"], title=row["title"],
                  original=key in ORDER, nominal=int(row["nominal_plies_primary"]),
                  nodes=args.nodes, ms=args.ms, refine_ms=args.refine_ms)
    cmd = [APP / "target/release/ayazume", sfen, "--proposal-only",
           "--nodes", str(args.nodes), "--ms", str(args.ms)]
    if args.level:
        cmd.extend(["--level", str(args.level)])
        result["level"] = args.level
    if args.refine_ms:
        cmd.extend(["--refine-ms", str(args.refine_ms)])
    start = time.monotonic()
    try:
        out = subprocess.check_output(cmd, text=True, timeout=args.timeout)
    except subprocess.TimeoutExpired:
        result.update(strict="Timeout", proposal="Unknown")
    else:
        data = dict(re.findall(r'\b(\w+)=([^\s]+)', out))
        if data["enumeration"] != "Skipped":
            raise ValueError("unexpected enumeration")
        result.update(strict=data["strict_dfpn"], proposal=data["proposal"],
                      refinement=data.get("refinement"))
        if "rebuild" in data:
            result.update(rebuild=data["rebuild"], strict_probes=int(data["strict_probes"]),
                          shorter_probes=int(data["shorter_probes"]), rebuild_nodes=int(data["rebuild_nodes"]))
        if data["proposal"] != "Unknown":
            pv = re.search(r" pv=(.+)", out)[1]
            assert len(pv.split()) == int(data["plies"])
            ref = reference(key)
            result.update(plies=int(data["plies"]), surplus=int(data["surplus"]),
                          exact=pv == ref if ref else None)
            if args.moves:
                result.update(sfen=sfen, moves=pv.split())
    result["elapsed_ms"] = round(1000 * (time.monotonic() - start))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--nodes", type=int, default=2_000_000)
    parser.add_argument("--ms", type=int, default=12000)
    parser.add_argument("--level", type=int, default=0, choices=range(51), metavar="0..50")
    parser.add_argument("--refine-ms", type=int, default=0)
    parser.add_argument("--timeout", type=int, default=75)
    parser.add_argument("--moves", action="store_true")
    parser.add_argument("--only", nargs="+")
    args = parser.parse_args()
    for key, sfen, row in corpus():
        if not args.only or key in args.only:
            print(json.dumps(evaluate(key, sfen, row, args), ensure_ascii=False), flush=True)
