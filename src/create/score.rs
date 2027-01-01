//! How near a work comes to prize works in what makes them hard to solve.
//! The goals are averages over prize works, and the weights follow how well
//! each feature tells them from works made without a score.
use super::{
    diagram::{kind, Diagram},
    judge::{Judge, Work},
};
use rust_tsume::{
    board::{file_of, rank_of, Board, Move},
    movegen::{checking_moves, is_attacked, legal_moves},
    piece::{Color, PieceKind},
};

/// Averages are per check of the line, counts per work.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Features {
    /// Positions looked at to find the mate, as a power of two.
    pub solve: f32,
    /// The same for the check of each turn that is hardest to refuse.
    pub refute: f32,
    pub defences: f32,
    pub checks: f32,
    /// Checks a solver would sooner try than the right one.
    pub rank: f32,
    /// How often the right check is the first a solver would try.
    pub naive: f32,
    /// Value of the pieces given up, 1 for a pawn and 3.5 for a rook.
    pub given: f32,
    pub far: f32,
    pub blocks: f32,
    pub captures: f32,
    pub sacrifices: usize,
    pub unpromoted: usize,
    pub pieces: usize,
    pub hand: usize,
    pub promoted: usize,
}

pub fn mover(b: &Board, m: &Move) -> PieceKind {
    let from = || b.squares[m.from.unwrap() as usize].unwrap().kind;
    m.drop_kind.unwrap_or_else(from)
}

fn value(k: PieceKind) -> f32 {
    match k {
        PieceKind::Rook | PieceKind::Dragon => 3.5,
        PieceKind::Bishop | PieceKind::Horse => 3.0,
        PieceKind::Gold | PieceKind::Silver => 2.0,
        PieceKind::Knight | PieceKind::Lance => 1.5,
        _ => 1.0,
    }
}

pub fn in_zone(m: &Move) -> bool {
    m.from.is_some_and(|s| rank_of(s) < 3 || rank_of(m.to) < 3)
}

/// A move whose promotion would only add to what the piece can do.
pub fn held_back(b: &Board, m: &Move) -> bool {
    let free = matches!(
        mover(b, m),
        PieceKind::Pawn | PieceKind::Lance | PieceKind::Bishop | PieceKind::Rook
    );
    free && !m.promote && in_zone(m)
}

/// How soon would a hasty solver try this check? Taking, promoting, standing
/// guarded and near look good, and losing the piece for nothing looks bad.
fn appeal(b: &Board, m: &Move, king: u8) -> f32 {
    let worth = |k: PieceKind| match k {
        PieceKind::Rook | PieceKind::Dragon => 7.0,
        PieceKind::Bishop | PieceKind::Horse => 6.0,
        PieceKind::Knight | PieceKind::Lance => 3.0,
        PieceKind::Pawn | PieceKind::King => 1.0,
        _ => 4.0,
    };
    let piece = worth(mover(b, m));
    let after = b.apply(*m);
    let loose = is_attacked(&after, m.to, Color::White);
    let held = is_attacked(&after, m.to, Color::Black);
    let mut v = -0.2 * apart(king, m.to) as f32;
    if let Some(taken) = b.squares[m.to as usize] {
        v += 2.0 + 0.5 * worth(taken.kind);
    }
    if held {
        v += 2.0;
    }
    v -= match (loose, held) {
        (false, _) => 0.0,
        (true, true) => 0.3 * piece,
        (true, false) => 1.0 + 0.6 * piece,
    };
    if m.promote {
        v += 1.5;
    }
    if held_back(b, m) {
        v -= 3.0;
    }
    v
}

pub fn apart(a: u8, b: u8) -> i32 {
    let files = (file_of(a) - file_of(b)).abs();
    files.max((rank_of(a) - rank_of(b)).abs())
}

