# Task: catch a price that also discounts checks which capture nothing

`tests/price.rs` compares `price::bounds()` with a slow calculation of the same value, `Calc`. The patch below changes line 99 of `src/price.rs` from `&&` to `||`: after an interposition, any check by a piece on the board becomes a candidate for the discount, even if it does not capture the interposed piece. That breaks the rule, and the eleven positions in the file do not notice. Add positions that do.

- Existing lines in the file must stay as they are, so add a new `#[test]` function with its own list of positions. Reuse `Calc`; do not change it and do not copy it.
- In at least one position the attacker's cheapest line must answer an interposition with a check that captures nothing. In another, a rightful discount must apply as well.
- For each position assert the strict distance and the price from `Calc`, and `lower` and `upper` from `bounds()`, all against numbers written in the test, as `bounds_match_the_independent_price` does.
- Above each position, write one short comment with the line that decides the price, in USI, and what the patch would wrongly make free. Check that line by hand; do not only copy the output of the program.
- The whole file must still run in about five seconds in a release build.

The positions below are all changed by the patch, and `Calc` finishes each of them quickly. All are parsed with `explicit = true`. The columns are strict distance, price and the price with the patch. Choose six to eight of them, including at least two with a price below the strict distance and at least one of distance 5 whose price is also 5. Prefer lines you can explain in one sentence. You do not need to search for more.

| position | strict | price | patched |
|---|---:|---:|---:|
| `8k/6+SP1/7R1/9/9/9/9/9/9 b pl 1` | 3 | 3 | 2 |
| `8k/9/7G1/6R2/9/9/9/9/9 b pl 1` | 3 | 3 | 2 |
| `k8/9/1+S7/2R6/9/9/9/9/9 b ps 1` | 3 | 3 | 2 |
| `6+B1k/9/4R4/9/9/9/9/9/9 b ps 1` | 3 | 3 | 2 |
| `9/9/6+P1k/6GP1/9/6+R2/9/9/9 b Np 1` | 3 | 3 | 2 |
| `7lk/6G2/9/7L1/9/9/9/9/9 b l 1` | 5 | 5 | 4 |
| `7pk/8p/6G2/6R+R1/9/9/9/9/9 b s 1` | 5 | 5 | 4 |
| `3k5/2p6/4G+P3/9/R8/9/9/9/9 b pl 1` | 5 | 5 | 4 |
| `7ps/8k/9/7G1/6R2/6R2/9/9/9 b n 1` | 5 | 4 | 3 |
| `8k/9/4+B2+S1/9/4+R4/9/9/9/9 b pl 1` | 5 | 4 | 3 |
| `4k4/9/R3SPR2/9/9/9/9/9/9 b pl 1` | 5 | 4 | 3 |
| `7k1/8g/5GS2/3R5/9/9/9/9/9 b ps 1` | 7 | 6 | 5 |
| `5S1k1/9/6+P2/9/5R3/9/9/9/9 b pl 1` | 7 | 6 | 5 |

To find the deciding line, a scratch test may print every capture, strict value and price along a line. Delete it before you finish. Two other changes to `src/price.rs` are missed as well (line 40 `d - 2` to `d + 2`, line 121 `* 2` to `+ 2`); leave them alone.

If `Calc` and `bounds()` disagree on a position in the unchanged code, keep it out of the file and describe it in your report.
