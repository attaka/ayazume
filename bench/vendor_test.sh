#!/usr/bin/env bash
# Run the vendored rust-tsume unit tests in a temporary copy.
#
# The vendored tree only contains the library sources, so the temporary copy
# removes the example targets declared in Cargo.toml and supplies an empty
# bench/problems_core.tsv placeholder for the include_str! in the test module.
# Four tests are skipped:
#   - sibling_witnesses_match_independent_legal_move_list:
#     requires the real bench/problems_core.tsv corpus, which is not vendored.
#   - round_trip_harvested_positions,
#     distinct_positions_have_distinct_encodings,
#     move_round_trip_on_harvested_positions:
#     each rebuilds harvest_all(), which runs the legacy graph solver on Z076
#     for 2,000,000 nodes; this does not finish within the CI time budget.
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

mkdir -p "$tmp/bench"
: > "$tmp/bench/problems_core.tsv"

cd "$tmp"
cargo test --offline --release -- \
  --skip dfpn::frontier_witness::tests::sibling_witnesses_match_independent_legal_move_list \
  --skip dfpn::frontier_arena::tests::round_trip_harvested_positions \
  --skip dfpn::frontier_arena::tests::distinct_positions_have_distinct_encodings \
  --skip dfpn::frontier_arena::tests::move_round_trip_on_harvested_positions
