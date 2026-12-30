# Task: test that the note about a useless captured piece is left out when it is false

`gift()` in `src/why.rs` compares interpositions of different pieces on the same square, all captured by the same move. Its note claims:

1. With another piece kind, the attacker can drop the captured piece on one and the same square to mate after every legal reply.
2. With the chosen piece kind, no reply allows a mate in one by dropping the captured piece.

One test covers the note when it is true (`why_defense_compares_drops_without_claiming_unknown_is_unique` in `tests/engine.rs`). The patch below prints the note even when 2 is false. No current test notices.

Fill `tests/gift_note.rs`:

- A position where claim 1 holds for another piece and claim 2 fails for the chosen piece. Assert that `ayazume::why::explain()` prints no `一手詰はありません`. Check in the test, with `legal_moves` and `is_mated` from `rust_tsume::movegen`, that some reply does allow such a mate, so the expected result does not rest on `explain()`.
- In the same file, a position where both claims hold and the note appears, different from the one in `tests/engine.rs`. Check both claims in the test in the same way, over all replies.
- These changes are missed today too. Add a position for each one you can catch: line 211 `&&` to `||`; either `&&` in line 225 to `||`. Say in your report which ones you believe cannot be caught and why.

Finding a position needs a search. Write a scratch test in `tests/` that builds many small random positions, compares the real condition with the changed one, and prints what it finds. Delete it afterwards. Keep the final positions as SFEN strings, with few pieces.
