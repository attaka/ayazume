# Task: check the price of a mate against an independent calculation

`price::bounds()` in `src/price.rs` has one test, and that test never needs a discount. The patch below reverses the discount and no test notices. Fill `tests/price.rs` with a slow, simple calculation of the same value and compare the two on small positions.

The rule, for a fixed history (the positions on the current line):

- The attacker must give check and picks the cheapest mate. The defender picks the dearest reply. A move costs 1. A position already on the line is a failure for the attacker, and so is running out of checks. Mate costs 0 more.
- Strict distance is that value with every move costing 1. All legal replies count, including interpositions.
- Take a defender position P with finite strict distance d, an interposition a, and a check c that captures the interposed piece on its square with a piece from the board. The pair is discounted if d stays the same when c, only at this P and after this a, costs 0 instead of 1. The attacker must still mate after c.
- The price is the value of the game when all discounted captures cost 0 and every other move costs 1.

Write the calculation from these sentences: compute d, change the cost of that one pair, compute the value of P again and compare. Do not use the shortcut in `Search::preserves`, and do not call `Search` or `price` from the calculation. You may use `legal_moves` and `in_check` from `rust_tsume::movegen` and `Board` from `rust_tsume::board`; `tests/oracle.rs` shows the style. An interposition is a reply to an empty square by a piece other than the king.

- Compare `lower` and `upper` with the calculated price on at least six positions, small enough that the file runs in a few seconds. Include `7lk/9/7G1/6R2/9/9/9/9/9 b - 1`, some positions where the discount applies, some where an interposition is worth its full price, and one with a strict distance of at least 7 if you can find it.
- Also check a position where `bounds()` is cut off: at any node budget, `lower` must not exceed the price and `upper` must not be below it.
- The patch is the one that `./gate.sh` checks. These changes to `src/price.rs` are also missed today, so choose positions that catch as many as you can: line 26 `||` to `&&`; line 40 `d - 2` to `d + 2` or `d / 2`; line 47 without `!`, or `d / 2`; line 82 `b - 1` to `b + 1` or `b / 1`; line 99 `&&` to `||`; line 121 `* 2` to `+ 2`. Say in your report which ones you believe cannot be caught and why.
- If the calculation and `bounds()` disagree on a position, check the calculation by hand. If you still believe `bounds()` is wrong, keep that position out of the file and describe it in your report.
