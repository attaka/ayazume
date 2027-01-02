//! Drafts: mates whose best line has drops that could be no other, while other
//! checks may still mate as well.
//!
//! Hardly any complete work is one step away from another that has one more
//! such drop. Drafts are far more common, and there are ways from one to the
//! next on which the other mates go one by one.
use super::{
    diagram::Diagram,
    dice::Dice,
    judge::{Answer, Judge},
    motif::{course, slider, worth},
    role::loose,
    score::{apart, mover},
};
use rust_tsume::{
    board::{Board, Move},
    movegen::checking_moves,
    piece::{Color, PieceKind},
};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Draft {
    pub diagram: Diagram,
    pub line: Vec<Move>,
    pub at: Vec<Board>,
    /// Blocks, and drops from afar, that could be no other.
    pub only: (usize, usize),
    /// The kinds of these blocks, one bit for each.
    kinds: u8,
    /// Checks of the line beside which another one mates.
    pub cooked: usize,
    /// Other mates at the last move.
    pub last: usize,
    /// Apart from what the fields above add to it.
    merit: f32,
}

impl Draft {
    /// None if there is no such drop, if it cannot be told, or if the shelf has
    /// better ones already. That is asked after every check of the line, as it
    /// takes long to see what else mates.
    pub fn new(
        judge: &mut Judge,
        shelf: &Drafts,
        d: &Diagram,
        line: Vec<Move>,
        at: Vec<Board>,
    ) -> Option<Self> {
        let n = line.len();
        let king = |ply: usize| at[ply].king_sq(Color::White);
        let afar = |ply: &usize| {
            let m = &line[*ply];
            let far = king(*ply).is_some_and(|k| apart(k, m.to) > 1);
            far && m.drop_kind.is_some_and(slider)
        };
        let mut left = (0..n - 1).step_by(2).filter(afar).count();
        let (mut blocks, mut kinds) = (0, 0);
        for ply in (1..n).step_by(2) {
            let m = &line[ply];
            let Some(k) = m.drop_kind.filter(|&k| k != PieceKind::Pawn) else {
                continue;
            };
            let others = judge.other_drops(&at[ply], m, (n - ply - 1) as u16);
            if matches!(others, Some((1.., 0))) {
                blocks += 1;
                kinds |= 1 << k.index();
            }
        }
        let end = &at[n - 1];
        let mates = |m: &&Move| **m != line[n - 1] && judge.is_mate(&end.apply(**m));
        let last = checking_moves(end).iter().filter(mates).count();
        let mut x = Self {
            diagram: d.clone(),
            only: (blocks, 0),
            kinds,
            cooked: 0,
            last,
            merit: 0.0,
            line,
            at,
        };
        x.merit = x.look(judge);
        if !shelf.may_take(&x, left) {
            return None;
        }
        x.merit -= LOOSE * loose(judge, &x.at[0], &x.line) as f32;
        let mut saviours = vec![];
        // The last checks take the least time.
        for ply in (0..n - 1).step_by(2).rev() {
            if !shelf.may_take(&x, left) {
                return None;
            }
            let (b, m) = (&x.at[ply], &x.line[ply]);
            let king = b.king_sq(Color::White)?;
            let afar = apart(king, m.to) > 1 && m.drop_kind.is_some_and(slider);
            // Other mates, other squares on the same line, and both at once.
            let (mut mates, mut others, mut alike) = (false, 0, false);
            for check in checking_moves(b).iter().filter(|c| *c != m) {
                let same = afar
                    && check.drop_kind == m.drop_kind
                    && course(king, check.to) == course(king, m.to);
                others += same as usize;
                if mates && !same {
                    continue;
                }
                match judge.answer(&b.apply(*check), &mut saviours) {
                    Answer::Refuted { .. } => {}
                    Answer::Open => return None,
                    Answer::Mates => {
                        mates = true;
                        alike |= same;
                    }
                }
            }
            left -= afar as usize;
            x.cooked += mates as usize;
            x.only.1 += (others > 0 && !alike) as usize;
        }
        (x.only != (0, 0)).then_some(x)
    }

