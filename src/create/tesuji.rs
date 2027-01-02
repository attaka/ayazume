//! Tesuji whose point is not in the move but in why no other would do. Each is
//! told by asking what would become of the position if one thing in it were
//! different: if the piece were taken at once, if the line were open, if the
//! defender did not get the piece to block with.
//!
//! Only the line and the positions along it are needed, so that a mate can be
//! searched from whose other mates are still to be got rid of.
use super::{
    judge::{Answer, Judge},
    motif::{cleared, course, slider},
    score::{apart, held_back, mover},
};
use rust_tsume::{
    board::{Board, Move, Square},
    movegen::{attackers_of, checking_moves, is_attacked, is_uchifuzume, legal_moves},
    piece::{Color, HandKind, PieceKind},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tesuji {
    /// A piece that could be taken is lured away instead, and its square
    /// entered when it has gone.
    Spared,
    /// A piece is given up that does not help the defender, as another one
    /// would come back as a block.
    Cheaper,
    /// A piece is moved out of reach, as the defender would block with it.
    Saved,
    /// The defender blocks with a piece only to get it back and block again.
    Regained,
    /// A stronger piece is dropped first, as the weaker one is needed later.
    Dearer,
    /// A line of the attacker is cut, so that a pawn may be dropped.
    OwnLine,
    /// A defender is lured to where it stands in the way of another.
    TheirLine,
    /// A defender is given a hold on a square, so that a pawn may be dropped.
    Hold,
    /// A piece of the attacker is given up, and another like it dropped
    /// further along the same line.
    Replaced,
    /// A block that asks whether the piece that takes it promotes.
    Asked,
    /// A block with more than a pawn, where a pawn would do worse.
    Generous,
    /// A piece of the board blocks where nothing guards it.
    Stepped,
    /// A drop where nothing guards it.
    Bare,
    /// The attacker declines a promotion.
    Declined,
    /// The defender does.
    TheyDecline,
    /// A check that fails at first and has to be made possible.
    Prepared,
    /// A piece of the attacker stood in the way.
    Cleared,
    /// A piece given up where the line of one piece crosses what another sees.
    Crossing,
    /// A piece goes back to where it was.
    Back,
    /// Dropped from afar, and no nearer.
    Afar,
    /// Two pieces give check at once.
    Double,
    /// A defender lured to where the king would flee.
    Stopped,
    /// A piece is exchanged for a weaker one.
    Uneven,
    /// The king flees so that the attacker has to take a piece that did the
    /// defender harm.
    Yielded,
}

impl Tesuji {
    pub const ALL: [Tesuji; 24] = [
        Tesuji::Spared,
        Tesuji::Cheaper,
        Tesuji::Saved,
        Tesuji::Regained,
        Tesuji::Dearer,
        Tesuji::OwnLine,
        Tesuji::TheirLine,
        Tesuji::Hold,
        Tesuji::Replaced,
        Tesuji::Asked,
        Tesuji::Generous,
        Tesuji::Stepped,
        Tesuji::Bare,
        Tesuji::Declined,
        Tesuji::TheyDecline,
        Tesuji::Prepared,
        Tesuji::Cleared,
        Tesuji::Crossing,
        Tesuji::Back,
        Tesuji::Afar,
        Tesuji::Double,
        Tesuji::Stopped,
        Tesuji::Uneven,
        Tesuji::Yielded,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tesuji::Spared => "取らず手筋",
            Tesuji::Cheaper => "回収手筋",
            Tesuji::Saved => "逃げ駒",
            Tesuji::Regained => "玉方の回収",
            Tesuji::Dearer => "先打",
            Tesuji::OwnLine => "攻方ライン遮断",
            Tesuji::TheirLine => "玉方ライン遮断",
            Tesuji::Hold => "利きを与える打歩回避",
            Tesuji::Replaced => "打ち換え",
            Tesuji::Asked => "打診",
            Tesuji::Generous => "不利合駒",
            Tesuji::Stepped => "移動中合",
            Tesuji::Bare => "中合・捨合",
            Tesuji::Declined => "攻方不成",
            Tesuji::TheyDecline => "玉方不成",
            Tesuji::Prepared => "伏線",
            Tesuji::Cleared => "邪魔駒消去",
            Tesuji::Crossing => "焦点捨て",
            Tesuji::Back => "スイッチバック",
            Tesuji::Afar => "遠打",
            Tesuji::Double => "両王手",
            Tesuji::Stopped => "退路封鎖",
            Tesuji::Uneven => "不利交換",
            Tesuji::Yielded => "不利逃避",
        }
    }

    /// What one of them is worth. The rarer it is and the less it looks like
    /// a good move, the more.
    pub fn worth(self) -> f32 {
        match self {
            Tesuji::Spared | Tesuji::Cheaper | Tesuji::Saved | Tesuji::Regained => 3.0,
            Tesuji::Yielded => 2.5,
            Tesuji::OwnLine | Tesuji::Hold | Tesuji::Asked | Tesuji::Replaced => 2.5,
            Tesuji::TheirLine | Tesuji::Stepped | Tesuji::Dearer | Tesuji::TheyDecline => 2.0,
            Tesuji::Generous | Tesuji::Declined | Tesuji::Bare | Tesuji::Afar => 1.5,
            Tesuji::Cleared | Tesuji::Prepared | Tesuji::Back | Tesuji::Uneven => 1.2,
            Tesuji::Crossing | Tesuji::Double => 0.8,
            Tesuji::Stopped => 0.5,
        }
    }

    pub fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// One of them, with the zero-based ply of the move that shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub tesuji: Tesuji,
    pub ply: usize,
}

