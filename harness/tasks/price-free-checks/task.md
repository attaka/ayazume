# Task: catch a price that also discounts checks which capture nothing

`tests/price.rs` compares `price::bounds()` with a slow calculation of the same value, `Calc`. The patch below changes line 99 of `src/price.rs` from `&&` to `||`: after an interposition, any check by a piece on the board becomes a candidate for the discount, even if it does not capture the interposed piece. That breaks the rule, and the eleven positions in the file do not notice. Add positions that do.

- Existing lines in the file must stay as they are, so add a new `#[test]` function with its own list of positions. Reuse `Calc`; do not change it and do not copy it.
- Give at least five positions where the patch lowers the price, with at least two different strict distances. In at least one of them the attacker's cheapest line must answer an interposition with a check that captures nothing. In another, some discount must still apply, so that the price is below the strict distance.
- For each position assert the strict distance and the price from `Calc`, and `lower` and `upper` from `bounds()`, all against numbers written in the test, as `bounds_match_the_independent_price` does.
- Above each position, write one short comment with the line that decides the price, in USI, and what the patch would wrongly make free. Check that line by hand; do not only copy the output of the program.
- The whole file must still run in about five seconds in a release build.

How to find positions: put a bare king near the edge, a rook, dragon, bishop or horse at a distance so that interpositions are possible, and two to four attacking pieces nearby. About one in fifty positions of this kind that have a price of at most 5 shows the difference, so a small random search in a scratch test finds many quickly. Delete the scratch file before you finish. Prefer positions with few pieces.

Two more changes to `src/price.rs` are missed: line 40 `d - 2` to `d + 2`, and line 121 `* 2` to `+ 2`. A random search over 600,000 positions found none where they matter. Do not repeat that search. After the main part is done, think about which structure would be needed, and if you can build such a position, add it to the same test. Otherwise say in your report what is needed or why it cannot exist.

If `Calc` and `bounds()` disagree on a position in the unchanged code, keep it out of the file and describe it in your report.
