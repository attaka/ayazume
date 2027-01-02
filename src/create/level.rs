//! How near a work comes to prize works: eight measures, each set against
//! prize works of the same length, and one score from seven of them. The
//! constants in `norm.rs` come from `examples/fit_level.rs`.
use super::{
    diagram::Diagram,
    judge::{follow, Answer, Judge, Work},
    motif::charm,
    norm,
    score::{apart, features, held_back, in_zone, mover},
};
use rust_tsume::{
    board::{rank_of, Board, Move},
    movegen::{attackers_of, captures_on, checking_moves, is_attacked, legal_moves},
    piece::{Color, PieceKind},
};

/// The shortest and the longest prize works that were measured.
pub const SHORTEST: usize = 3;
pub const LONGEST: usize = 29;
pub const MIDDLE: f32 = 15.0;
/// Signs that show on a move without playing on, of checks and of replies.
pub const CHECK_SIGNS: usize = 19;
pub const REPLY_SIGNS: usize = 13;
/// Measures that count for the score, and the one that is only shown.
pub const SCORED: usize = 7;
pub const MEASURES: usize = SCORED + 1;
const LAST_MOVE: usize = 5;
/// Wrong checks that tempt. A lack of them is a flaw that no depth makes up
/// for, but more of them than usual is no merit.
pub const TEMPTING: usize = 6;
/// The two that tell how deep a work is.
pub const DEPTHS: [usize; 2] = [0, 1];

pub const NAMES: [&str; MEASURES] = [
    "詰みの深さ",
    "変化の深さ",
    "受けの意外さ",
    "捨駒の大きさ",
    "緩い王手の少なさ",
    "最終手の限定",
    "紛れの多さ",
    "攻めの意外さ",
];

/// The moves of one turn by their signs, and which of them is in the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn<const N: usize> {
    pub signs: Vec<[f32; N]>,
    pub own: usize,
}

/// What is measured in a work before it is compared.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub plies: usize,
    /// Positions looked at to find the mate, as a power of two.
    pub solve: f32,
    /// The same for the reply that gives the most to see.
    pub vary: f32,
    /// Value of the pieces given up, per check.
    pub given: f32,
    /// Points taken off for checks that make no point.
    pub dull: f32,
    /// Other checks that mate in place of the last move, at once or later.
    pub last: usize,
    /// Wrong checks that do not fail at a glance, for each turn.
    pub tempting: Vec<usize>,
    pub checks: Vec<Turn<CHECK_SIGNS>>,
    pub answers: Vec<Turn<REPLY_SIGNS>>,
}

/// Budgets that the constants depend on.
const SOLVE: u64 = 30_000;
const VARY: u64 = 8_000;
/// A wrong check fails at a glance if a reply saves the king within so many
/// positions.
const GLANCE: u64 = 30;

fn worth(k: PieceKind) -> f32 {
    match k {
        PieceKind::Rook | PieceKind::Dragon => 7.0,
        PieceKind::Bishop | PieceKind::Horse => 6.0,
        PieceKind::Knight | PieceKind::Lance => 3.0,
        PieceKind::Pawn => 1.0,
        PieceKind::King => 0.0,
        _ => 4.0,
    }
}

fn yes(x: bool) -> f32 {
    x as u8 as f32
}

fn check_signs(b: &Board, m: &Move) -> [f32; CHECK_SIGNS] {
    let king = b.king_sq(Color::White).unwrap();
    let piece = mover(b, m);
    let after = b.apply(*m);
    let (dropped, value) = (m.drop_kind.is_some(), worth(piece));
    let attacked = is_attacked(&after, m.to, Color::White);
    let held = is_attacked(&after, m.to, Color::Black);
    let taken = !captures_on(&after, m.to).is_empty();
    let replies = legal_moves(&after);
    let flights = replies.iter().filter(|r| r.from == Some(king)).count();
    let givers = attackers_of(&after, king, Color::Black);
    let prey = b.squares[m.to as usize].map_or(0.0, |p| worth(p.kind));
    let far = apart(king, m.to) as f32;
    let was = m.from.map_or(far, |s| apart(king, s) as f32);
    let could = !m.promote
        && in_zone(m)
        && !piece.is_promoted()
        && !matches!(piece, PieceKind::Gold | PieceKind::King);
    [
        yes(dropped),
        yes(dropped) * value,
        prey,
        yes(prey > 0.0),
        yes(held),
        yes(attacked && !taken),
        yes(taken),
        yes(taken) * value,
        yes(taken && !held) * value,
        yes(m.promote),
        yes(held_back(b, m)),
        yes(could),
        far,
        (far - was).max(0.0),
        replies.len() as f32,
        flights as f32,
        yes(givers.len() > 1),
        yes(!givers.contains(&m.to)),
        yes(rank_of(m.to) < rank_of(king)),
    ]
}

