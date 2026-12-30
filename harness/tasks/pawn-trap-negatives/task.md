# Task: test that the pawn-drop-mate note is left out when its reason does not hold

`pawn_trap()` in `src/why.rs` explains why the defender interposes at a distance first. Its note claims, about one position:

1. After the direct drop the attacker can drop a pawn with check, and the king then has exactly one legal reply: a king move to a square E.
2. If the interposed piece is captured first and the same drop follows, that pawn drop leaves no legal reply, so it is illegal (打歩詰).
3. The capturing piece, now on the interposition square, attacks E. That is the stated reason.

One test covers the note when it is true (`why_defense_compares_drops_without_claiming_unknown_is_unique` in `tests/engine.rs`). Nothing covers a position where 2 holds and 1 or 3 does not. The patch below accepts any single king move as the escape, attacked by the capturing piece or not.

Fill `tests/pawn_trap.rs`:

- A position where the code reaches the changed condition, the patch prints the note, and the note would be false. Assert that `ayazume::why::explain()` prints no `打歩詰`. Check in the test, with `legal_moves` and `piece_attacks_square` from `rust_tsume`, that the single escape is not attacked by the capturing piece, so the expected result does not rest on `explain()`.
- These changes are missed today too. Add a position for each one you can catch: line 65 `&&` to `||`; line 74 `&&` to `||`; the first or second `||` in lines 83-84 to `&&`; the first `||` in lines 90-91 to `&&`. Say in your report which ones you believe cannot be caught and why.
- Line 116 rejects a prefix that ends with the defender's move, or that leaves fewer than two plies before `max`. Test both limits, including the smallest `max` that is accepted.

Finding a position needs a search. Write a scratch test in `tests/` that builds many small random positions, compares the real condition with the changed one, and prints what it finds. Delete it afterwards. Positions with the king near the edge, a line piece giving check from a distance and a pawn in the attacker's hand are the likely ones. Keep the final positions as SFEN strings, with few pieces.