/// Which of them a line has, one bit for each.
pub fn mask(all: &[Shown]) -> u32 {
    all.iter().fold(0, |m, x| m | x.tesuji.bit())
}

/// What a set of them is worth.
pub fn worth(mask: u32) -> f32 {
    let has = |t: &&Tesuji| mask & t.bit() != 0;
    Tesuji::ALL.iter().filter(has).map(|t| t.worth()).sum()
}

/// Squares that differ at most between a plan that fails and the same plan
/// prepared, and what it takes at least to see it fail.
const CHANGED: usize = 4;
const TEMPTS: u64 = 30;

fn strength(k: PieceKind) -> u8 {
    match k {
        PieceKind::Pawn => 1,
        PieceKind::Lance | PieceKind::Knight => 2,
        PieceKind::Silver => 3,
        PieceKind::Gold => 4,
        PieceKind::Bishop => 6,
        PieceKind::Rook => 7,
        PieceKind::King => 0,
        k => k.as_hand_kind().map_or(0, |k| strength(k.to_piece_kind())),
    }
}

fn drop(k: PieceKind, to: Square) -> Move {
    Move {
        from: None,
        to,
        promote: false,
        drop_kind: Some(k),
    }
}

/// Is a square strictly between two others on a line?
fn between(a: Square, s: Square, b: Square) -> bool {
    course(a, b).is_some() && course(a, s) == course(a, b) && apart(a, s) < apart(a, b)
}

/// The same position with other pieces in hand: one less of a kind, or one
/// more.
fn held(b: &Board, color: Color, less: Option<usize>, more: Option<usize>) -> Option<Board> {
    let mut b = b.clone();
    let hand = b.hand_mut(color);
    if let Some(k) = less {
        hand[k] = hand[k].checked_sub(1)?;
    }
    if let Some(k) = more {
        hand[k] += 1;
    }
    Board::from_sfen_unchecked(&b.to_sfen()).ok()
}

/// Could the defender take a piece on this square, were it not guarded?
fn held_by_them(b: &Board, s: Square) -> bool {
    let king = b.king_sq(Color::White);
    is_attacked(b, s, Color::White) || king.is_some_and(|k| apart(k, s) == 1)
}