fn reply_signs(b: &Board, m: &Move) -> [f32; REPLY_SIGNS] {
    let king = b.king_sq(Color::White).unwrap();
    let after = b.apply(*m);
    let value = worth(mover(b, m));
    let flees = m.from == Some(king);
    let prey = b.squares[m.to as usize].map_or(0.0, |p| worth(p.kind));
    let takes = prey > 0.0;
    let blocks = !flees && !takes;
    let bare = !is_attacked(&after, m.to, Color::White);
    let could = m.from.is_some_and(|s| rank_of(s) > 5 || rank_of(m.to) > 5)
        && !m.promote
        && !mover(b, m).is_promoted()
        && !matches!(mover(b, m), PieceKind::Gold | PieceKind::King);
    [
        yes(flees && !takes),
        yes(flees && takes),
        yes(!flees && takes),
        prey,
        yes(blocks && m.drop_kind.is_some()),
        yes(blocks && m.drop_kind.is_none()),
        yes(blocks && bare),
        yes(blocks) * value,
        yes(!flees && takes) * value,
        yes(m.promote),
        checking_moves(&after).len() as f32,
        yes(could),
        yes(blocks) * apart(king, m.to) as f32,
    ]
}

fn turn<const N: usize>(moves: &[Move], own: &Move, signs: impl Fn(&Move) -> [f32; N]) -> Turn<N> {
    Turn {
        signs: moves.iter().map(signs).collect(),
        own: moves.iter().position(|m| m == own).unwrap(),
    }
}

/// A work with the line it is known by. None if the line cannot be played or
/// does not end in mate. Nothing beside the line is looked at.
pub fn played(judge: &mut Judge, d: &Diagram, line: &[Move]) -> Option<Work> {
    let at = follow(&d.board()?, line)?;
    let mate = line.len() % 2 == 1 && judge.is_mate(&at[line.len()]);
    mate.then(|| Work {
        diagram: d.clone(),
        line: line.to_vec(),
        at,
        tries: vec![],
        last: vec![],
    })
}

/// A judge with the budgets that the prize works were given.
pub fn gauge() -> Judge {
    Judge::new(5_000, 60_000, 4)
}

/// How many wrong checks a solver has to look into at this turn. None of them
/// has a reply that is seen to save the king at once.
pub fn tempting(judge: &mut Judge, b: &Board, own: &Move) -> usize {
    let mut tempts = |c: &Move| {
        let after = b.apply(*c);
        let replies = legal_moves(&after);
        let saves = |r: &Move| {
            let (seen, mated) = judge.look(&after.apply(*r), GLANCE);
            !mated && seen < GLANCE
        };
        // A mate at once is no temptation but a flaw.
        !replies.is_empty() && !replies.iter().any(saves)
    };
    let checks = checking_moves(b);
    checks.iter().filter(|c| *c != own && tempts(c)).count()
}

/// Measure a work with a `gauge`. What it has seen before changes nothing.
pub fn raw(judge: &mut Judge, w: &Work) -> Raw {
    let bits = |n: u64| (n as f32 + 1.0).log2();
    let n = w.plies();
    let mut vary = 0f32;
    let (mut checks, mut answers, mut tempt) = (vec![], vec![], vec![]);
    for (b, m) in w.at.iter().zip(&w.line) {
        if checks.len() == answers.len() {
            tempt.push(tempting(judge, b, m));
            checks.push(turn(&checking_moves(b), m, |c| check_signs(b, c)));
            continue;
        }
        let all = legal_moves(b);
        let others = all.iter().filter(|r| *r != m);
        let seen = others.map(|r| judge.effort(&b.apply(*r), VARY)).sum();
        vary = vary.max(bits(seen));
        answers.push(turn(&all, m, |r| reply_signs(b, r)));
    }
    let own = w.line[n - 1];
    let mut mates = |c: &Move| {
        let after = w.at[n - 1].apply(*c);
        *c != own && matches!(judge.answer(&after, &mut vec![]), Answer::Mates)
    };
    let others = checking_moves(&w.at[n - 1]);
    let last = others.iter().filter(|c| mates(c)).count();
    Raw {
        plies: n,
        solve: bits(judge.effort(&w.at[0], SOLVE)),
        vary,
        given: features(w).given,
        dull: charm(judge, w).shape.dull,
        last,
        tempting: tempt,
        checks,
        answers,
    }
}

/// How unlikely the move of the line is among the moves of its turn, in bits.
fn surprise<const N: usize>(t: &Turn<N>, weights: &[f32; N]) -> f32 {
    let sum = |signs: &[f32; N]| signs.iter().zip(weights).map(|(s, w)| s * w).sum::<f32>();
    let own = sum(&t.signs[t.own]);
    let all: f32 = t.signs.iter().map(|s| (sum(s) - own).exp()).sum();
    all.log2()
}

