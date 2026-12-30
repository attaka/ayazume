# Task: show leftover pieces and name the undecided replies in `--why-defense`

`explain()` in `src/why.rs` compares every reply to a check. It says that another reply lasts as long without naming it, and it hides that a reply may only lead to mates that leave the attacker with pieces in hand (駒余り). Such a reply is not a proper variation.

Change the report as follows. Everything else stays as it is.

1. For a reply with `Outcome::Found`, append `（駒余りなし{A}手順、駒余り{B}手順）` to its row. A counts the lines in `Solution::lines` with `surplus == 0` and B the others. As the example, show the first line with `surplus == 0`, or the first line if there is none.
2. When other replies last as long as the chosen one, name them in the order of the rows: `同じ5手まで抵抗する別の応手があります：△2一玉（駒余りなし）、△3一玉（駒余りのみ）。` Use `駒余りなし` if A > 0, `駒余りのみ` if A = 0, and `駒余り未確認` if the lines were not listed completely.
3. When it is undecided whether the chosen reply is the only longest one, add the replies that prevent a decision after the existing sentence, on the same line: `この探索では最長の応手が一つかどうかは未確定です。判定できない応手：△1一玉（反復）、△1二玉（7手以内には詰まない）。` The reasons are `反復`, `{max}手以内には詰まない` and `探索予算切れ`. List the chosen reply only if its own length is unknown.

The commas in these lists are `、`. `tests/why.rs` states the expected behaviour and fails now. Do not edit it.
