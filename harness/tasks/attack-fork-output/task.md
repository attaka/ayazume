# Task: show the equal choices of the attacker in the enumeration

The enumeration prints every position where several replies of the defender are equally long (`equal_replies=...` and one `reply=...` line for each, from `Solution::forks()`). The library also knows where the attacker has several equally short moves, `Solution::attacks()` in `src/variations.rs`, but the command only prints how many such positions there are (`attack_forks`). Print them too, in `src/main.rs`.

After all `equal_replies` and `reply` lines and before the first `candidate` or `surplus-line`, print for each entry of `attacks()`, in its order, one line and then one line for each of its moves, in order:

```
equal_attacks=2 clean_attacks=1 promotion_only=false ply=3 prefix=S*1b 1a1b
attack=1d2c+ clean_lines=3 surplus_lines=0 hidden_lines=0
```

- `clean_attacks` counts the moves with at least one clean line. `ply` is the ply of the move, so 1 for the root, where `prefix=` is followed by nothing.
- `Reply` has the counts for the second line, as for the replies. If the two blocks of code become nearly the same, share what they have in common.
- No other line of the output may change.
- `tests/attack_output.rs` must pass.
- `README.md`: in the section 「変同を調べる」, add one bullet in Japanese, in the style of the bullets there. It says what the two lines mean, that these are choices of the attacker at equal length and so 余詰 or 非限定 and never counted as 変同, and that `promotion_only=true` marks moves that differ only in promotion. Do not claim that the program decides whether a choice is 余詰 or 非限定.