/// Everything but the two searches.
pub fn features(w: &Work) -> Features {
    let turns = w.plies().div_ceil(2) as f32;
    let mut f = Features::default();
    for (i, (b, m)) in w.at.iter().zip(&w.line).enumerate() {
        let took = b.squares[m.to as usize].is_some();
        if i % 2 == 1 {
            f.defences += legal_moves(b).len() as f32 / turns;
            let king = m.from.is_some() && m.from == b.king_sq(Color::White);
            f.blocks += (!took && !king) as u8 as f32 / turns;
            continue;
        }
        let king = b.king_sq(Color::White).unwrap();
        let checks = checking_moves(b);
        let own = appeal(b, m, king);
        let better = checks
            .iter()
            .filter(|c| *c != m && appeal(b, c, king) > own)
            .count();
        f.checks += checks.len() as f32 / turns;
        f.rank += better as f32 / turns;
        f.naive += (better == 0) as u8 as f32 / turns;
        f.captures += took as u8 as f32 / turns;
        if !took && w.line.get(i + 1).is_some_and(|r| r.to == m.to) {
            f.sacrifices += 1;
            f.given += value(mover(b, m)) / turns;
        }
        let slides = matches!(
            m.drop_kind,
            Some(PieceKind::Rook | PieceKind::Bishop | PieceKind::Lance)
        );
        f.far += (slides && apart(king, m.to) > 1) as u8 as f32 / turns;
        f.unpromoted += held_back(b, m) as usize;
    }
    (f.pieces, f.hand, f.promoted) = count(&w.diagram);
    f
}

/// Pieces on the board, in hand, and promoted to move like a gold.
fn count(d: &Diagram) -> (usize, usize, usize) {
    let golden = |&&c: &&u8| c != 0 && (8..12).contains(&kind(c));
    (
        d.pieces(),
        d.hand.iter().map(|&n| n as usize).sum(),
        d.squares.iter().filter(golden).count(),
    )
}

/// The two searches: how much there is to see to find the mate, and to refuse
/// the wrong check of each turn that takes the most.
pub fn measure(judge: &mut Judge, w: &Work, f: &mut Features) {
    let bits = |n: u64| (n as f32 + 1.0).log2();
    f.solve = bits(judge.effort(&w.at[0], 30_000));
    f.refute = 0.0;
    let turns = w.plies().div_ceil(2) as f32;
    for ply in (0..w.plies()).step_by(2) {
        let mut most = 0;
        for check in checking_moves(&w.at[ply]) {
            if check == w.line[ply] {
                continue;
            }
            let b = w.at[ply].apply(check);
            let mut spent = 0;
            for reply in legal_moves(&b) {
                let (n, mated) = judge.look(&b.apply(reply), 8_000);
                spent += n;
                if !mated {
                    break;
                }
            }
            most = most.max(spent);
        }
        f.refute += bits(most) / turns;
    }
}

/// `equal` counts other best defences, and `last` other mates on the last
/// move. Every goal counts up to a little over its full weight, so that no
/// single feature can make up for the others.
pub fn score(f: &Features, plies: usize, equal: usize, last: usize) -> f32 {
    let goal = |x: f32, goal: f32| (x / goal).min(1.15);
    let crowd = f.pieces as f32 - 7.0 - plies as f32 / 4.0;
    1.5 * goal(f.solve, 13.0)
        + goal(f.refute, 13.0)
        + goal(f.defences, 6.0)
        + goal(f.checks, 10.5)
        + goal(f.rank, 4.0)
        + 0.4 * goal(f.hand as f32, 2.5)
        + 0.3 * goal(f.given, 1.0)
        + 0.6 * f.far.min(0.5)
        + 0.8 * f.blocks.min(0.5)
        + 0.3 * f.unpromoted.min(2) as f32
        - 0.6 * f.naive
        - f.captures
        - 0.5 * last as f32
        - 0.35 * equal.min(4) as f32
        - 0.08 * crowd.max(0.0)
        - 0.08 * f.promoted as f32
}
