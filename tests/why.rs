//! The comparison of replies names the ones that tie or stay undecided, and
//! tells the mates that use every piece from those that leave some in hand.
use ayazume::{parse, why::explain, Generator, Outcome, Profile, Search};
use rust_tsume::movegen::legal_moves;

const MANY: &str = "8k/9/9/7SB/9/9/9/9/9 b 2S 1";
const BLOCKS: &str = "9/9/np7/p6R1/1k7/6R2/2L6/9/9 b p 1";

/// The line that reports one reply.
fn row<'a>(text: &'a str, usi: &str) -> &'a str {
    let key = format!("({usi})");
    text.lines().find(|l| l.contains(&key)).expect(usi)
}

#[test]
fn counts_optimal_lines_by_surplus_for_each_reply() {
    let root = parse(MANY, false).unwrap();
    for prefix in ["S*1b", "S*1b 1a2b 1b2c", "S*1b 1a1b 1d2c+"] {
        let mut b = root.clone();
        for usi in prefix.split_whitespace() {
            let m = legal_moves(&b).into_iter().find(|m| m.to_usi() == usi);
            b = b.apply(m.unwrap());
        }
        let replies = legal_moves(&b);
        for m in &replies {
            let text = explain(&root, prefix, &replies[0].to_usi(), 5, 200000).unwrap();
            let line = format!("{prefix} {}", m.to_usi());
            let (Outcome::Found(s), ..) =
                Search::new(&root, Profile::TailV1, Generator::Replay, 200000)
                    .after(&root, &line, 5)
                    .unwrap()
            else {
                panic!("{line}")
            };
            let clean = s.lines.iter().filter(|l| l.surplus == 0).count();
            let note = format!(
                "（駒余りなし{clean}手順、駒余り{}手順）",
                s.lines.len() - clean
            );
            let shown = row(&text, &m.to_usi());
            assert!(shown.contains("5手詰の一例　"), "{shown}");
            assert!(shown.ends_with(&note), "{shown} / {note}");
        }
    }
}

#[test]
fn example_uses_every_piece_when_such_a_line_exists() {
    // After 1a2b the first optimal line in USI order leaves a silver in hand.
    let root = parse(MANY, false).unwrap();
    let text = explain(&root, "S*1b", "1a1b", 5, 200000).unwrap();
    for (usi, count) in [("1a1b", 3), ("1a2b", 3)] {
        let shown = row(&text, usi);
        let example = shown.split('　').nth(2).unwrap();
        let example = example.split('（').next().unwrap();
        assert_eq!(example.matches(['▲', '△']).count(), count, "{shown}");
        // Two silvers in hand: one was dropped on 1b, the other must follow.
        assert_eq!(example.matches("銀打").count(), 1, "{shown}");
    }
}

#[test]
fn names_every_reply_that_lasts_as_long() {
    let root = parse(MANY, false).unwrap();
    let last = |defense| {
        let text = explain(&root, "S*1b 1a2b 1b2c", defense, 5, 200000).unwrap();
        text.lines().last().unwrap().to_owned()
    };
    assert_eq!(
        last("2b1a"),
        "同じ5手まで抵抗する別の応手があります：△2一玉（駒余りなし）、△3一玉（駒余りのみ）。"
    );
    assert_eq!(
        last("2b3a"),
        "同じ5手まで抵抗する別の応手があります：△1一玉（駒余りなし）、△2一玉（駒余りなし）。"
    );
}

#[test]
fn names_a_reply_that_outlasts_the_limit() {
    // The king move loses in 3 plies, four of the blocks in 5.
    let root = parse(BLOCKS, true).unwrap();
    let text = explain(&root, "2d2e", "8e8d", 5, 200000).unwrap();
    assert!(text.ends_with(
        "この探索では最長の応手が一つかどうかは未確定です。判定できない応手：△3五歩打（5手以内には詰まない）。\n"
    ), "{text}");
    let text = explain(&root, "2d2e", "P*3e", 5, 200000).unwrap();
    assert!(text.contains("5手以内の詰みを防ぐ唯一の応手は△3五歩打です。"));
    assert!(!text.contains("判定できない応手"), "{text}");
}

#[test]
fn names_undecided_replies_with_the_reason() {
    // A reply back to the first position is not compared at all.
    let rook = parse("8k/9/9/7R1/9/9/9/9/9 b - 1", true).unwrap();
    let text = explain(&rook, "2d1d 1a2a 1d2d", "2a3a", 7, 200000).unwrap();
    assert!(text.ends_with(
        "判定できない応手：△1一玉（反復）、△1二玉（7手以内には詰まない）、△3二玉（7手以内には詰まない）。\n"
    ), "{text}");

    let root = parse(BLOCKS, true).unwrap();
    let mut mixed = false;
    for nodes in 0..60 {
        let text = explain(&root, "2d2e", "8e8d", 7, nodes).unwrap();
        let want: Vec<_> = text
            .lines()
            .filter(|l| l.contains("未確定（探索予算切れ）"))
            .map(|l| format!("{}（探索予算切れ）", l.split(' ').next().unwrap()))
            .collect();
        // Running out while listing the lines still leaves an exact length.
        mixed |= !want.is_empty() && text.contains("手順列挙は未完");
        if !want.is_empty() {
            let named = format!("判定できない応手：{}。\n", want.join("、"));
            assert!(text.ends_with(&named), "{nodes}: {text}");
        }
        assert!(!text.contains("唯一"), "{nodes}: {text}");
    }
    assert!(mixed);
}
