//! What every piece on the board is there for. To tell, it is taken out of the
//! game: off the board, and not into the defender's hand either.
use super::{
    diagram::{kind, Diagram, KING},
    judge::{follow, Judge, Keeps, Work},
    motif::cleared,
};
use rust_tsume::{
    board::{Board, Move},
    movegen::{is_attacked, legal_moves},
    piece::Color,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// It moves in the line, or is taken.
    Acts,
    /// Without it the line does not mate against several other defences, or
    /// not at all.
    Holds,
    /// Without it the line does not mate against one other defence.
    Once,
    /// The line still mates against every defence, but is not the only way.
    Guards,
    /// Nothing changes, but perhaps how free the defender is to choose. It is
    /// there only to be out of the defender's hand, or to rule out another
    /// defence as good.
    Idle,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Role::Acts,
        Role::Holds,
        Role::Once,
        Role::Guards,
        Role::Idle,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Role::Acts => "acts",
            Role::Holds => "holds",
            Role::Once => "once",
            Role::Guards => "guards",
            Role::Idle => "idle",
        }
    }
}

/// Squares of pieces that move in the line, or are taken.
fn acting(line: &[Move]) -> [bool; 81] {
    let (mut acts, mut touched) = ([false; 81], [false; 81]);
    for m in line {
        for s in m.from.into_iter().chain([m.to]) {
            let s = s as usize;
            acts[s] |= !touched[s];
            touched[s] = true;
        }
    }
    acts
}

/// The pieces that neither move nor are taken, the kings apart, and the start
/// without each of them. There is none if the king would be in check.
fn still(start: &Board, line: &[Move]) -> Vec<(usize, Option<Board>)> {
    let (d, acts) = (Diagram::of(start), acting(line));
    let still = |&s: &usize| !acts[s] && d.squares[s] != 0 && kind(d.squares[s]) != kind(KING);
    let gone = |s: usize| {
        let b = cleared(start, s)?;
        let king = b.king_sq(Color::White)?;
        (!is_attacked(&b, king, Color::Black)).then_some(b)
    };
    (0..81).filter(still).map(|s| (s, gone(s))).collect()
}

/// How many defences besides the line, up to two, it would not mate against
/// from this start. Blocks on one square count as one.
fn misses(judge: &mut Judge, start: &Board, line: &[Move]) -> usize {
    let n = line.len();
    let Some(at) = follow(start, line).filter(|at| judge.is_mate(&at[n])) else {
        return 2;
    };
    let mut missed = vec![];
    for ply in (1..n).step_by(2).rev() {
        let left = (n - ply) as u16;
        if judge.within(&at[ply], left) == Some(true) {
            continue;
        }
        for m in legal_moves(&at[ply]) {
            let way = (ply, m.from, m.to);
            if m == line[ply]
                || missed.contains(&way)
                || judge.within(&at[ply].apply(m), left - 1) == Some(true)
            {
                continue;
            }
            if !missed.is_empty() {
                return 2;
            }
            missed.push(way);
        }
    }
    missed.len()
}

/// How many pieces the line could do without, or needs against one defence
/// alone, whatever else would mate then.
pub fn loose(judge: &mut Judge, start: &Board, line: &[Move]) -> usize {
    let all = still(start, line).into_iter().filter_map(|x| x.1);
    all.filter(|b| misses(judge, b, line) < 2).count()
}

/// The role of every piece but the kings, by its square. What the budget
/// leaves open does not count as idle.
pub fn roles(judge: &mut Judge, w: &Work) -> Vec<(usize, Role)> {
    let d = Diagram::of(&w.at[0]);
    let mut cooks = vec![];
    let mut all: Vec<_> = still(&w.at[0], &w.line)
        .into_iter()
        .map(|(s, b)| {
            let Some(b) = b else {
                return (s, Role::Holds);
            };
            let role = match misses(judge, &b, &w.line) {
                0 => match judge.keeps_from(&b, &w.line, &cooks) {
                    Keeps::Yes(_) => Role::Idle,
                    Keeps::Cook(ply, check) => {
                        if !cooks.contains(&(ply, check)) {
                            cooks.push((ply, check));
                        }
                        Role::Guards
                    }
                    _ => Role::Guards,
                },
                1 => Role::Once,
                _ => Role::Holds,
            };
            (s, role)
        })
        .collect();
    let acts = acting(&w.line);
    let moved = (0..81).filter(|&s| acts[s] && d.squares[s] != 0 && d.squares[s] != KING);
    all.extend(moved.map(|s| (s, Role::Acts)));
    all.sort_by_key(|x| (x.1, x.0));
    all
}