    /// The part of the merit that has nothing to do with other mates.
    fn look(&self, judge: &mut Judge) -> f32 {
        let (line, at) = (&self.line, &self.at);
        let given: f32 = (0..line.len() - 1)
            .step_by(2)
            .filter(|&ply| line[ply + 1].to == line[ply].to)
            .map(|ply| worth(mover(&at[ply], &line[ply]), line[ply].from.is_none()))
            .sum();
        // How long it takes to find a mate was told when it was found.
        let deep = judge.wins(&at[0]).map_or(0, |x| x.1);
        let hand: u8 = self.diagram.hand.iter().sum();
        let takes = at[0].squares[line[0].to as usize].is_some();
        0.02 * line.len() as f32 + DEEP * (deep as f32 + 1.0).log2() + 0.15 * given
            - 0.06 * self.diagram.pieces() as f32
            - 0.05 * f32::from(hand)
            - if takes { 0.3 } else { 0.0 }
            - if self.last > 0 { 0.2 } else { 0.0 }
            - 0.05 * self.last.min(4) as f32
    }

    /// Where it would belong, and what it would count for, with so many drops
    /// from afar and so many other mates.
    fn rank(&self, drops: usize, cooked: usize) -> (Cell, f32) {
        let blocks = self.only.0;
        let flaws = cooked + (self.last > 0) as usize;
        let merit = self.merit + (blocks + drops) as f32 + 0.5 * blocks.min(drops) as f32
            - 0.4 * cooked as f32;
        ((self.kinds, blocks, drops, flaws.min(FLAWS)), merit)
    }

    fn merit(&self) -> f32 {
        self.rank(self.only.1, self.cooked).1
    }

    fn cell(&self) -> Cell {
        self.rank(self.only.1, self.cooked).0
    }

    fn ending(&self) -> &[Move] {
        &self.line[self.line.len().saturating_sub(3)..]
    }
}

/// What blocks, how often, drops from afar, and how far it is from being
/// complete.
type Cell = (u8, usize, usize, usize);

/// The best drafts of every kind.
#[derive(Clone, Default)]
pub struct Drafts(BTreeMap<Cell, Vec<Draft>>);

/// What a draft loses for a piece that its line hardly needs, and gains
/// each time twice as many positions have to be looked at to find the mate.
const LOOSE: f32 = 0.6;
const DEEP: f32 = 0.3;
const FLAWS: usize = 5;
const PER_CELL: usize = 16;
const PER_END: usize = 3;
const TOP: usize = 60;

impl Drafts {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_all(self) -> impl Iterator<Item = Draft> {
        self.0.into_values().flatten()
    }

    /// Could it find a place, with up to `more` drops from afar and any number
    /// of other mates?
    fn may_take(&self, x: &Draft, more: usize) -> bool {
        let (blocks, drops) = x.only;
        (drops..=drops + more).any(|drops| {
            let mut ranks = (x.cooked..=FLAWS.max(x.cooked)).map(|n| x.rank(drops, n));
            blocks + drops > 0 && ranks.any(|(cell, merit)| self.takes(x.ending(), cell, merit))
        })
    }

    fn takes(&self, ending: &[Move], cell: Cell, merit: f32) -> bool {
        let Some(v) = self.0.get(&cell) else {
            return true;
        };
        let better = || v.iter().filter(|y| y.merit() >= merit);
        better().count() < PER_CELL && better().filter(|y| y.ending() == ending).count() < PER_END
    }

    /// Put it where it belongs, if it is better than what is there.
    pub fn place(&mut self, x: Draft) -> bool {
        let (cell, merit) = (x.cell(), x.merit());
        let fits = self.takes(x.ending(), cell, merit);
        let v = self.0.entry(cell).or_default();
        if !fits || v.iter().any(|y| y.line == x.line && y.merit() >= merit) {
            return false;
        }
        v.retain(|y| y.line != x.line);
        let alike = |y: &Draft| y.ending() == x.ending();
        if v.iter().filter(|y| alike(y)).count() >= PER_END {
            // The list is in order, so the last one is the worst.
            v.remove(v.iter().rposition(alike).unwrap());
        }
        let i = v.partition_point(|y| y.merit() >= merit);
        v.insert(i, x);
        v.truncate(PER_CELL);
        true
    }

    /// One to go on from: one of the best, half the time of those with the same
    /// kinds of blocks, as some kinds are much easier to bring about.
    pub fn choose(&self, dice: &mut Dice) -> Option<&Draft> {
        let mut all: Vec<&Draft> = self.0.values().flatten().collect();
        if all.is_empty() {
            return None;
        }
        if dice.below(2) == 0 {
            let mut kinds: Vec<u8> = self.0.keys().map(|c| c.0).collect();
            kinds.dedup();
            let kinds = kinds[dice.below(kinds.len())];
            all.retain(|x| x.kinds == kinds);
        }
        all.sort_by(|a, b| b.merit().total_cmp(&a.merit()));
        all.truncate(TOP);
        Some(all[dice.below(all.len()).min(dice.below(all.len()))])
    }
}