struct Look<'a> {
    judge: &'a mut Judge,
    line: &'a [Move],
    at: &'a [Board],
    /// The checks at each turn, one entry for each ply.
    checks: Vec<Vec<Move>>,
    shown: Vec<Shown>,
    /// Look for what stands in a line from the start, instead of what came
    /// there.
    latent: bool,
}

impl Look<'_> {
    fn add(&mut self, tesuji: Tesuji, ply: usize) {
        self.shown.push(Shown { tesuji, ply });
    }

    /// Does a check at this turn fail?
    fn fails(&mut self, ply: usize, check: &Move) -> bool {
        let after = self.at[ply].apply(*check);
        matches!(
            self.judge.answer(&after, &mut vec![]),
            Answer::Refuted { .. }
        )
    }

    /// The piece that gives itself up, and the one that takes it.
    fn lured(&self, ply: usize) -> Option<Move> {
        let reply = self.line.get(ply + 1)?;
        let king = self.at[ply + 1].king_sq(Color::White);
        (reply.to == self.line[ply].to && reply.from != king).then_some(*reply)
    }

    fn spared(&mut self, ply: usize) {
        let (m, n) = (self.line[ply], self.line.len());
        let Some(reply) = self.line.get(ply + 1).copied() else {
            return;
        };
        let king = self.at[ply + 1].king_sq(Color::White);
        let Some(s) = reply.from.filter(|&s| Some(s) != king && m.to != s) else {
            return;
        };
        // Only a piece that is lured, or that has to block, is spared.
        let takers = self.checks[ply].clone();
        for c in takers.iter().filter(|c| c.to == s && c.from != m.from) {
            let enters = |j: &usize| {
                let (b, x) = (&self.at[*j], &self.line[*j]);
                x.to == s && x.from == c.from && b.squares[s as usize].is_none()
            };
            if (ply + 2..n).step_by(2).any(|j| enters(&j)) && self.fails(ply, c) {
                self.add(Tesuji::Spared, ply);
                return;
            }
        }
    }

    /// Dropped pieces: why not a stronger or a weaker one?
    fn chosen(&mut self, ply: usize) {
        let m = self.line[ply];
        let Some(k) = m.drop_kind else {
            return;
        };
        let hand = self.at[ply].hand_black;
        let others = HandKind::ALL
            .into_iter()
            .map(HandKind::to_piece_kind)
            .filter(|&q| q != k && hand[q.index()] > 0)
            .map(|q| drop(q, m.to))
            .filter(|c| self.checks[ply].contains(c));
        for c in others.collect::<Vec<_>>() {
            let q = c.drop_kind.unwrap();
            // A line piece does all that a pawn or a lance does there.
            let covers = match k {
                PieceKind::Rook => matches!(q, PieceKind::Lance | PieceKind::Pawn),
                PieceKind::Lance | PieceKind::Gold | PieceKind::Silver => q == PieceKind::Pawn,
                _ => false,
            };
            if covers && self.fails(ply, &c) {
                self.add(Tesuji::Dearer, ply);
            }
        }
    }

    /// Another piece could be given up, but would come back as a block: the
    /// check mates if what is taken does not go to the defender's hand.
    fn kept(&mut self, ply: usize) {
        let m = self.line[ply];
        let b = self.at[ply].clone();
        let hand = |m: &Move| mover(&b, m).as_hand_kind();
        // This turn gives up something else, or nothing.
        let given = self.line.get(ply + 1).filter(|r| r.to == m.to);
        let own = given.and_then(|_| hand(&m));
        for c in self.checks[ply].clone() {
            let Some(q) = hand(&c).filter(|q| c != m && Some(*q) != own) else {
                continue;
            };
            // Else the defender has it already.
            if b.hand_white[q as usize] > 0 {
                continue;
            }
            let after = b.apply(c);
            let Answer::Refuted { reply, .. } = self.judge.answer(&after, &mut vec![]) else {
                continue;
            };
            if reply.to != c.to {
                continue;
            }
            let holds = legal_moves(&after).into_iter().all(|r| {
                let x = after.apply(r);
                let x = match r.to == c.to {
                    true => held(&x, Color::White, Some(q as usize), None),
                    false => Some(x),
                };
                x.is_some_and(|x| matches!(self.judge.wins(&x), Some((true, _))))
            });
            if holds {
                self.add(Tesuji::Cheaper, ply);
                return;
            }
        }
    }

    /// Pieces moved off the board square they stood on: in the way, or about
    /// to be taken?
    fn left(&mut self, ply: usize) {
        let (m, n) = (self.line[ply], self.line.len());
        let b = &self.at[ply];
        let Some(s) = m.from.filter(|_| ply + 2 < n) else {
            return;
        };
        let captures = b.squares[m.to as usize].is_some();
        let taken = self.line[ply + 1].to == m.to;
        let Some(gone) = cleared(b, s as usize) else {
            return;
        };
        if !captures && self.judge.within(&gone, (n - ply - 2) as u16) == Some(true) {
            self.add(Tesuji::Cleared, ply);
        }
        if taken || !held_by_them(b, s) {
            return;
        }
        // Another check would do without the piece, but not if the defender
        // held it.
        let k = b.squares[s as usize].and_then(|p| p.kind.as_hand_kind());
        let Some(lost) = k.and_then(|k| held(&gone, Color::White, None, Some(k as usize))) else {
            return;
        };
        for c in self.checks[ply].clone() {
            if c.from == Some(s) || !checking_moves(&gone).contains(&c) {
                continue;
            }
            let mut ends = |b: &Board| {
                let answer = self.judge.answer(&b.apply(c), &mut vec![]);
                matches!(answer, Answer::Mates)
            };
            if ends(&gone) && !ends(&lost) && self.fails(ply, &c) {
                self.add(Tesuji::Saved, ply);
                return;
            }
        }
    }

    /// A piece is dropped at this turn, and taken. Would another kind check
    /// there as well, but save the defender once he has it? `gone` is where
    /// the attacker would have had it from.
    fn comes_back(&mut self, ply: usize, kind: HandKind, gone: Square) -> bool {
        let (m, q) = (self.line[ply], kind as usize);
        let Some(k) = m.drop_kind else { return false };
        if self.line.get(ply + 1).is_none_or(|r| r.to != m.to) {
            return false;
        }
        let armed = held(&self.at[ply], Color::Black, None, Some(q));
        let other = drop(kind.to_piece_kind(), m.to);
        if !armed.is_some_and(|b| checking_moves(&b).contains(&other)) {
            return false;
        }
        let b = held(&self.at[ply + 2], Color::White, Some(k.index()), Some(q));
        let b = b.and_then(|b| cleared(&b, gone as usize));
        b.is_some_and(|b| matches!(self.judge.wins(&b), Some((false, _))))
    }

    /// What is taken is given up later. The attacker could have had another
    /// piece instead, which would come back as a block. To take that one would
    /// do if it were of the same kind.
    fn modest(&mut self, ply: usize) {
        let b = &self.at[ply];
        let prey = |m: &Move| b.squares[m.to as usize]?.kind.as_hand_kind();
        let Some(k) = prey(&self.line[ply]) else {
            return;
        };
        let kind = Some(k.to_piece_kind());
        let given = (ply + 2..self.line.len()).step_by(2);
        let given: Vec<usize> = given.filter(|&i| self.line[i].drop_kind == kind).collect();
        for c in self.checks[ply].clone() {
            let Some(q) = prey(&c).filter(|q| *q != k) else {
                continue;
            };
            if !given.iter().any(|&i| self.comes_back(i, q, c.to)) {
                continue;
            }
            let after = self.at[ply].apply(c);
            let poorer = held(&after, Color::Black, Some(q as usize), Some(k as usize));
            let mut mates = |b: &Board| {
                let answer = self.judge.answer(b, &mut vec![]);
                matches!(answer, Answer::Mates)
            };
            if poorer.is_some_and(|b| mates(&b)) && self.fails(ply, &c) {
                self.add(Tesuji::Cheaper, ply);
                return;
            }
        }
    }

    /// Would the defender be saved by a piece that he has not, but could have
    /// had if the attacker had played less well before?
    fn lacks(&mut self) {
        let (b, n) = (&self.at[0], self.line.len());
        let lacks: Vec<HandKind> = HandKind::ALL
            .into_iter()
            .filter(|&k| b.hand_white[k as usize] == 0)
            .collect();
        for k in lacks {
            let kind = k.to_piece_kind();
            let on = |color: Color| {
                (0..81u8).filter(move |&s| {
                    let p = b.squares[s as usize];
                    p.is_some_and(|p| p.color == color && p.kind.as_hand_kind() == Some(k))
                })
            };
            // One of the attacker's that stood where it could be taken.
            if on(Color::Black).next().is_some() {
                let other = held(b, Color::White, None, Some(k as usize));
                if other.is_some_and(|b| matches!(self.judge.wins(&b), Some((false, _)))) {
                    self.add(Tesuji::Saved, 0);
                }
            }
            // One of his own that the attacker could have taken.
            for s in on(Color::White).collect::<Vec<_>>() {
                let weaker = |m: &Move| m.drop_kind.is_some_and(|q| strength(q) < strength(kind));
                let given = (0..n).step_by(2).filter(|&i| weaker(&self.line[i]));
                if given
                    .collect::<Vec<_>>()
                    .into_iter()
                    .any(|i| self.comes_back(i, k, s))
                {
                    self.add(Tesuji::Cheaper, 0);
                }
            }
            // One that he may have given up before, to have it back in time.
            for i in (1..n).step_by(2) {
                let (b, m) = (&self.at[i], self.line[i]);
                let once = m.drop_kind == Some(kind) && b.hand_white[k as usize] == 1;
                let left = (n - i - 1) as u16;
                if once && matches!(self.judge.other_drops(b, &m, left), Some((1.., 0))) {
                    self.add(Tesuji::Regained, i);
                }
            }
        }
    }

    /// The king goes where the attacker takes a piece with the next check. If
    /// that piece were not there, fleeing elsewhere would have done.
    fn yielded(&mut self, ply: usize) {
        let (m, next) = (self.line[ply], self.line[ply + 1]);
        let b = &self.at[ply];
        let king = b.king_sq(Color::White);
        let prey = self.at[ply + 1].squares[next.to as usize];
        let flees = m.from == king && b.squares[m.to as usize].is_none();
        if !flees || prey.is_none() || next.to == m.to {
            return;
        }
        let Some(gone) = cleared(b, next.to as usize) else {
            return;
        };
        let free = legal_moves(&gone);
        let others = legal_moves(b).into_iter().filter(|r| {
            let quiet = r.from == king && *r != m && b.squares[r.to as usize].is_none();
            quiet && free.contains(r)
        });
        for r in others.collect::<Vec<_>>() {
            if matches!(self.judge.wins(&gone.apply(r)), Some((false, _))) {
                self.add(Tesuji::Yielded, ply);
                return;
            }
        }
    }

    /// A pawn is dropped that would have mated before something moved.
    fn pawn(&mut self, ply: usize) {
        let m = self.line[ply];
        if m.drop_kind != Some(PieceKind::Pawn) {
            return;
        }
        let (b, after) = (&self.at[ply], &self.at[ply + 1]);
        let Some(king) = b.king_sq(Color::White) else {
            return;
        };
        let replies = legal_moves(after);
        let (mut own, mut hold) = (false, false);
        for s in 0..81u8 {
            let came = self.line[..ply].iter().any(|x| x.to == s);
            if came == self.latent || b.squares[s as usize].is_none() || s == king {
                continue;
            }
            let Some(d) = cleared(b, s as usize) else {
                continue;
            };
            if !is_uchifuzume(&d, m) {
                continue;
            }
            if replies.iter().any(|r| r.from == Some(s) && r.to == m.to) {
                hold = true;
                continue;
            }
            let open = d.apply(m);
            own |= replies.iter().filter(|r| r.from == Some(king)).any(|r| {
                let guards = attackers_of(&open, r.to, Color::Black);
                let cut = |&q: &Square| {
                    let line = open.squares[q as usize].is_some_and(|p| slider(p.kind));
                    line && between(q, s, r.to)
                };
                guards.iter().any(cut)
            });
        }
        if own {
            self.add(Tesuji::OwnLine, ply);
        }
        if hold {
            self.add(Tesuji::Hold, ply);
        }
    }

    /// Does this check work only because a defender that was lured stands in
    /// the way of another?
    fn blocked(&mut self, ply: usize) {
        let m = self.line[ply];
        let b = &self.at[ply];
        let king = b.king_sq(Color::White);
        for s in 0..81u8 {
            let theirs = b.squares[s as usize].is_some_and(|p| p.color == Color::White);
            let mut lures = (0..ply).step_by(2).filter_map(|i| self.lured(i));
            let there = match self.latent {
                true => self.line[..ply].iter().all(|x| x.to != s),
                false => lures.any(|r| r.to == s),
            };
            if !theirs || !there || s == m.to || Some(s) == king {
                continue;
            }
            let Some(d) = cleared(b, s as usize) else {
                continue;
            };
            if !checking_moves(&d).contains(&m) {
                continue;
            }
            let open = d.apply(m);
            let through = |r: &&Move| {
                let line = |q: Square| open.squares[q as usize].is_some_and(|p| slider(p.kind));
                r.from.is_some_and(|q| line(q) && between(q, s, r.to))
            };
            let saves = legal_moves(&open);
            let saves: Vec<Board> = saves
                .iter()
                .filter(through)
                .map(|r| open.apply(*r))
                .collect();
            if saves
                .iter()
                .any(|b| matches!(self.judge.wins(b), Some((false, _))))
            {
                self.add(Tesuji::TheirLine, ply);
                return;
            }
        }
    }

    /// What the defender puts in the way.
    fn block(&mut self, ply: usize) {
        let (m, n) = (self.line[ply], self.line.len());
        let (b, after) = (&self.at[ply], &self.at[ply + 1]);
        let king = b.king_sq(Color::White);
        if b.squares[m.to as usize].is_some() || m.from.is_some() && m.from == king {
            return;
        }
        let bare = !held_by_them(after, m.to);
        let takes = self.line[ply + 1];
        let taken = takes.to == m.to;
        if bare {
            self.add(
                if m.from.is_some() {
                    Tesuji::Stepped
                } else {
                    Tesuji::Bare
                },
                ply,
            );
        }
        if taken {
            let other = Move {
                promote: !takes.promote,
                ..takes
            };
            let free = matches!(
                mover(&self.at[ply + 1], &takes),
                PieceKind::Pawn | PieceKind::Lance | PieceKind::Bishop | PieceKind::Rook
            );
            if free && self.checks[ply + 1].contains(&other) && self.fails(ply + 1, &other) {
                self.add(Tesuji::Asked, ply);
            }
        }
        let Some(k) = m.drop_kind.filter(|&k| k != PieceKind::Pawn) else {
            return;
        };
        if !taken {
            return;
        }
        let left = (n - ply - 1) as u16;
        let only = matches!(self.judge.other_drops(b, &m, left), Some((1.., 0)));
        if !only {
            return;
        }
        if legal_moves(b).contains(&drop(PieceKind::Pawn, m.to)) {
            self.add(Tesuji::Generous, ply);
        }
        // Later the same kind blocks again, and could not have without this.
        for later in (ply + 2..n).step_by(2) {
            let (b, x) = (&self.at[later], self.line[later]);
            let again = x.drop_kind == Some(k) && b.hand_white[k.index()] == 1;
            if again && b.hand_white[k.index()] >= self.at[ply].hand_white[k.index()] {
                let left = (n - later - 1) as u16;
                if matches!(self.judge.other_drops(b, &x, left), Some((1.., 0))) {
                    self.add(Tesuji::Regained, ply);
                    return;
                }
            }
        }
    }

    /// Does the defender not promote, as he would lose sooner?
    fn declined(&mut self, ply: usize) {
        let (m, n) = (self.line[ply], self.line.len());
        let b = &self.at[ply];
        let other = Move { promote: true, ..m };
        if m.promote || m.from.is_none() || !legal_moves(b).contains(&other) {
            return;
        }
        // A piece that gains nothing by staying as it is.
        let free = matches!(
            mover(b, &m),
            PieceKind::Pawn | PieceKind::Lance | PieceKind::Bishop | PieceKind::Rook
        );
        let left = (n - ply - 1) as u16;
        let sooner =
            left >= 3 && self.judge.within(&b.apply(other), left.saturating_sub(2)) == Some(true);
        if free && sooner {
            self.add(Tesuji::TheyDecline, ply);
        }
    }

    fn plain(&mut self, ply: usize) {
        let (m, n) = (self.line[ply], self.line.len());
        let (b, after) = (&self.at[ply], &self.at[ply + 1]);
        let Some(king) = b.king_sq(Color::White) else {
            return;
        };
        let piece = mover(b, &m);
        let givers = attackers_of(after, king, Color::Black);
        let promoted = Move { promote: true, ..m };
        if ply + 1 < n && held_back(b, &m) && self.checks[ply].contains(&promoted) {
            self.add(Tesuji::Declined, ply);
        }
        if givers.len() > 1 {
            self.add(Tesuji::Double, ply);
        }
        if let Some(reply) = self.lured(ply) {
            let takes = legal_moves(after).into_iter().filter(|r| r.to == m.to);
            let mut from: Vec<Square> = takes.filter_map(|r| r.from).collect();
            from.retain(|&s| s != king);
            from.sort_unstable();
            from.dedup();
            let line = from.iter().any(|&s| {
                let p = after.squares[s as usize];
                p.is_some_and(|p| slider(p.kind))
            });
            if line && from.len() > 1 && b.squares[m.to as usize].is_none() {
                self.add(Tesuji::Crossing, ply);
            }
            // At the end it stands where the king would flee.
            let end = &self.at[n];
            let stays = self.line[ply + 2..]
                .iter()
                .all(|x| x.to != reply.to && x.from != Some(reply.to));
            let near = end.king_sq(Color::White).map(|k| apart(k, reply.to));
            if stays && near == Some(1) {
                let gone = cleared(end, reply.to as usize);
                if gone.is_some_and(|d| !self.judge.is_mate(&d)) {
                    self.add(Tesuji::Stopped, ply);
                }
            }
        }
        let gone = self.line.get(ply + 1).is_some_and(|r| r.to == m.to);
        if let Some(s) = m.from.filter(|_| gone && slider(piece)) {
            // Given up, and another one like it dropped on the same line.
            let base = piece.as_hand_kind().map(HandKind::to_piece_kind);
            let like = |j: &usize| {
                let x = &self.line[*j];
                let king = self.at[*j].king_sq(Color::White).unwrap_or(king);
                x.drop_kind == base
                    && x.to != s
                    && course(king, x.to) == course(king, s)
                    && course(king, s).is_some()
            };
            if let Some(j) = (ply + 2..n).step_by(2).find(like) {
                self.add(Tesuji::Replaced, j);
            }
        }
        let prey = b.squares[m.to as usize];
        if gone && prey.is_some_and(|p| strength(p.kind) + 1 < strength(piece)) {
            self.add(Tesuji::Uneven, ply);
        }
        // From afar, where every nearer square fails.
        let far = m.drop_kind.is_some_and(slider) && apart(king, m.to) > 1;
        if far && ply + 1 < n {
            let same: Vec<Move> = self.checks[ply]
                .iter()
                .filter(|c| c.drop_kind == m.drop_kind && c.to != m.to)
                .filter(|c| course(king, c.to) == course(king, m.to))
                .copied()
                .collect();
            if !same.is_empty() && same.iter().all(|c| self.fails(ply, c)) {
                self.add(Tesuji::Afar, ply);
            }
        }
    }

    /// The plan that wins later was there before, and tempting, but failed. In
    /// between hardly anything changed.
    fn prepared(&mut self) {
        let n = self.line.len();
        for later in (4..n).step_by(2) {
            let m = self.line[later];
            for ply in (0..later - 2).step_by(2) {
                let (a, b) = (&self.at[ply], &self.at[later]);
                let changed = (0..81).filter(|&s| a.squares[s] != b.squares[s]).count();
                let same = a.king_sq(Color::White) == b.king_sq(Color::White);
                if !same || self.line[ply] == m || !self.checks[ply].contains(&m) {
                    continue;
                }
                let after = a.apply(m);
                if changed <= CHANGED && self.fails(ply, &m) {
                    // It takes a while to see that it fails.
                    let saved = after.apply(self.saves(&after));
                    let cost = self.judge.effort(&saved, 2_000);
                    if cost >= TEMPTS {
                        self.add(Tesuji::Prepared, ply);
                    }
                }
                break;
            }
        }
    }

    /// A reply that saves the king from a check that fails.
    fn saves(&mut self, after: &Board) -> Move {
        match self.judge.answer(after, &mut vec![]) {
            Answer::Refuted { reply, .. } => reply,
            _ => unreachable!("the check fails"),
        }
    }

    fn back(&mut self) {
        let n = self.line.len();
        for ply in (0..n).step_by(2) {
            let Some(s) = self.line[ply].from else {
                continue;
            };
            // Follow the piece.
            let (mut now, mut moved) = (self.line[ply].to, 1);
            for j in ply + 1..n {
                let x = self.line[j];
                if x.to == now {
                    break;
                }
                if x.from == Some(now) {
                    now = x.to;
                    moved += 1;
                    if now == s && moved > 1 {
                        self.add(Tesuji::Back, j);
                        break;
                    }
                }
            }
        }
    }
}

