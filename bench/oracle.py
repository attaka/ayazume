"""Run the endgame regression test on a local reference corpus."""
import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("refs", type=Path, help="JSON mapping ID to [SFEN, USI moves]")
    parser.add_argument("--plies", type=int, choices=(1, 3, 5), default=3)
    parser.add_argument("--profile", choices=("strict", "tail", "mid", "mid2"), default="strict")
    parser.add_argument("--only", action="append", metavar="ID")
    args = parser.parse_args()
    if args.profile in ("mid", "mid2") and args.plies > 3:
        parser.error("MidV1/MidV2 verification supports up to three plies")
    refs = json.loads(args.refs.read_text(encoding="utf-8"))
    selected = set(args.only or refs)
    if not selected or selected - refs.keys():
        parser.error(f"expected at least one case and known IDs; unknown: {sorted(selected - refs.keys())}")
    with tempfile.TemporaryDirectory(prefix="ayazume-oracle-") as tmp:
        cases = Path(tmp) / "cases.tsv"
        with cases.open("w", encoding="utf-8") as out:
            for key in sorted(selected):
                sfen, moves = refs[key]
                if any(c in key + sfen for c in "\t\r\n") or any(
                    not move or any(c.isspace() for c in move) for move in moves
                ):
                    parser.error(f"invalid record for {key}")
                print(key, sfen, " ".join(moves), sep="\t", file=out)
        subprocess.run(
            ["cargo", "test", "--offline", "--locked", "--release", "--test", "oracle",
             "strict_corpus_endgames", "--", "--ignored", "--nocapture"],
            cwd=Path(__file__).resolve().parents[1],
            env={**os.environ, "AYAZUME_ORACLE_CASES": str(cases),
                 "AYAZUME_ORACLE_PROFILE": args.profile,
                 "AYAZUME_ORACLE_PLIES": str(args.plies)},
            check=True,
        )


if __name__ == "__main__":
    main()
