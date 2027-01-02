//! What a solver remembers of a work: the points of its line, and how it
//! looks before the first and after the last move.
use super::{
    diagram::{kind, theirs, Diagram},
    judge::{Judge, Work},
    score::{apart, held_back, mover},
};
use rust_tsume::{
    board::{file_of, rank_of, Board, Move, Square},
    movegen::{attackers_of, captures_on, checking_moves, is_attacked, is_uchifuzume},
    piece::{Color, PieceKind},
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// No promotion, because a pawn dropped later must not mate.
    Unpromoted,
    /// A pawn must not mate by a drop where the line has to go on.
    PawnTrap,
    /// A drop from afar that fails from every other square of the line.
    LongDrop,
    /// A move along a line to the only square that works.
    LongMove,
    /// A piece given up on a square that several pieces guard.
    Focus,
    /// A rook, a bishop, a dragon or a horse given up.
    Major,
    /// Another piece given up from the board.
    Minor,
    /// A piece given up from the hand, the major ones apart.
    Thrown,
    /// A piece left to be taken that the defender had better not take.
    Offer,
    DoubleCheck,
    Discovered,
    /// A piece given up because it stood in the way.
    Clearance,
    /// A piece comes back to where it was.
    Switchback,
    /// A defender lured to where the king would flee.
    SelfBlock,
    Block,
    /// A block that nothing guards.
    BareBlock,
    /// A drop of the defender for which no other piece would do.
    OnlyBlock,
    MovedBlock,
    /// Two pieces of the attacker left at the end.
    Clean,
    /// Three left.
    Neat,
    /// The same moves three times or more, one step further each time.
    Series,
}

