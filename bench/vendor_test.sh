#!/usr/bin/env bash
# Run the vendored rust-tsume unit tests in a temporary copy.
#
# The vendored tree only contains the library sources, so the temporary copy
# removes the example targets declared in Cargo.toml and supplies an empty
# bench/problems_core.tsv placeholder for the include_str! in the test module.
# One test is skipped:
#   - sibling_witnesses_match_independent_legal_move_list:
#     requires the real bench/problems_core.tsv corpus, which is not vendored.
# The copy also drops the Z027 search from harvest_all() in frontier_arena.rs:
# the legacy graph solver does not return within 40 s on Z027 even with a
# 1,000-node budget. The Z076 and Z147 searches and all playouts still run.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/ayazume-vendor-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

cp -R "$root/vendor/rust-tsume/." "$tmp/"

# Drop the [[example]] targets whose source files are not vendored.
python3 - "$tmp/Cargo.toml" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text()
text = re.sub(r"\n\[\[example\]\][^\[]*", "\n", text)
path.write_text(text)
PY

# Drop the Z027 search; fail if the line has changed.
python3 - "$tmp/src/dfpn/frontier_arena.rs" <<'PY'
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text()
line = "        boards.extend(harvest_solver_nodes(Z027, 60_000));\n"
if text.count(line) != 1:
    sys.exit("vendor_test.sh: expected exactly one Z027 search in harvest_all()")
path.write_text(text.replace(line, ""))
PY

mkdir -p "$tmp/bench"
: > "$tmp/bench/problems_core.tsv"

cd "$tmp"
cargo test --offline --release -- \
  --skip dfpn::frontier_witness::tests::sibling_witnesses_match_independent_legal_move_list
