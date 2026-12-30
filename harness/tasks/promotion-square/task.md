# Task: test that a piece promoted early is followed through later moves

`change()` in `src/pvs/promotion.rs` promotes a piece earlier than the given line does, then follows that piece with `square` until the two lines reach the same position. The patch below stops updating `square`, so the piece is lost after its next move. No current test notices.

Add a test to `tests/promotion.rs` that passes on the real code and fails with the patch.

- The bug shows only when the same piece moves three times within the five-ply window: at `i`, `i + 2` and `i + 4`, with its original promotion at `i + 4`.
- Call `promotion_seeds`. Do not copy the implementation into the test.
- The position must be a legal tsume position and every defence in the line must be legal.
- Assert that the exact transposed line is among the seeds. Say in a one-line comment which piece moves three times and where the lines meet.
- You may search for a position with a scratch test file, which you delete afterwards.
