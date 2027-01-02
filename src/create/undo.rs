//! Two plies back: every position from which a check and a reply lead here.
use super::diagram::{code, kind, piece, promoted, stuck, theirs, Diagram, KINDS, THEIRS};
use rust_tsume::{
    board::{Board, Move, STANDARD_PIECE_TOTALS},
    movegen::{is_attacked, piece_destinations},
    piece::{Color, Piece},
};

/// A position two plies back, and the plies from there.
pub struct Step {
    pub diagram: Diagram,
    pub check: Move,
    pub reply: Move,
    /// How much more often than a plain check these plies should be tried,
    /// by what a solver would remember of them.
    pub weight: f32,
}

/// Giving up the piece, a block, a check from behind and a promotion
/// declined are rare among all moves, and what good works are made of.
fn weight(check: &Move, was: u8, opened: bool, reply: &Move, taken: bool, king: usize) -> f32 {
    let major = matches!(kind(was), 5 | 6 | 12 | 13);
    let declined = matches!(kind(was), 0 | 1 | 5 | 6)
        && !check.promote
        && check
            .from
            .is_some_and(|s| in_zone(was, s as usize, check.to as usize));
    let block = !taken && reply.from != Some(king as u8);
    let mut w = 1.0;
    if taken {
        w += if major { 4.0 } else { 2.0 };
    }
    if block {
        w += 3.0;
    }
    if opened {
        w += 3.0;
    }
    if declined {
        w += 2.0;
    }
    w
}

/// Empty squares from which a piece could have come to `to`. Moves are
/// reversible for a piece of the other colour.
fn origins(b: &Board, to: usize, of: u8) -> impl Iterator<Item = usize> + '_ {
    let Piece { kind, color } = piece(of);
    let back = Piece {
        kind,
        color: color.opp(),
    };
    piece_destinations(b, to as u8, back)
        .into_iter()
        .map(usize::from)
        .filter(|&s| b.squares[s].is_none())
}

/// What a piece may have been before its last move: itself, or the piece that
/// promoted to it.
fn before(c: u8) -> impl Iterator<Item = (u8, bool)> {
    let plain = (0..7).find(|&k| promoted(k) == Some(kind(c)));
    std::iter::once((c, false)).chain(plain.map(|k| (code(k, theirs(c)), true)))
}

/// Could the move from `s` to `to` promote?
fn in_zone(c: u8, s: usize, to: usize) -> bool {
    let depth = |s: usize| if theirs(c) { 8 - s / 9 } else { s / 9 };
    depth(s) < 3 || depth(to) < 3
}

fn step(from: usize, to: usize, promote: bool) -> Move {
    Move {
        from: Some(from as u8),
        to: to as u8,
        drop_kind: None,
        promote,
    }
}

fn drop(kind: usize, to: usize) -> Move {
    Move {
        from: None,
        to: to as u8,
        drop_kind: Some(KINDS[kind]),
        promote: false,
    }
}

/// The positions before a reply that led to `d`, with the square of the piece
/// it took, if it took one.
fn replies(d: &Diagram) -> Vec<(Diagram, Move, Option<usize>)> {
    let used = d.used();
    let spare: Vec<usize> = (0..7)
        .filter(|&k| used[k] < STANDARD_PIECE_TOTALS[k])
        .collect();
    let mut out = vec![];
    for to in (0..81).filter(|&s| theirs(d.squares[s])) {
        let c = d.squares[to];
        let mut lifted = d.clone();
        lifted.squares[to] = 0;
        if kind(c) < 7 {
            out.push((lifted.clone(), drop(kind(c), to), None));
        }
        let Some(b) = lifted.raw() else { continue };
        for (was, promote) in before(c) {
            for from in origins(&b, to, was) {
                if promote && !in_zone(was, from, to) || stuck(was, from) {
                    continue;
                }
                let mv = step(from, to, promote);
                let mut back = lifted.clone();
                back.squares[from] = was;
                out.push((back.clone(), mv, None));
                for &k in &spare {
                    for k in [Some(k), promoted(k)].into_iter().flatten() {
                        let taken = code(k, false);
                        if !stuck(taken, to) {
                            let mut back = back.clone();
                            back.squares[to] = taken;
                            out.push((back, mv, Some(to)));
                        }
                    }
                }
            }
        }
    }
    out
}

/// All positions two plies back in which the attacker to move does not
/// already give check. A piece that the reply took must have given the check
/// itself, as a sacrifice: other captures are left out. So are checks that
/// took a piece, as they spoil a work more often than they help it.
pub fn earlier(d: &Diagram) -> Vec<Step> {
    steps(d, false)
}

/// The same with a check that took a piece, which the attacker has in hand
/// now.
pub fn taking(d: &Diagram) -> Vec<Step> {
    if d.hand == [0; 7] {
        return vec![];
    }
    steps(d, true)
}

fn steps(d: &Diagram, taking: bool) -> Vec<Step> {
    let held: Vec<usize> = (0..7).filter(|&k| d.hand[k] > 0).collect();
    let mut out = vec![];
    for (after, reply, taken) in replies(d) {
        let Some(king) = after.king() else { continue };
        let Some(b) = after.raw() else { continue };
        let king = king as u8;
        if !is_attacked(&b, king, Color::Black) {
            continue;
        }
        for to in 0..81 {
            let c = after.squares[to];
            if c == 0 || c >= THEIRS || taken.is_some_and(|t| t != to) {
                continue;
            }
            let mut lifted = after.clone();
            lifted.squares[to] = 0;
            let Some(b) = lifted.raw() else { continue };
            // Another piece gives check once this one is gone.
            let opened = is_attacked(&b, king, Color::Black);
            let mut keep = |diagram: Diagram, check: Move, was: u8| {
                let king = king as usize;
                out.push(Step {
                    weight: weight(&check, was, opened, &reply, taken.is_some(), king),
                    diagram,
                    check,
                    reply,
                });
            };
            if kind(c) < 7 && !opened && !taking {
                let mut back = lifted.clone();
                back.hand[kind(c)] += 1;
                keep(back, drop(kind(c), to), c);
            }
            for (was, promote) in before(c) {
                for from in origins(&b, to, was) {
                    if promote && !in_zone(was, from, to) || stuck(was, from) {
                        continue;
                    }
                    let mut back = lifted.clone();
                    back.squares[from] = was;
                    let mut quiet = |back: Diagram| {
                        let b = back.raw();
                        if b.is_some_and(|b| !is_attacked(&b, king, Color::Black)) {
                            keep(back, step(from, to, promote), was);
                        }
                    };
                    if !taking {
                        quiet(back);
                        continue;
                    }
                    for &k in &held {
                        for prey in [Some(k), promoted(k)].into_iter().flatten() {
                            let prey = code(prey, true);
                            if !stuck(prey, to) {
                                let mut back = back.clone();
                                back.squares[to] = prey;
                                back.hand[k] -= 1;
                                quiet(back);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}