impl Kind {
    pub const ALL: [Kind; 21] = [
        Kind::Unpromoted,
        Kind::PawnTrap,
        Kind::LongDrop,
        Kind::LongMove,
        Kind::Focus,
        Kind::Major,
        Kind::Minor,
        Kind::Thrown,
        Kind::Offer,
        Kind::DoubleCheck,
        Kind::Discovered,
        Kind::Clearance,
        Kind::Switchback,
        Kind::SelfBlock,
        Kind::Block,
        Kind::BareBlock,
        Kind::OnlyBlock,
        Kind::MovedBlock,
        Kind::Clean,
        Kind::Neat,
        Kind::Series,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Unpromoted => "打歩詰回避の不成",
            Kind::PawnTrap => "打歩詰の局面",
            Kind::LongDrop => "限定打",
            Kind::LongMove => "限定移動",
            Kind::Focus => "焦点の捨駒",
            Kind::Major => "大駒捨て",
            Kind::Minor => "盤上の駒を捨てる",
            Kind::Thrown => "打ち捨て",
            Kind::Offer => "取れない捨駒",
            Kind::DoubleCheck => "両王手",
            Kind::Discovered => "開き王手",
            Kind::Clearance => "邪魔駒消去",
            Kind::Switchback => "スイッチバック",
            Kind::SelfBlock => "退路封鎖",
            Kind::Block => "合駒",
            Kind::BareBlock => "中合・捨合",
            Kind::OnlyBlock => "限定合",
            Kind::MovedBlock => "移動合",
            Kind::Clean => "清涼詰",
            Kind::Neat => "準清涼詰",
            Kind::Series => "趣向",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motif {
    pub kind: Kind,
    /// Zero-based ply, or the length of the line for the final position.
    pub ply: usize,
    pub points: f32,
}

/// The look of the work, as points taken off or added.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shape {
    pub crowd: f32,
    pub promoted: f32,
    /// Pieces that neither move nor count in the final position.
    pub idle: f32,
    pub hand: f32,
    pub spread: f32,
    /// Captures by the attacker, the first move counting more.
    pub captures: f32,
    /// Checks that make no point.
    pub dull: f32,
}

impl Shape {
    pub fn total(&self) -> f32 {
        self.crowd + self.promoted + self.idle + self.hand + self.spread + self.captures + self.dull
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charm {
    pub motifs: Vec<Motif>,
    pub shape: Shape,
}

impl Charm {
    /// Points of one kind of motif. Repeating it counts for less each time.
    pub fn of(&self, kind: Kind) -> f32 {
        let mut all: Vec<f32> = self
            .motifs
            .iter()
            .filter(|m| m.kind == kind)
            .map(|m| m.points)
            .collect();
        all.sort_by(|a, b| b.total_cmp(a));
        let share = [1.0, 0.8, 0.6, 0.4];
        all.iter()
            .enumerate()
            .map(|(i, p)| p * share.get(i).copied().unwrap_or(0.2))
            .sum()
    }

    pub fn kinds(&self) -> BTreeSet<Kind> {
        self.motifs.iter().map(|m| m.kind).collect()
    }

    /// How many blocks and how many drops from afar could be no other. A pawn
    /// is what anyone would try first, so it does not count.
    pub fn only(&self) -> (usize, usize) {
        let count = |f: &dyn Fn(&Motif) -> bool| self.motifs.iter().filter(|m| f(m)).count();
        (
            count(&|m| m.kind == Kind::OnlyBlock && m.points > PAWN),
            count(&|m| m.kind == Kind::LongDrop),
        )
    }

    /// The motif that counts most.
    pub fn chief(&self) -> Option<Kind> {
        let mut best = None;
        for kind in Kind::ALL {
            let points = self.of(kind);
            if points > best.map_or(0.0, |(_, p)| p) {
                best = Some((kind, points));
            }
        }
        best.map(|(kind, _)| kind)
    }

    pub fn total(&self) -> f32 {
        Kind::ALL.iter().map(|&k| self.of(k)).sum::<f32>() + self.shape.total()
    }
}

/// What a pawn is worth as the only block. It is what anyone tries first.
const PAWN: f32 = 0.4;

pub(super) fn slider(k: PieceKind) -> bool {
    matches!(
        k,
        PieceKind::Lance
            | PieceKind::Bishop
            | PieceKind::Rook
            | PieceKind::Horse
            | PieceKind::Dragon
    )
}

fn major(k: PieceKind) -> bool {
    slider(k) && k != PieceKind::Lance
}

/// The direction from one square to another if a queen could go there.
pub(super) fn course(from: Square, to: Square) -> Option<(i32, i32)> {
    let (f, r) = (file_of(to) - file_of(from), rank_of(to) - rank_of(from));
    (from != to && (f == 0 || r == 0 || f.abs() == r.abs())).then(|| (f.signum(), r.signum()))
}

/// What a piece is worth when it is given up.
pub(super) fn worth(k: PieceKind, dropped: bool) -> f32 {
    match (k, dropped) {
        (PieceKind::Rook | PieceKind::Dragon, false) => 1.3,
        (PieceKind::Bishop | PieceKind::Horse, false) => 1.2,
        (PieceKind::Rook | PieceKind::Bishop, true) => 0.9,
        (PieceKind::Gold, false) => 0.6,
        (PieceKind::Silver, false) => 0.55,
        (PieceKind::Knight | PieceKind::Lance, false) => 0.45,
        (PieceKind::Pawn, false) => 0.2,
        (_, false) => 0.35,
        (PieceKind::Gold | PieceKind::Silver | PieceKind::Knight, true) => 0.3,
        (PieceKind::Lance, true) => 0.25,
        _ => 0.05,
    }
}

/// The position with a square emptied. Nothing else changes.
pub(super) fn cleared(b: &Board, square: usize) -> Option<Board> {
    let mut d = Diagram::of(b);
    d.squares[square] = 0;
    let pieces = d.sfen();
    let rest = b.to_sfen();
    let sfen = format!("{} {}", pieces.split_once(' ')?.0, rest.split_once(' ')?.1);
    Board::from_sfen_unchecked(&sfen).ok()
}

/// Where every piece of the attacker has been, and where pieces arrived.
struct Tracks {
    id: [usize; 81],
    been: Vec<Vec<Square>>,
    /// Squares of pieces that have moved or were dropped.
    moved: [bool; 81],
}

const NOBODY: usize = usize::MAX;

impl Tracks {
    fn new(d: &Diagram) -> Self {
        let (mut id, mut been) = ([NOBODY; 81], vec![]);
        for s in 0..81 {
            if d.squares[s] != 0 && !theirs(d.squares[s]) {
                id[s] = been.len();
                been.push(vec![s as Square]);
            }
        }
        Self {
            id,
            been,
            moved: [false; 81],
        }
    }

    /// Play a move. Has the attacker's piece been on the new square before?
    fn play(&mut self, m: &Move, attack: bool) -> bool {
        let to = m.to as usize;
        let mut back = false;
        if attack {
            let id = m.from.map_or(NOBODY, |s| self.id[s as usize]);
            let id = if id == NOBODY {
                self.been.push(vec![]);
                self.been.len() - 1
            } else {
                id
            };
            back = self.been[id].contains(&m.to);
            self.been[id].push(m.to);
            self.id[to] = id;
        } else {
            self.id[to] = NOBODY;
        }
        if let Some(s) = m.from {
            self.moved[s as usize] = false;
            if attack {
                self.id[s as usize] = NOBODY;
            }
        }
        self.moved[to] = true;
        back
    }
}

/// How many checks in a row repeat the one `step` checks before, moved on by
/// the same amount.
fn steady(w: &Work, step: usize) -> usize {
    let checks: Vec<_> = (0..w.plies())
        .step_by(2)
        .map(|i| (mover(&w.at[i], &w.line[i]), w.line[i].to))
        .collect();
    let (mut run, mut best, mut last) = (0, 0, None);
    for i in step..checks.len() {
        let ((was, a), (now, b)) = (checks[i - step], checks[i]);
        let shift = (file_of(b) - file_of(a), rank_of(b) - rank_of(a));
        run = match last {
            _ if was != now || shift == (0, 0) => 0,
            Some(x) if x == shift => run + 1,
            _ => 1,
        };
        last = (run > 0).then_some(shift);
        best = best.max(run);
    }
    best
}

fn look(w: &Work) -> Shape {
    let d = &w.diagram;
    let n = w.plies();
    let king = d.king().unwrap_or(0) as Square;
    let pieces = d.pieces() as f32;
    let mut s = Shape {
        crowd: -0.13 * (pieces - 6.0 - n as f32 / 7.0).max(0.0),
        ..Default::default()
    };
    for (at, &c) in d.squares.iter().enumerate().filter(|x| *x.1 != 0) {
        s.promoted -= match kind(c) {
            8..=11 => 0.3,
            12 | 13 => 0.1,
            _ => 0.0,
        };
        // Pieces that reach far may stand far off.
        let far = (apart(king, at as Square) - 3).max(0) as f32;
        let reach = matches!(kind(c), 1 | 5 | 6 | 12 | 13);
        s.spread -= if reach { 0.03 } else { 0.12 } * far;
        // A pawn or a lance that stands still on its first rank, and the like.
        if !theirs(c) && !reach && at / 9 > 5 {
            s.spread -= 0.2;
        }
    }
    let hand: usize = d.hand.iter().map(|&n| n as usize).sum();
    s.hand = -0.12 * hand.saturating_sub(3) as f32 - 0.1 * d.hand[0].saturating_sub(1) as f32;
    s
}

/// Find the points of a work. The judge is asked whether a piece that is
/// given up stood in the way.
pub fn charm(judge: &mut Judge, w: &Work) -> Charm {
    let n = w.plies();
    let mut motifs = vec![];
    let mut add = |kind, ply, points| motifs.push(Motif { kind, ply, points });
    let mut shape = look(w);
    let mut tracks = Tracks::new(&w.diagram);
    let mut dull = 0;
    for (ply, m) in w.line.iter().enumerate() {
        let b = &w.at[ply];
        let after = &w.at[ply + 1];
        let took = b.squares[m.to as usize].is_some();
        if ply % 2 == 1 {
            let king = m.from.is_some() && m.from == b.king_sq(Color::White);
            tracks.play(m, false);
            if took || king {
                continue;
            }
            let bare = !is_attacked(after, m.to, Color::White);
            match (m.drop_kind.is_some(), bare) {
                (true, true) => add(Kind::BareBlock, ply, 1.8),
                (true, false) => add(Kind::Block, ply, 0.6),
                (false, _) => add(Kind::MovedBlock, ply, if bare { 1.8 } else { 1.0 }),
            }
            if let Some(k) = m.drop_kind {
                let others = judge.other_drops(b, m, (n - ply - 1) as u16);
                if matches!(others, Some((1.., 0))) {
                    let points = if k == PieceKind::Pawn { PAWN } else { 1.2 };
                    add(Kind::OnlyBlock, ply, points);
                }
            }
            continue;
        }
        let Some(king) = b.king_sq(Color::White) else {
            continue;
        };
        let piece = mover(b, m);
        let reply = w.line.get(ply + 1);
        let mut points = 0;
        if tracks.play(m, true) {
            add(Kind::Switchback, ply, 1.2);
            points += 1;
        }
        if took {
            // Taking back a piece that has just blocked is a matter of course.
            let block = ply > 0 && w.line[ply - 1].to == m.to;
            shape.captures -= match (block, ply) {
                (true, _) => 0.1,
                (false, 0) => 1.9,
                _ => 0.7,
            };
        }
        // To decline is nothing if the promoted piece would not give check.
        let promoted = Move {
            promote: true,
            ..*m
        };
        if ply + 1 < n && held_back(b, m) && checking_moves(b).contains(&promoted) {
            add(
                Kind::Unpromoted,
                ply,
                if piece == PieceKind::Pawn { 3.0 } else { 2.5 },
            );
            points += 1;
        }
        // The pawn in front of the king, if it may not be dropped there.
        if b.hand_black[0] > 0 {
            let ahead = king as usize + 9;
            if ahead < 81 && b.squares[ahead].is_none() {
                let pawn = Move {
                    from: None,
                    to: ahead as Square,
                    promote: false,
                    drop_kind: Some(PieceKind::Pawn),
                };
                if is_uchifuzume(b, pawn) {
                    add(Kind::PawnTrap, ply, 1.0);
                }
            }
        }
        let checks = checking_moves(b);
        let givers = attackers_of(after, king, Color::Black);
        if givers.len() > 1 {
            add(Kind::DoubleCheck, ply, 1.0);
            points += 1;
        } else if !givers.contains(&m.to) {
            add(Kind::Discovered, ply, 0.7);
            points += 1;
        }
        // Other squares on the same line that give the same check.
        if slider(piece) && apart(king, m.to) > 1 && givers.contains(&m.to) {
            let line = course(king, m.to);
            let same = |c: &&Move| {
                c.from == m.from
                    && c.drop_kind == m.drop_kind
                    && c.to != m.to
                    && course(king, c.to) == line
            };
            let others = checks.iter().filter(same).count();
            // How hard it is to see that they fail.
            let effort: f32 = w
                .tries
                .iter()
                .filter(|t| t.ply == ply && same(&&t.check))
                .map(|t| (t.effort as f32 + 1.0).log2())
                .sum();
            if others > 0 && ply + 1 < n {
                let subtle = (effort / others as f32 / 8.0).min(1.0);
                let worth = (0.3 + 0.2 * others.min(4) as f32) * (0.5 + subtle);
                let long = m.from.is_none_or(|s| apart(s, m.to) > 1);
                match m.from {
                    None => add(Kind::LongDrop, ply, 1.4 * worth),
                    Some(_) if long => add(Kind::LongMove, ply, worth),
                    _ => {}
                }
                points += long as usize;
            }
        }
        if let Some(reply) = reply {
            let takers = captures_on(after, m.to);
            let taken = reply.to == m.to;
            let value = worth(piece, m.from.is_none()) * if took { 0.4 } else { 1.0 };
            if taken {
                let kind = if major(piece) {
                    Kind::Major
                } else if m.from.is_some() {
                    Kind::Minor
                } else {
                    Kind::Thrown
                };
                add(kind, ply, value);
                points += 1;
                let mut from: Vec<_> = takers.iter().filter_map(|t| t.from).collect();
                from.sort();
                from.dedup();
                from.retain(|&s| s != king);
                if from.len() > 1 && !took {
                    add(Kind::Focus, ply, 0.4 + 0.3 * (from.len() - 1).min(3) as f32);
                }
                // Would it mate sooner if the piece had not been there?
                if let Some(s) = m.from.filter(|_| !took && ply + 2 < n) {
                    let left = (n - ply - 2) as u16;
                    let gone = cleared(b, s as usize);
                    if gone.is_some_and(|b| judge.within(&b, left) == Some(true)) {
                        add(Kind::Clearance, ply, if major(piece) { 1.8 } else { 1.3 });
                    }
                }
            } else if !takers.is_empty() && !is_attacked(after, m.to, Color::Black) {
                add(Kind::Offer, ply, 0.5 * value + 0.2);
                points += 1;
            }
        }
        if points == 0 && ply + 1 < n {
            dull += 1;
        }
    }
    let turns = n.div_ceil(2);
    shape.dull = -0.35 * dull.max(turns / 5).saturating_sub(turns / 5) as f32;
    let end = &w.at[n];
    let king = end.king_sq(Color::White).unwrap_or(0);
    let mut ours = 0;
    for (s, p) in end.squares.iter().enumerate() {
        let Some(p) = p else { continue };
        let guard = p.color == Color::White;
        if guard && p.kind == PieceKind::King || !guard && p.kind == PieceKind::King {
            continue;
        }
        ours += !guard as usize;
        let needed = cleared(end, s).is_none_or(|b| !judge.is_mate(&b));
        if tracks.moved[s] {
            if guard && needed && apart(king, s as Square) == 1 {
                add(Kind::SelfBlock, n, 0.5);
            }
        } else if !needed {
            shape.idle -= if guard { 0.12 } else { 0.35 };
        }
    }
    match ours {
        0..=2 => add(Kind::Clean, n, 1.5),
        3 => add(Kind::Neat, n, 0.8),
        4 => {}
        more => shape.idle -= 0.15 * (more - 4) as f32,
    }
    for step in 1..=2 {
        let run = steady(w, step);
        if run >= 2 * step {
            add(Kind::Series, n, 1.0 + 0.2 * (run as f32 - 2.0).max(0.0));
            break;
        }
    }
    Charm { motifs, shape }
}
