//! The note about a useless captured piece appears only when it is true.

use ayazume::parse;
use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::{is_mated, legal_moves};
use rust_tsume::piece::PieceKind;

fn setup(sfen: &str, prefix: &str, selected: &str) -> (Board, Move, Vec<Move>) {
    let root = parse(sfen, true).unwrap();
    let prefix = Move::from_usi(prefix).unwrap();
    let b = root.apply(prefix);
    let replies = legal_moves(&b);
    let selected = Move::from_usi(selected).unwrap();
    assert!(replies.contains(&selected));
    (b, selected, replies)
}

fn explain_text(sfen: &str, prefix: &str, selected: &str) -> String {
    let root = parse(sfen, true).unwrap();
    ayazume::why::explain(&root, prefix, selected, 3, 0).unwrap()
}

fn mating_drops(board: &Board, kind: PieceKind) -> Vec<Move> {
    legal_moves(board)
        .into_iter()
        .filter(|m| m.drop_kind == Some(kind) && is_mated(&board.apply(*m)))
        .collect()
}

fn captures_on(b: &Board, selected: Move) -> Vec<Move> {
    let after = b.apply(selected);
    legal_moves(&after)
        .into_iter()
        .filter(|m| m.to == selected.to && m.from.is_some())
        .collect()
}

fn claim_one_common(
    b: &Board,
    selected: Move,
    replies: &[Move],
    take: Move,
) -> Vec<(Move, Vec<Move>)> {
    let mut found = vec![];
    for &other in replies.iter().filter(|m| {
        m.to == selected.to
            && **m != selected
            && m.drop_kind.is_some()
            && m.drop_kind != selected.drop_kind
    }) {
        let alt = b.apply(other);
        if !legal_moves(&alt).contains(&take) {
            continue;
        }
        let after_take = alt.apply(take);
        let answers = legal_moves(&after_take);
        if answers.is_empty() {
            continue;
        }
        let kind = other.drop_kind.unwrap();
        let mut common = mating_drops(&after_take.apply(answers[0]), kind);
        for &reply in &answers[1..] {
            let drops = mating_drops(&after_take.apply(reply), kind);
            common.retain(|m| drops.contains(m));
        }
        if !common.is_empty() {
            found.push((other, common));
        }
    }
    found
}

fn claim_two_failures(b: &Board, selected: Move, take: Move) -> Vec<(Move, Vec<Move>)> {
    let check = b.apply(selected).apply(take);
    let kind = selected.drop_kind.unwrap();
    legal_moves(&check)
        .into_iter()
        .filter_map(|reply| {
            let drops = mating_drops(&check.apply(reply), kind);
            (!drops.is_empty()).then_some((reply, drops))
        })
        .collect()
}

#[test]
fn note_omitted_when_chosen_piece_allows_mate_after_reply() {
    const SFEN: &str = "9/9/9/8n/5+RN1k/9/8S/9/9 b lb 1";
    let (b, selected, replies) = setup(SFEN, "3e4c", "L*3e");
    let mut checked = false;
    for take in captures_on(&b, selected) {
        if claim_one_common(&b, selected, &replies, take).is_empty() {
            continue;
        }
        if claim_two_failures(&b, selected, take).is_empty() {
            continue;
        }
        checked = true;
    }
    assert!(
        checked,
        "expected a capture where claim 1 holds and claim 2 fails"
    );
    let text = explain_text(SFEN, "3e4c", "L*3e");
    assert!(!text.contains("一手詰はありません"), "{text}");
}

#[test]
fn note_shown_when_both_claims_hold_on_different_position() {
    const SFEN: &str = "9/9/8g/8n/5+RN1k/9/8S/9/9 b gb 1";
    let (b, selected, replies) = setup(SFEN, "3e4c", "B*3e");
    let kind = selected.drop_kind.unwrap();
    let mut checked = false;
    for take in captures_on(&b, selected) {
        if claim_one_common(&b, selected, &replies, take).is_empty() {
            continue;
        }
        let check = b.apply(selected).apply(take);
        let answers = legal_moves(&check);
        assert!(!answers.is_empty());
        for &reply in &answers {
            assert!(
                mating_drops(&check.apply(reply), kind).is_empty(),
                "unexpected {} drop mate after {}",
                kind.sfen_char(),
                reply.to_usi()
            );
        }
        checked = true;
    }
    assert!(checked, "expected a capture where both claims hold");
    let text = explain_text(SFEN, "3e4c", "B*3e");
    assert!(text.contains("角を打つ一手詰はありません"), "{text}");
}

#[test]
fn note_omitted_for_non_recapture_check() {
    const SFEN: &str = "9/9/9/8n/4BRN1k/9/8S/9/9 b Glg 1";
    let (b, selected, replies) = setup(SFEN, "5e3c", "L*2d");
    for take in captures_on(&b, selected) {
        assert!(claim_one_common(&b, selected, &replies, take).is_empty());
    }
    let text = explain_text(SFEN, "5e3c", "L*2d");
    assert!(!text.contains("一手詰はありません"), "{text}");
}

#[test]
fn note_omitted_for_non_drop_reply_at_interposition_square() {
    const SFEN: &str = "9/9/8g/9/4B3k/9/9/9/9 b l 1";
    let (_, selected, replies) = setup(SFEN, "5e3c", "L*2d");
    assert!(replies
        .iter()
        .any(|m| m.to == selected.to && m.from.is_some()));
    let text = explain_text(SFEN, "5e3c", "L*2d");
    assert!(!text.contains("一手詰はありません"), "{text}");
}
