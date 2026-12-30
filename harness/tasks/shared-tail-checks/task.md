# Task: check that the shared tail certificate changes no answer

With `with_cache(true)`, `Search` may settle a position with `universal_tail()` in `src/mid.rs`: one proof that every block at the end of a mate can be taken with check, kept for all hands of the defender on the same board. That is only sound if every block square was tried, so the function first asks for a gold, silver, bishop or rook in hand, which can be dropped anywhere. The patch below removes that condition, and no test notices: under MidV3 the search then calls blocks futile that a knight, lance or pawn could never make, and reports lines that are not solutions.

Add a `#[test]` to `tests/oracle.rs` that solves each position with `with_cache(true)` and `with_cache(false)` and compares the results: the length, and the full set of lines with their surplus (`Lines` in that file). Without the cache the certificate is never used.

- Use the profiles MidV1, MidV2 and MidV3 for every position. The search must not be interrupted in any case.
- Include `8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nln 1` and `8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nlnsb 1`, both with a horizon of 3 and `explicit = true`. The patch changes both under MidV3.
- Add at least six more positions with a rook, lance or bishop that checks from a distance, so that blocks are possible. Let the hand of the defender differ: only pieces that cannot be dropped on every square (pawn, lance, knight), one that can, and an empty hand. At least three of them must have a mate within the horizon under MidV3, and at least one more must be changed by the patch.
- For `8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nln 1` also assert the length and the number of lines under MidV3 as written numbers. Explain in a comment, with one line in USI, a block that the patch wrongly calls futile and why it is not. Check that line by hand.
- The new test must finish in about five seconds in a release build.

If the results with and without the cache differ on a position in the unchanged code, leave it out of the file and describe it in your report.
