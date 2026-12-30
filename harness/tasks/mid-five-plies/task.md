# Task: check MidV1 and MidV2 up to five plies against the rule itself

`tests/oracle.rs` checks MidV1 and MidV2 independently, but only up to three plies, because it relies on the allowance being exactly two plies there. Write a new independent check that has no such shortcut and works for five plies. `tests/mid_rule.rs` is empty at the start.

The rule, for a position with the defender to move that is in check:

- A block is a move to an empty square by a piece other than the king, drops included. The other legal replies are real defences.
- Length 0: there is no legal reply, or every reply is a block and each block can be captured with check on its square so that the position after the capture has length 0 again. A position that is already on the path never counts.
- Otherwise the allowance `d` is the length of the longest real defence, counted from this position. If a real defence is not mated within the horizon, neither is this position. Without real defences no block can be skipped.
- A block is futile if a capture of it on its square gives check and the mate after that takes at most `d` plies. MidV1 looks at the position after the capture. MidV2 first hands the captured piece, unpromoted, back to the defender.
- The length of the position is the longest over the real defences and the blocks that are not futile. The attacker picks the shortest. A move to a position already on the path is a failure for the attacker.
- An optimal line follows a shortest check and a longest reply at each step. A futile block appears in no line, not even if the mate after it is as long as the longest reply. Read `win_here`, `collect` and `mid_win` in `src/lib.rs` and `src/mid.rs`, and the README section on MidV1, for how a block that is mated within the horizon is treated, and follow the documented behaviour in such cases.

Requirements:

- Work with exact lengths and sets of lines, as `reference` in `tests/mid3.rs` does with lengths. Do not call `ayazume` for any part of the expected value and do not copy the bounded search. Only the board, `legal_moves`, `in_check` and `captures_on` may be shared.
- Compare the length and the full set of lines with their surplus with `Search::new(..).solve()`, with the cache on and off, for both profiles and for horizons 1, 3 and 5. The search must never be interrupted.
- Positions: at least ten chosen ones with a mate in five under MidV1 or MidV2 in which a block matters, and at least 200 random small ones from a fixed seed. `tests/exact.rs` has a generator of small positions that you may copy. Assert that enough of the random ones have a mate, and that both profiles differ on at least one chosen position.
- In at least three chosen positions the allowance at some position must be 4 while a block is only tested there; say which in a comment.
- The file must finish in about ten seconds in a release build. Keep the hands small, or the number of blocks explodes. Tests that are slow without optimizations carry `#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]`.

The patch below replaces the allowance by the horizon, which changes nothing at three plies. Your test must catch it. If your calculation and the program disagree on the unchanged code, check your work against the rule first. If you still think that the program is wrong, leave the position out and report it with both results and the line that shows who is right.
