//! Starts for works in which a promotion has to be declined. Chance hardly
//! ever brings one, so they are built backwards, from a position in which the
//! pawn in front of the king would mate if the piece beside it had promoted.
//! A pawn must not mate by a drop, so the move before has to decline.
use super::{
    diagram::{code, kind, promoted, stuck, Diagram, KING},
    dice::Dice,
    score::held_back,
    undo::earlier,
};
use rust_tsume::{
    board::Move,
    movegen::{checking_moves, is_uchifuzume},
    piece::PieceKind,
};

/// Such a position with the square of the piece, if this throw brings one.
pub fn trap(dice: &mut Dice) -> Option<(Diagram, usize)> {
    const OURS: [usize; 16] = [4, 4, 3, 3, 3, 2, 2, 2, 1, 1, 0, 0, 5, 6, 8, 12];
    let mut d = Diagram::empty();
    let king = dice.below(5) * 9 + 3 + dice.below(6);
    d.squares[king] = KING;
    // What promotion adds lies next to the piece, and has to matter next to
    // the king.
    let at = Diagram::near(king, 2, dice);
    let c = code([5, 5, 5, 6, 6, 6, 0, 0, 1][dice.below(9)], false);
    if d.squares[at] != 0 || stuck(c, at) || at > 26 && dice.below(4) > 0 {
        return None;
    }
    d.squares[at] = c;
    let (ours, guards) = (1 + dice.below(3), dice.below(5));
    d.scatter(king, &OURS, ours, guards, dice);
    d.hand[0] = 1;
    if dice.below(3) == 0 {
        d.hand[dice.below(5)] += 1;
    }
    let pawn = Move {
        from: None,
        to: king as u8 + 9,
        promote: false,
        drop_kind: Some(PieceKind::Pawn),
    };
    let mut other = d.clone();
    other.squares[at] = code(promoted(kind(c))?, false);
    let mates = is_uchifuzume(&other.board()?, pawn);
    (mates && checking_moves(&d.board()?).contains(&pawn)).then_some((d, at))
}

/// Everything two plies before such a position whose check declines the
/// promotion.
pub fn before(d: &Diagram, at: usize) -> Vec<Diagram> {
    let declines = |x: &super::undo::Step| {
        let b = x.diagram.board();
        x.check.to as usize == at && b.is_some_and(|b| held_back(&b, &x.check))
    };
    let all = earlier(d).into_iter().filter(declines);
    all.map(|x| x.diagram).collect()
}
