//! The pawn-drop-mate note appears only when its stated reason holds.

use ayazume::{parse, why::explain};
use rust_tsume::{
    board::{Board, Move},
    movegen::{legal_moves, piece_attacks_square},
};

const FALSE_NOTE: &str = "5B3/6+R2/8S/4R4/8k/9/7G1/9/9 b Pbl 1";

fn play(root: &Board, prefix: &str) -> Board {
    let mut b = root.clone();
    for token in prefix.split_whitespace() {
        let mv = legal_moves(&b)
            .into_iter()
            .find(|m| m.to_usi() == token)
            .unwrap();
        b = b.apply(mv);
    }
    b
}

#[test]
fn note_is_omitted_when_the_escape_is_not_attacked_by_the_capturing_piece() {
    let root = parse(FALSE_NOTE, false).unwrap();
    let b = play(&root, "5d5e");
    let block = legal_moves(&b)
        .into_iter()
        .find(|m| m.to_usi() == "B*3e")
        .unwrap();
    let after = b.apply(block);
    let take = Move::from_usi("3b3e").unwrap();
    assert!(legal_moves(&after).contains(&take));
    let drawn = after.apply(take);
    let piece = drawn.squares[block.to as usize].unwrap();
    let d = Move::from_usi("L*2e").unwrap();
    assert!(legal_moves(&drawn).contains(&d));
    let direct = b.apply(d);
    let indirect = drawn.apply(d);
    let p = Move::from_usi("P*1f").unwrap();
    assert!(legal_moves(&direct).contains(&p));
    let escapes = legal_moves(&direct.apply(p));
    assert_eq!(escapes.len(), 1, "{escapes:?}");
    assert_eq!(escapes[0].from, b.king_sq(b.turn));
    assert_eq!(escapes[0].to_usi(), "1e1d");
    assert!(!piece_attacks_square(
        &indirect,
        block.to,
        piece,
        escapes[0].to
    ));

    let text = explain(&root, "5d5e", "B*3e", 5, 100_000).unwrap();
    assert!(!text.contains("打歩詰"), "{text}");
}

#[test]
fn note_is_omitted_when_any_other_condition_fails() {
    let cases = [
        // 4c1c is a checking board move, but it does not capture the block.
        ("7R1/9/5+R3/9/7pk/9/5B1G1/9/9 b Png 1", "2a1a", "N*1b"),
        // 2f2e is a reply made by a board move, not a drop.
        (
            "9/4n3s/2r4pg/6P1n/4B+RN1k/6pg1/8S/9/P8 b Pb2g2sn4l13p 1",
            "3e4c",
            "B*3e",
        ),
        // After the capture, the pawn drop leaves the attacker in check.
        ("9/9/5K1SS/4R1+R2/8k/9/9/6B2/9 b Pbg 1", "5d5e", "G*3e"),
        // There are two escapes, and only the first is attacked.
        (
            "9/4n3s/2r4pg/6P1n/5+RN1k/6p2/9/6B2/P8 b Pb3g2sn4l13p 1",
            "3e4c",
            "B*3e",
        ),
    ];
    for (sfen, prefix, selected) in cases {
        let root = parse(sfen, false).unwrap();
        let text = explain(&root, prefix, selected, 5, 100_000).unwrap();
        assert!(!text.contains("打歩詰"), "{sfen}\n{text}");
    }
}

#[test]
fn explain_requires_an_attack_prefix_and_two_remaining_plies() {
    let root = parse(FALSE_NOTE, false).unwrap();
    let err = explain(&root, "5d5e B*3e", "B*3e", 5, 100_000).unwrap_err();
    assert!(err.contains("王手までの手順"), "{err}");
    for max in [1, 2] {
        let err = explain(&root, "5d5e", "B*3e", max, 100_000).unwrap_err();
        assert!(err.contains("王手までの手順"), "{err}");
    }
    let text = explain(&root, "5d5e", "B*3e", 3, 100_000).unwrap();
    assert!(!text.contains("打歩詰"), "{text}");
}
