# Task: check the verdict on every block against the rule itself

`src/mid.rs` implements the MidV3 rule for futile blocks. `tests/mid3.rs` already holds a slow transcription of that rule (`reference`, `defender`, `futile`, `returns`), but uses it only to compare the length of ten small positions. `mid::classify_profile()` also reports the allowance at a position and a verdict for each block, and nothing independent checks those. Nine wrong changes to `src/mid.rs` pass all tests. Add a test that catches them.

Add a function that computes the same report from the transcription, and a test that compares it with `classify_profile(&b, line, max, budget, Generator::Staged, Profile::MidV3)`:

- Play `line` from `b`. All boards of the line, from the root to the position `p` being classified (defender to move), are on the path. `h = max - number of moves in line`.
- The allowance starts as the longest non-block defence at `p`, counted from `p`; `None` if one of them is not mated within `h`; 0 if there is none. It is then raised by the shortest block that outlasts it and is not futile, until no block raises it, as `defender` does. Blocks that remain without a length within `h` do not change the result: the report still gives the allowance.
- With the final allowance `d`: `Within` if the mate after the block takes at most `d` plies counted from `p`, otherwise `Collapsed` if the block is futile at `d`, otherwise `Extends`. If the allowance is `None`, every verdict is `Unknown`. The move inside `Collapsed` need not be compared.
- One thing is missing in the transcription. When a line is given, a block is also futile if the attacker can force any board of that line up to and including `p`, not only the board just before the block. This holds for blocks deeper in the tree as well. See `origins()` in `src/mid.rs` and the comment at the top of that file. Give the existing functions a parameter for the number of given boards. Their results without a given line must not change.
- Write this from the rule. Do not call `ayazume` for any part of the expected value, and do not copy the bounded search of `src/mid.rs`.

Compare all of these. They are parsed with `explicit = true`; `max` is 7 for the first group and 5 for the second.

```
7k1/5+L3/7gS/9/7n1/3+B3N1/2l2p3/4p4/9 b Ppb 1      6f7f
7k1/5+L3/7gS/9/4+B4/3l3N1/5p3/9/9 b Pn 1           5e6e
7k1/5+L3/7gS/9/4+B4/3l3N1/5p3/9/9 b Lp 1           1c1b 2a1b L*1e
6k2/4+L4/7S1/6g2/3+B5/2l3N2/4p4/9/9 b Pp 1         6e7e
6k2/4+L4/7S1/5g3/3+B3N1/2l6/4p4/9/9 b P2p 1        6e7e
7k1/3L1+L3/7gS/9/9/3l+B2N1/5p3/9/9 b - 1           5f6e 2a1a 6e6f

6ks1/2B5G/6G2/6GP1/9/3+R5/9/9/9 b Pr 1             6f6a
8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Pg 1                 7f7a
8k/9/7G1/6R2/9/9/9/9/9 b 2P2p 1                    3d3a+
6k2/2B3s1G/6G2/6GP1/9/1+p1+R5/9/9/9 b pl 1         6f6a
6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b p 1             1b2a 3b2a 6f6a
6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b Lp 1            1b2b 3a4a 3c3b
4+P1s2/6S1k/6B2/5g3/5G3/4+R4/9/9/3+N5 b PNpls 1    P*1c 1b1c 5f1f
8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nlnsb 1              7f7a N*5a 7a5a+
```

Also extend the comparison of lengths (`search_agrees_with_the_rule`) with these three, `explicit = true`, `max` 7. MidV3 finds no mate within 7 plies there.

```
7k1/5+L3/7gS/9/7n1/3+B3N1/2l2p3/4p4/9 b Np 1
7k1/5+L3/7gS/9/8n/3+B3N1/2l2p3/L3p4/9 b p 1
7k1/5+L3/7gS/9/4+B4/3l+P2N1/5p3/9/9 b 2p 1
```

Your test must fail for each of these nine changes to `src/mid.rs`, not only for the patch below. Try each one in turn, and restore the file afterwards.

1. `returns`: `self.win(&next, limit - 1)` to `limit + 1` (this is the patch)
2. `returns`: `|| block && self.capture(...)` to `|| block || self.capture(...)`
3. `allowance`: `d > 0 && self.win(&child, d - 1)` to `d >= 0 && ...`
4. `allowance`: `self.win(&child, d - 1)` to `d + 1`
5. `allowance`: `(d + 2..=h)` to `(d - 2..=h)`
6. `allowance`: `(d + 2..=h)` to `(d * 2..=h)`
7. `allowance`: `self.win(&b.apply(m), w - 1)` to `w + 1`
8. `baseline`: `self.win(&child, depth - 1)` to `depth / 1`
9. `classify_profile`: `max - moves.len() as u16` to `max / moves.len() as u16`

For 3 and 6 the subtraction can wrap around, so the changed program may only run out of its budget. That counts as caught if your comparison then fails; use a budget that the real program stays well below, and assert that `visits` stayed below it.

- Fail with a message that names the position, the line and the block.
- Change `tests/mid3.rs` only. Existing positions and assertions must stay.
- The file must finish in about 15 seconds in a release build. Tests that are slow without optimizations carry `#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]`, as others in the file do.
- If the transcription and the program disagree on the unchanged code, first check your work against the comments in `src/mid.rs`. If you still think that the program is wrong, leave that position out and report the position, the block, both results and a line that shows who is right.