/// How a measure is spread over prize works.
pub struct Norm {
    /// The usual value at `MIDDLE` plies, and its growth with ln(plies).
    pub usual: f32,
    pub slope: f32,
    /// Standard deviation from it.
    pub spread: f32,
    /// Quantiles of the deviation, in units of the spread.
    pub deciles: [f32; 11],
}

/// No single measure counts for more than this, in units of its spread.
pub const LEAST: f32 = -4.0;
pub const MOST: f32 = 2.5;

/// What counts of a measure that is so far from the usual.
pub fn counted(i: usize, apart: f32) -> f32 {
    apart.clamp(LEAST, if i == TEMPTING { 0.0 } else { MOST })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measure {
    pub name: &'static str,
    pub value: f32,
    /// What prize works of this length have on average.
    pub usual: f32,
    /// How far the value is from it, in standard deviations.
    pub apart: f32,
    /// Prize works that have less, in percent. None for a yes or no.
    pub rank: Option<f32>,
    /// What it adds to the score, or takes from it. None if it is only shown.
    pub points: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub score: f32,
    /// Prize works below this score, in percent.
    pub prize: f32,
    /// Ordinary works from a magazine below it, in percent.
    pub ordinary: f32,
    pub measures: [Measure; MEASURES],
    /// Every move of the line with its surprise in bits.
    pub surprises: Vec<f32>,
}

impl Level {
    pub fn verdict(&self) -> &'static str {
        match self.prize {
            p if p >= 25.0 => "看寿賞級",
            p if p >= 10.0 => "境目",
            _ => "届かない",
        }
    }
}

/// Where a value stands among evenly spaced quantiles, in percent.
fn rank(quantiles: &[f32], x: f32) -> f32 {
    let step = 100.0 / (quantiles.len() - 1) as f32;
    let above = quantiles.partition_point(|&q| q <= x);
    if above == 0 {
        return 0.0;
    }
    if above == quantiles.len() {
        return 100.0;
    }
    let (low, high) = (quantiles[above - 1], quantiles[above]);
    step * ((above - 1) as f32 + (x - low) / (high - low))
}

/// What the signs of the checks and of the replies weigh.
pub struct Habits {
    pub check: [f32; CHECK_SIGNS],
    pub reply: [f32; REPLY_SIGNS],
}

/// The measures, and the surprise of every move of the line.
pub fn values(r: &Raw, h: &Habits) -> ([f32; MEASURES], Vec<f32>) {
    let checks: Vec<f32> = r.checks.iter().map(|t| surprise(t, &h.check)).collect();
    let answers = r.answers.iter().map(|t| surprise(t, &h.reply));
    let answers: Vec<f32> = answers.collect();
    let mut most = checks.clone();
    most.sort_by(|a, b| b.total_cmp(a));
    most.truncate(3);
    // By the last move the work is done.
    let turns = &r.tempting[..(r.tempting.len() - 1).max(1)];
    let values = [
        r.solve,
        r.vary,
        answers.iter().copied().fold(0.0, f32::max),
        r.given,
        r.dull,
        -(r.last.min(1) as f32),
        turns.iter().map(|&n| (n as f32 + 1.0).log2()).sum::<f32>() / turns.len() as f32,
        most.iter().sum::<f32>() / most.len() as f32,
    ];
    let line = 0..r.plies;
    let surprises = line.map(|i| if i % 2 == 0 { &checks } else { &answers }[i / 2]);
    (values, surprises.collect())
}

/// What is usual for works of this length, and how far a value is from it in
/// standard deviations.
fn compared(i: usize, value: f32, plies: usize) -> (f32, f32) {
    let n = &norm::NORMS[i];
    let usual = n.usual + n.slope * (plies as f32 / MIDDLE).ln();
    (usual, (value - usual) / n.spread)
}

/// Is a mate found after so few visits that the work can't be deep for its
/// length? Of the 87 prize works, 5 are less deep.
pub fn shallow(visits: u64, plies: usize) -> bool {
    compared(0, (visits as f32 + 1.0).log2(), plies).1 < -2.0
}

pub fn level(r: &Raw) -> Level {
    let (values, surprises) = values(r, &norm::HABITS);
    let mut score = norm::BIAS;
    let measures = std::array::from_fn(|i| {
        let (usual, apart) = compared(i, values[i], r.plies);
        let points = norm::WEIGHTS.get(i).map(|w| w * counted(i, apart));
        score += points.unwrap_or(0.0);
        Measure {
            name: NAMES[i],
            value: values[i],
            usual,
            apart,
            rank: (i != LAST_MOVE).then(|| rank(&norm::NORMS[i].deciles, apart)),
            points,
        }
    });
    Level {
        score,
        prize: rank(&norm::PRIZE, score),
        ordinary: rank(&norm::ORDINARY, score),
        measures,
        surprises,
    }
}
