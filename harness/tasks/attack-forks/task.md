# Task: group the attacker's equal choices apart from the defender's replies

`Solution::forks()` in `src/variations.rs` groups the optimal lines at each position where the defender has several equally long replies. Nothing does the same for the attacker, so a second solution cannot be told from a variation of the defence.

Add this to `src/variations.rs`:

- `pub struct Attack { pub moves: BTreeMap<String, Reply>, pub promotion_only: bool }`, deriving the same traits as `Reply`.
- `pub fn attacks(&self) -> BTreeMap<Vec<String>, Attack>` on `Solution`. The key is the line up to the position, so its length is even; the first position has an empty key. Only positions with at least two optimal moves appear. `moves` counts the lines behind each move the way `forks()` does.
- `promotion_only` is true when all the moves at that position are the same except for a trailing `+`.

`forks()` and its results must not change. Share the grouping code instead of copying it.

`tests/attacks.rs` states the expected behaviour. It does not compile yet. Do not edit it.
