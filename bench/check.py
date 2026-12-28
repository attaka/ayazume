"""Compare a complete seven-work run with the fixed TailV1 observations."""
import json
import sys
from pathlib import Path

from works import ORDER


def load_rows(lines):
    rows = {}
    for line in lines:
        row = json.loads(line)
        key = row["id"]
        if key in rows or key not in ORDER:
            raise ValueError(f"duplicate or unexpected ID: {key}")
        if row.get("status") == "Timeout":
            raise ValueError(f"{key}: timeout cannot establish reproducibility")
        rows[key] = row
    if set(rows) != set(ORDER):
        raise ValueError(f"missing works: {sorted(set(ORDER) - set(rows))}")
    return rows


def differences(expected, actual):
    for key in ORDER:
        a, b = expected[key], actual[key]
        for field in sorted(a.keys() | b.keys()):
            if field in {"elapsed_ms", "rt", "kagero"}:
                continue
            if field not in a or field not in b or a[field] != b[field]:
                yield f"{key} {field}: {a.get(field)!r} -> {b.get(field)!r}"


if __name__ == "__main__":
    baseline = Path(__file__).with_name("tail-v1.jsonl")
    with baseline.open() as f:
        expected = load_rows(f)
    actual = load_rows(sys.stdin)
    changes = list(differences(expected, actual))
    if changes:
        sys.exit("\n".join(changes))
    for key in ORDER:
        row = actual[key]
        print(key, row["status"], row["lines"] or "-", row["audit"] or "-")
    print("7/7 observations reproduced (including unfinished searches)")