impl<'a> Look<'a> {
    fn new(judge: &'a mut Judge, line: &'a [Move], at: &'a [Board], latent: bool) -> Self {
        let turn = |i: usize| match i % 2 {
            0 => checking_moves(&at[i]),
            _ => vec![],
        };
        Self {
            judge,
            line,
            at,
            checks: (0..line.len()).map(turn).collect(),
            shown: vec![],
            latent,
        }
    }
}

/// Every tesuji of a line that mates, in the order of its plies.
pub fn tesuji(judge: &mut Judge, line: &[Move], at: &[Board]) -> Vec<Shown> {
    let mut look = Look::new(judge, line, at, false);
    for ply in 0..line.len() {
        if ply % 2 == 1 {
            look.block(ply);
            look.declined(ply);
            look.yielded(ply);
            continue;
        }
        look.plain(ply);
        look.spared(ply);
        look.chosen(ply);
        look.kept(ply);
        look.modest(ply);
        look.left(ply);
        look.pawn(ply);
        look.blocked(ply);
    }
    look.prepared();
    look.back();
    let mut shown = look.shown;
    shown.sort_by_key(|x| (x.ply, x.tesuji));
    shown.dedup();
    shown
}

/// Tesuji that the line would have if a piece that is there from the start
/// came there first, by an earlier check or a reply to one, or if a piece that
/// the defender lacks could have been his.
pub fn latent(judge: &mut Judge, line: &[Move], at: &[Board]) -> u32 {
    let mut look = Look::new(judge, line, at, true);
    for ply in (0..line.len()).step_by(2) {
        look.pawn(ply);
        look.blocked(ply);
    }
    look.lacks();
    mask(&look.shown)
}
