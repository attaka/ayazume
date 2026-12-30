# Task: test the limits of the proof file format

`src/evidence.rs` writes a mate as text (`encode`) and rebuilds it from text (`decode`, `verify`). Both stop at `MAX_DEPTH` = 256 plies and `MAX_BYTES` = 16 MiB, so that a hostile file cannot exhaust the stack or the memory. No test touches these limits: the wrong changes below pass everything. Fill `tests/evidence.rs`, which is empty at the start.

The checker does not forbid repeated positions, so a long proof is easy to build by hand: a position where every check leaves the king exactly one reply and that comes back after a few plies, and a mate that is possible from it at any time. Build the `ProofDag` (`rust_tsume::proof`) with `add_attack` and `add_defend`, and write the text of such a proof with a small function of your own, so that `decode` can be tested on text that `encode` refuses.

Tests to write:

1. A proof of 255 plies is encoded, has the text your own function gives, and `decode` returns the bound 255 and a DAG that encodes to the same text.
2. A proof of 257 plies: `encode` and `decode` both return `None`, although the node budget is ample.
3. `encode` also accepts a root where the defender is to move. A proof whose mate is 256 plies below such a root is encoded, one 258 plies below is not.
4. A proof larger than 16 MiB: `encode` returns `None` for a DAG that shares nodes and unrolls to more than that, and `decode` returns `None` for its text. For this use a position where the king has two replies and both lead back, so that the text doubles every few plies. It may be 20 MiB, not much more. Show that the size is the reason: a slightly shallower proof of the same shape, below the limit, is accepted by both.
5. Budgets: the exact number of nodes is enough and one less is not, for `encode` and for `decode`.

Your tests must fail for each of these changes to `src/evidence.rs`. Try them in turn and restore the file afterwards.

- `encode`, first line of `visit`: `||` to `&&` (this is the patch); `d > MAX_DEPTH` to `d == MAX_DEPTH` and to `d >= MAX_DEPTH`; `out.len() > MAX_BYTES` to `out.len() == MAX_BYTES`
- `encode`: `d + 1` to `d * 1` below an attack; `d + 1` to `d - 1` and to `d * 1` below a defence
- `decode`: `d + 1` to `d - 1` below a defence; `proof.len() > MAX_BYTES` to `proof.len() == MAX_BYTES`

Two changes cannot be caught and need no test: `d > MAX_DEPTH` to `==` or `>=` in `decode`, because an attack at ply 256 can never be completed.

Say in a comment for each position why the king has only the replies you claim. The file must finish in about ten seconds in a release build; tests that are slow without optimizations carry `#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]`.
