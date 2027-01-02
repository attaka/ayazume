//! Exact length under a profile: a depth-bounded df-pn search whose defender
//! nodes apply the same futile-block rules as [`crate::Search`]. A position is
//! refuted or proven per horizon, so the first proven odd horizon is the
//! length. A result never depends on the path: within a zero-cost chain
//! (block, recapture) a repetition refutes, and a refutation that relied on
//! it is not stored below the repeated position.
use crate::pvs::Longer;
use crate::{Board, Color, FastMap, Move, Profile};
use rust_tsume::{
    board::{file_of, make_sq, rank_of, MoveUndo, Square},
    movegen::{
        attackers_of, captures_on, checking_moves_into, count_evasions, evasion_moves_into,
        in_check, is_attacked, CheckView,
    },
    piece::PieceKind,
    proof::{ProofDag, ProofDagNode, ProofId},
    tt_dfpn::{hand_geq, pack_hand},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;

const INF: u32 = 1 << 30;
/// The largest proof or disproof number of a position that is still open. A
/// sum that ran into INF would pass for a refutation.
const MANY: u32 = INF - 1;
/// No repetition: larger than any index into the path.
const FREE: usize = usize::MAX;
/// All hands on one board share a set, and blocks make many of them.
const WAYS: usize = 16;
/// Refuted at every horizon.
const FAR: i16 = 30_000;
/// Weight of an entry taken over from a strict mate, in nodes.
const LEARNED: u64 = 100_000;
/// Plies after a recapture within which the position before the block must
/// recur (MidV3).
const RETURN: u16 = 4;

#[derive(Debug)]
pub struct Stop;
type Step<T> = Result<T, Stop>;

#[derive(Clone, Copy)]
struct Slot {
    key: u64,
    key2: u32,
    hand: u32,
    pn: u32,
    dn: u32,
    work: u32,
    /// Horizon of pn and dn.
    h: i16,
    refuted: i16,
    proven: i16,
    /// The same bounds as far as they hold for every smaller (refuted) or
    /// larger (proven) hand of the attacker.
    low: i16,
    up: i16,
    /// Like proven, but only by proofs that rest on no assumed length.
    safe: i16,
}
const EMPTY: Slot = Slot {
    key: 0,
    key2: 0,
    hand: 0,
    pn: 1,
    dn: 1,
    work: 0,
    h: -1,
    refuted: -1,
    proven: i16::MAX,
    low: -1,
    up: i16::MAX,
    safe: i16::MAX,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key(u64, u32, u32);
impl Key {
    fn salted(self, salt: u64) -> Self {
        let s = (salt + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Key(self.0 ^ s, self.1 ^ (s >> 29) as u32, self.2)
    }
}

/// The tags of a set fill one cache line.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Tags([u32; WAYS]);

/// Ways of a set, the first in the lowest bit.
struct Ways(u32);
impl Iterator for Ways {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let j = self.0.trailing_zeros() as usize;
        self.0 &= self.0.wrapping_sub(1);
        (j < WAYS).then_some(j)
    }
}

#[derive(Clone, Copy)]
struct Res {
    pn: u32,
    dn: u32,
    /// Smallest path index of a repeated position this refutation rests on.
    rep: usize,
    /// The result does not depend on an exact allowance, so a better hand
    /// keeps a mate and a worse hand keeps a refutation.
    mono: bool,
    /// The mate rests on no assumed length.
    sure: bool,
}
const WON: Res = Res {
    pn: 0,
    dn: INF,
    rep: FREE,
    mono: true,
    sure: true,
};
const LOST: Res = Res {
    pn: INF,
    dn: 0,
    rep: FREE,
    mono: true,
    sure: true,
};
const fn open(pn: u32, dn: u32) -> Res {
    Res {
        pn,
        dn,
        rep: FREE,
        mono: false,
        sure: false,
    }
}

#[derive(Clone, Copy)]
struct Child {
    mv: Move,
    key: Key,
    res: Res,
    group: u16,
    block: bool,
    /// Mated by taking it, which the longest other reply has to allow.
    taken: bool,
    /// Proven only through a recapture at the full horizon.
    pending: bool,
}

/// What a kept length rests on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Trust {
    Assumed,
    Sure,
    /// A strict mate, which a better hand keeps.
    Strict,
}

/// What [`Exact::refine`] tried on the longest lines with one share of nodes.
struct Trail {
    share: u64,
    failed: std::collections::HashSet<(u64, u16)>,
    shortened: std::collections::HashSet<(u64, u16)>,
}

impl Trail {
    // For a line of n plies. The longer it is, the less each position may
    // cost if all of them are to be asked soon.
    fn along(n: u16) -> Self {
        const LONG: u16 = 150;
        Self::new(if n < LONG { 16_000 } else { 1_000 })
    }

    fn new(share: u64) -> Self {
        Self {
            share,
            failed: Default::default(),
            shortened: Default::default(),
        }
    }
}

#[derive(Default)]
struct Doubts {
    list: Vec<(Board, u16)>,
    seen: std::collections::HashSet<(u64, u16)>,
    /// The strategy has a gap.
    stale: bool,
    /// Positions with a block that no known mate answers. The mate may have
    /// been taken back since, or the block sends the attacker back.
    loose: std::collections::HashSet<(u64, u16)>,
}

/// How far [`Exact::minimize_on`] has come.
pub struct Effort {
    /// Horizons are 2k - 1. All up to low are refuted.
    low: u16,
    share: u64,
    trail: Option<Trail>,
    /// Return at a shorter length that rests on assumed ones, unless it is
    /// the one put off.
    pub pause: bool,
    pub put_off: Option<u16>,
}

impl Default for Effort {
    fn default() -> Self {
        Self {
            low: 0,
            share: 50_000,
            trail: None,
            pause: false,
            put_off: None,
        }
    }
}

/// How another reply compares with the one in the line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    Equal,
    /// Mated within this many plies after the reply.
    Shorter(u16),
    /// Outlasts the line, but the profile skips the block.
    Futile,
    Longer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inspection {
    Shorten,
    Prove,
    Block,
    Surplus,
    Collect,
}

impl Inspection {
    fn first(h: u16) -> Self {
        if h > 2 {
            Self::Shorten
        } else {
            Self::Prove
        }
    }
}

/// How the length of a line compares with the least one from its start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Open,
    /// A mate within it is proven, and a shorter one is refuted.
    Least,
    Shorter,
    /// No mate within it, as when a longer defence always leaves a piece.
    Longer,
}

/// Result of [`Exact::variations`]. Replies are zero-based offsets.
#[derive(Default, Debug)]
pub struct Variations {
    /// Every reply in these is known to last as long as any and to leave the
    /// attacker no piece, those of the given line included.
    pub lines: std::collections::BTreeSet<Vec<String>>,
    /// The same but for some reply of the given line that is still open.
    pub pending: std::collections::BTreeSet<Vec<String>>,
    pub replies: Vec<(usize, Move, Reply)>,
    pub open: Vec<(usize, Move)>,
    /// Last incomplete operation for each entry of open, in the same order.
    pub stages: Vec<Inspection>,
    /// Lines that differ from the given one by an equal check first.
    pub others: std::collections::BTreeSet<Vec<String>>,
    /// Checks beside those of the line that may still mate as soon.
    pub open_checks: usize,
    pub target: Target,
    pub rounds: u8,
    pub nodes: u64,
}

pub struct Exact {
    attacker: Color,
    policy: Profile,
    dominance: bool,
    // Tags alone decide most lookups, so they are kept apart. 0 is empty.
    tags: Vec<Tags>,
    table: Vec<[Slot; WAYS]>,
    mask: usize,
    budget: u64,
    deadline: Option<Instant>,
    stop: Option<Arc<AtomicBool>>,
    pub nodes: u64,
    path: Vec<(Key, u16)>,
    tails: FastMap<u64, bool>,
    /// Answers of [`Exact::spares`] by position and length, and the questions
    /// left open for want of nodes.
    spared: FastMap<u64, bool>,
    unsettled: std::collections::HashSet<u64>,
    glanced: std::collections::HashSet<(u64, u16)>,
    /// Lengths of known mates, for when the table drops them, and how many
    /// to keep at most.
    learned: FastMap<Key, (u16, Trust)>,
    room: usize,
    /// Take the known lengths of the replies for the least ones when a block
    /// is judged. Mates found so are assumed, and refutations hold anyway.
    bold: bool,
    /// By the squares of a reply: how often it refuted a mate, and how often
    /// it was tried for that.
    replies: Vec<(u32, u32)>,
    children: Vec<Vec<Child>>,
    moves: Vec<Vec<Move>>,
}

impl Exact {
    pub fn new(root: &Board, policy: Profile, table_mb: usize) -> Self {
        let sets = (table_mb.max(1) << 20) / (std::mem::size_of::<Slot>() + 4) / WAYS;
        let sets = 1usize << (usize::BITS - 1 - sets.leading_zeros());
        Self {
            attacker: root.turn,
            policy,
            dominance: root.king_sq(root.turn).is_none(),
            tags: vec![Tags([0; WAYS]); sets],
            table: vec![[EMPTY; WAYS]; sets],
            mask: sets - 1,
            budget: u64::MAX,
            deadline: None,
            stop: None,
            nodes: 0,
            path: vec![],
            tails: FastMap::default(),
            spared: FastMap::default(),
            unsettled: Default::default(),
            glanced: Default::default(),
            learned: FastMap::default(),
            room: (table_mb << 14).min(1 << 23),
            bold: false,
            replies: vec![(0, 0); 88 * 81],
            children: vec![],
            moves: vec![],
        }
    }

    pub fn policy(&self) -> Profile {
        self.policy
    }

    /// Limits for the following calls, counted from now.
    pub fn allow(&mut self, nodes: u64, deadline: Option<Instant>) {
        self.budget = self.nodes.saturating_add(nodes);
        self.deadline = deadline;
    }

    /// End the following calls as a deadline does once `stop` is raised.
    pub fn stop_on(&mut self, stop: Option<Arc<AtomicBool>>) {
        self.stop = stop;
    }

    pub fn stopped(&self) -> bool {
        (self.stop.as_ref()).is_some_and(|s| s.load(Ordering::Relaxed))
    }

    fn late(&self) -> bool {
        self.stopped() || self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    /// Is there a mate within h plies from b, whichever side is to move?
    pub fn within(&mut self, b: &Board, h: u16) -> Step<bool> {
        self.path.clear();
        self.children.clear();
        self.moves.clear();
        let r = self.prove(&mut b.clone(), h)?;
        debug_assert!(r.pn == 0 || r.dn == 0);
        Ok(r.pn == 0)
    }

    // Is the position after m mated within h? None if undecided after the
    // given number of nodes.
    fn asked(&mut self, b: &mut Board, m: Move, h: u16, nodes: u64) -> Option<bool> {
        if let Some(known) = self.known(b, m, h) {
            return Some(known);
        }
        self.tried(&b.apply(m), h, nodes).ok().flatten()
    }

    // Is there a mate within h plies from b? None if undecided after the
    // given number of nodes.
    fn tried(&mut self, b: &Board, h: u16, nodes: u64) -> Step<Option<bool>> {
        let k = self.key(b);
        let known = self.look(k, h);
        if let Some(r) = known.filter(|r| r.pn == 0 || r.dn == 0) {
            return Ok(Some(r.pn == 0));
        }
        if self.kept(k).is_some_and(|x| x.0 <= h) {
            return Ok(Some(true));
        }
        let (limit, depth) = (self.budget, self.path.len());
        self.budget = limit.min(self.nodes.saturating_add(nodes));
        let r = self.prove(&mut b.clone(), h);
        self.path.truncate(depth);
        self.budget = limit;
        match r {
            Err(Stop) if self.over() => Err(Stop),
            r => Ok(r.ok().map(|r| r.pn == 0)),
        }
    }

    fn over(&self) -> bool {
        self.past(self.budget)
    }

    // A search that is out of time spends no more nodes, so a loop must not
    // go by these alone.
    fn past(&self, end: u64) -> bool {
        self.nodes >= end || self.late()
    }

    fn known(&self, b: &Board, m: Move, h: u16) -> Option<bool> {
        match self.look(self.child_key(b, m), h) {
            Some(r) if r.pn == 0 => Some(true),
            Some(r) if r.dn == 0 => Some(false),
            _ => None,
        }
    }

    /// Length of the strategy behind a proof of h plies, often below h.
    fn longest(&self, b: &mut Board, h: u16, seen: &mut FastMap<u64, u16>) -> u16 {
        if h == 0 {
            return 0;
        }
        if let Some(&n) = seen.get(&(b.hash ^ u64::from(h))) {
            return n;
        }
        let mut n = 0;
        if b.turn == self.attacker {
            // A mate at once is stored without the move.
            n = self.least(self.key(b), h).unwrap_or(h);
            if let Some((d, m)) = self.quickest(b, n) {
                let undo = b.make_move(m);
                n = n.min(self.longest(b, d, seen) + 1);
                b.unmake_move(m, undo);
            }
        } else if self.look(self.key(b), 0).is_none_or(|r| r.pn != 0) {
            let (mut real, mut blocks) = (vec![], vec![]);
            evasion_moves_into(b, &mut real, &mut blocks);
            let first_block = real.len();
            real.extend(blocks);
            for (i, &m) in real.iter().enumerate() {
                if self.known(b, m, h - 1) != Some(true) {
                    if i < first_block {
                        n = h;
                    }
                    continue;
                }
                let undo = b.make_move(m);
                n = n.max(self.longest(b, h - 1, seen) + 1);
                b.unmake_move(m, undo);
            }
            n = n.max(2);
        }
        seen.insert(b.hash ^ u64::from(h), n);
        n
    }

    /// Take over the lengths in a replayed strict mate of the root and return
    /// its own. No profile lengthens a strict mate, and a better hand keeps it.
    pub fn learn(&mut self, root: &Board, dag: &ProofDag) -> u16 {
        self.learn_at(&mut root.clone(), dag, dag.root, &mut FastMap::default())
    }

    fn learn_at(
        &mut self,
        b: &mut Board,
        dag: &ProofDag,
        id: ProofId,
        seen: &mut FastMap<(u32, u64), u16>,
    ) -> u16 {
        // One node may serve several hands.
        if let Some(&n) = seen.get(&(id.0, b.hash)) {
            return n;
        }
        let mut n = 0;
        let one;
        let moves = match &dag.nodes[id.0 as usize] {
            ProofDagNode::Mated => return 0,
            ProofDagNode::Attack { mv, child } => {
                one = [(*mv, *child)];
                &one[..]
            }
            ProofDagNode::Defend { replies } => &replies[..],
        };
        for &(m, child) in moves {
            let undo = b.make_move(m);
            n = n.max(1 + self.learn_at(b, dag, child, seen));
            b.unmake_move(m, undo);
        }
        seen.insert((id.0, b.hash), n);
        // Hands of one board share a few slots, so skip what a lesser hand
        // shows. The weight lets the entry outlast the search to come.
        let k = self.key(b);
        if self.least(k, n).is_none() {
            self.store(k, n, WON, LEARNED);
        }
        // Short mates are soon found again, and there are many of them.
        if n > 4 && self.learned.len() < self.room / 2 {
            self.learned.insert(k, (n, Trust::Strict));
        }
        n
    }

    // Shorten a known mate from its end: ask of the positions on the longest
    // line, last first, for a mate two plies shorter, and go on with the new
    // longest line after each success. Returns the length reached, which need
    // not be the least once it is small enough.
    fn refine(&mut self, root: &Board, mut n: u16, enough: u16, trail: &mut Trail) -> Step<u16> {
        const NEAR: usize = 8;
        const PATIENCE: u64 = 40;
        // Small shares are asked of every position: samples alone pass over
        // the same cheap gain each time.
        const FULL: u64 = 16_000;
        let budget = self.budget;
        let share = trail.share;
        let full = share <= FULL;
        let mut line = self.spine(root, n, share);
        let mut since = self.nodes;
        loop {
            // The end of the line can take any time without a gain at its
            // start, which may be within reach by itself.
            let patience = match full {
                true => PATIENCE.max(line.len() as u64),
                false => PATIENCE,
            };
            if self.nodes - since > patience * share {
                return Ok(n);
            }
            let (mut misses, mut skip) = (0, 0);
            let mut better = None;
            for (i, (b, h)) in line.iter().enumerate().rev() {
                if b.turn != self.attacker || *h < 3 {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let mut r = Err(Stop);
                if !trail.failed.contains(&(b.hash, *h)) {
                    self.budget = budget.min(self.nodes.saturating_add(share));
                    r = self.within(b, h - 2);
                    let out = r.is_err() && (self.nodes < self.budget || self.budget == budget);
                    self.budget = budget;
                    if out {
                        return Err(Stop);
                    }
                }
                match r {
                    // The table can lose the shorter mate again. Counting it
                    // twice could go on forever, so look further up instead.
                    Ok(true) => {
                        self.keep(&mut b.clone(), h - 2);
                        if trail.shortened.insert((b.hash, *h)) {
                            better = Some(i);
                            break;
                        }
                    }
                    Ok(false) => {}
                    Err(Stop) => {
                        trail.failed.insert((b.hash, *h));
                        // Harder with every ply from here on, so take
                        // samples of the rest only.
                        if !full {
                            misses += 1;
                            skip = (1 << misses) / NEAR;
                        }
                    }
                }
            }
            let Some(i) = better else {
                *trail = Trail::new(share * 4);
                return Ok(n);
            };
            // The line stays the same up to the last position that keeps its
            // length: there another reply lasts as long now.
            let mut at = i;
            while at > 0 && self.lift(&line[at - 1].0, line[at - 1].1) {
                at -= 1;
            }
            line.truncate(at.max(1));
            let (b, h) = line.pop().expect("a line has a first position");
            line.extend(self.spine(&b, h, share));
            if line[0].1 < n {
                since = self.nodes;
            }
            n = line[0].1;
            if n <= enough {
                return Ok(n);
            }
        }
    }

    // The longest line of the strategy behind a proof of h plies: every
    // position with its proven horizon.
    fn spine(&mut self, root: &Board, mut h: u16, share: u64) -> Vec<(Board, u16)> {
        let mut out = vec![];
        let mut b = root.clone();
        loop {
            h = self.proven(self.key(&b), h).unwrap_or(h);
            out.push((b.clone(), h));
            if h < 2 {
                return out;
            }
            self.recall(&b);
            if b.turn != self.attacker {
                let Some((d, next, _)) = self.slowest(&b, h, share / 4).0 else {
                    return out;
                };
                // Taking blocks to and fro may lead back.
                if out
                    .iter()
                    .rev()
                    .take_while(|x| x.1 <= d)
                    .any(|x| x.0 == next)
                {
                    return out;
                }
                (b, h) = (next, d);
                continue;
            }
            let mut next = self.shortest(&mut b, h);
            if next.is_none() {
                // The table lost the way: search below b once more.
                let budget = self.budget;
                self.budget = budget.min(self.nodes.saturating_add(share));
                let r = self.visit(&mut b.clone(), self.key(&b), h, INF, INF);
                self.path.clear();
                self.budget = budget;
                if r.is_ok_and(|r| r.pn == 0) {
                    self.learned.remove(&self.key(&b));
                    self.keep(&mut b.clone(), h);
                }
                next = self.shortest(&mut b, h);
            }
            let Some((d, m)) = next else {
                return out;
            };
            b.make_move(m);
            h = d;
        }
    }

    // The position after the reply that lasts longest, with its horizon, how
    // long b lasts by that, and whether nothing but the known lengths of the
    // next positions counts. A lost entry is worth some nodes. A block may be
    // taken instead, which leads to a position with the same horizon.
    fn slowest(&mut self, b: &Board, h: u16, nodes: u64) -> (Option<(u16, Board, u16)>, bool) {
        let (mut real, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut real, &mut blocks);
        let mut all = true;
        let mut worst: Option<(u16, Move)> = None;
        for m in real {
            let k = self.child_key(b, m);
            let mut d = self.proven(k, h - 1);
            if d.is_none() && nodes > 0 {
                self.asked(&mut b.clone(), m, h - 1, nodes);
                d = self.proven(k, h - 1);
            }
            // Proven with b, whatever the table still knows.
            all &= d.is_some();
            let d = d.unwrap_or(h - 1);
            if worst.is_none_or(|w| d > w.0) {
                worst = Some((d, m));
            }
        }
        // Without other replies no block is taken for nothing.
        let most = worst.map_or(0, |w| w.0 + 1);
        let mut worst = worst.map(|(d, m)| (d, b.apply(m), d + 1));
        for m in blocks {
            let after = b.apply(m);
            let d = self.proven(self.key(&after), h - 1);
            let mut one = d.map(|d| (d, after.clone(), d + 1));
            if d.is_none_or(|d| d >= most) {
                for next in self.recaptures(&after, m) {
                    let t = self.proven(self.key(&next), h);
                    let t = t.filter(|&t| {
                        one.as_ref()
                            .is_none_or(|x| t < x.2 && (d.is_none() || t <= most))
                    });
                    if let Some(t) = t {
                        one = Some((t, next, t));
                    }
                }
            }
            all &= one.as_ref().is_some_and(|x| x.0 < x.2);
            if let Some(x) = one {
                if worst.as_ref().is_none_or(|w| x.2 > w.2) {
                    worst = Some(x);
                }
            }
        }
        (worst, all)
    }

    // Lower the proven horizon h of b to what the next positions show.
    fn lift(&mut self, b: &Board, h: u16) -> bool {
        let (n, all) = if b.turn == self.attacker {
            (self.shortest(&mut b.clone(), h).map(|x| x.0 + 1), true)
        } else {
            let (next, all) = self.slowest(b, h, 0);
            (next.map(|x| x.2), all)
        };
        let n = n.unwrap_or(h);
        if n >= h {
            return false;
        }
        if all {
            let (k, sure) = (self.key(b), self.surely(&mut b.clone(), n));
            let r = Res {
                mono: false,
                sure,
                ..WON
            };
            self.store(k, n, r, 1);
            self.learned.insert(k, (n, self.trust(k, n)));
            return true;
        }
        let budget = self.budget;
        self.budget = budget.min(self.nodes.saturating_add(10_000));
        let r = self.within(b, n);
        self.budget = budget;
        let won = r.is_ok_and(|won| won);
        if won {
            self.keep(&mut b.clone(), n);
        }
        won
    }

    // Put the learned lengths of the next positions back into the table.
    fn recall(&mut self, b: &Board) {
        let mut moves = vec![];
        if b.turn == self.attacker {
            moves = self.checks(b);
        } else {
            let mut blocks = vec![];
            evasion_moves_into(b, &mut moves, &mut blocks);
            moves.append(&mut blocks);
        }
        for m in moves {
            let k = self.child_key(b, m);
            if let Some((n, trust)) = self.kept(k) {
                if self.least(k, n).is_none() {
                    let r = Res {
                        mono: trust == Trust::Strict,
                        sure: trust >= Trust::Sure,
                        ..WON
                    };
                    self.store(k, n, r, LEARNED);
                }
            }
        }
    }

    // What the mate within n known for a position rests on.
    fn trust(&self, k: Key, n: u16) -> Trust {
        if !self.bold || self.safe(k, n) {
            Trust::Sure
        } else {
            Trust::Assumed
        }
    }

    // Drop what was found with assumed lengths for a position.
    fn forget(&mut self, b: &Board) {
        let k = self.key(b);
        self.take_back(k);
        if self.learned.get(&k).is_some_and(|x| x.1 == Trust::Assumed) {
            self.learned.remove(&k);
        }
    }

    // The same for each block at a defender node, up to h plies.
    fn forget_blocks(&mut self, b: &Board, h: u16) {
        let (mut real, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut real, &mut blocks);
        for m in blocks {
            let k = self.child_key(b, m);
            for limit in 0..=h {
                self.take_back(k.salted(Self::block_salt(m, limit)));
                self.take_back(k.salted(Self::taken_salt(m, limit)));
            }
        }
    }

    fn take_back(&mut self, k: Key) {
        let (i, tag) = self.place(k);
        for j in self.tagged(i, tag) {
            let s = &mut self.table[i][j];
            if s.key == k.0 && s.key2 == k.1 && s.hand == k.2 {
                s.proven = s.safe;
            }
        }
    }

    // A mate within h known with or without assumed lengths.
    fn assumed_within(&self, k: Key, h: u16) -> Option<u16> {
        let n = self.written(k, |s| s.proven);
        (n <= h as i16).then_some(n as u16)
    }

    // Is a mate within n proven without assumed lengths?
    fn safe(&self, k: Key, n: u16) -> bool {
        self.written(k, |s| s.safe) <= n as i16
            || (self.learned.get(&k)).is_some_and(|x| x.0 <= n && x.1 >= Trust::Sure)
    }

    // Do such proofs of the next positions make one within n for b? Blocks
    // that have to be taken do not count.
    fn surely(&self, b: &mut Board, n: u16) -> bool {
        if !self.bold || n == 0 {
            return !self.bold;
        }
        let safe = |b: &Board, &m: &Move| self.safe(self.child_key(b, m), n - 1);
        let mut moves = vec![];
        if b.turn == self.attacker {
            checking_moves_into(b, &mut moves);
            return moves.iter().any(|m| safe(b, m));
        }
        let mut blocks = vec![];
        evasion_moves_into(b, &mut moves, &mut blocks);
        moves.iter().chain(&blocks).all(|m| safe(b, m))
    }

    // The kept length of a position, if it can be used now.
    fn kept(&self, k: Key) -> Option<(u16, Trust)> {
        let x = self.learned.get(&k).copied();
        x.filter(|x| self.bold || x.1 >= Trust::Sure)
    }

    // The least horizon up to h proven for a position, by the table or by the
    // strategy kept apart from it.
    fn proven(&self, k: Key, h: u16) -> Option<u16> {
        let kept = self.kept(k).map(|x| x.0).filter(|&n| n <= h);
        let own = self.least(k, h);
        own.map_or(kept, |n| Some(kept.map_or(n, |m| m.min(n))))
    }

    // Keep the lengths behind a proof of h plies, which the table may drop.
    fn keep(&mut self, b: &mut Board, h: u16) -> u16 {
        let k = self.key(b);
        if let Some(x) = self.kept(k).filter(|x| x.0 <= h) {
            return x.0;
        }
        let mut n = self.least(k, h).unwrap_or(h);
        if n < 5 || self.learned.len() >= self.room {
            return n;
        }
        // Blocks and takes to and fro may come back here.
        self.learned.insert(k, (n, self.trust(k, n)));
        if b.turn == self.attacker {
            if let Some((d, m)) = self.shortest(b, n) {
                let undo = b.make_move(m);
                n = n.min(self.keep(b, d) + 1);
                b.unmake_move(m, undo);
            }
        } else {
            let (mut most, mut all) = (0, true);
            for m in self.moves_from(b) {
                let Some(d) = self.proven(self.child_key(b, m), n - 1) else {
                    all = false;
                    for mut next in self.recaptures(&b.apply(m), m) {
                        if let Some(d) = self.proven(self.key(&next), n) {
                            self.keep(&mut next, d);
                        }
                    }
                    continue;
                };
                let undo = b.make_move(m);
                most = most.max(self.keep(b, d) + 1);
                b.unmake_move(m, undo);
            }
            if all {
                n = n.min(most);
            }
        }
        self.learned.insert(k, (n, self.trust(k, n)));
        n
    }

    // The check with the least horizon below h proven in either way.
    fn shortest(&self, b: &mut Board, h: u16) -> Option<(u16, Move)> {
        let mut moves = vec![];
        checking_moves_into(b, &mut moves);
        moves
            .into_iter()
            .filter_map(|m| Some((self.proven(self.child_key(b, m), h - 1)?, m)))
            .min_by_key(|x| x.0)
    }

    // The check with the least proven horizon below h, and that horizon.
    fn quickest(&self, b: &mut Board, h: u16) -> Option<(u16, Move)> {
        let mut moves = vec![];
        checking_moves_into(b, &mut moves);
        moves
            .into_iter()
            .filter_map(|m| Some((self.least(self.child_key(b, m), h - 1)?, m)))
            .min_by_key(|x| x.0)
    }

    // The least horizon up to h proven for a position.
    fn least(&self, k: Key, h: u16) -> Option<u16> {
        let n = self.written(k, |s| if self.bold { s.proven } else { s.safe });
        (n <= h as i16).then_some(n as u16)
    }

    // The least proven horizon in the entries of a position, by the given
    // bound of its own or by one that holds for every better hand.
    fn written(&self, k: Key, own: impl Fn(&Slot) -> i16) -> i16 {
        let (i, tag) = self.place(k);
        self.tagged(i, tag)
            .map(|j| &self.table[i][j])
            .filter(|s| s.key == k.0 && s.key2 == k.1)
            .filter_map(|s| {
                if s.hand == k.2 {
                    Some(own(s))
                } else {
                    (self.dominance && hand_geq(k.2, s.hand)).then_some(s.up)
                }
            })
            .min()
            .unwrap_or(i16::MAX)
    }

    /// The least odd horizon up to `upper` with a mate, and whether every
    /// smaller one is refuted. `guess` is tried first.
    pub fn minimize(&mut self, root: &Board, upper: u16, guess: u16) -> (Option<u16>, bool) {
        self.minimize_on(root, upper, guess, &mut Effort::default())
    }

    /// [`Exact::minimize`], going on where an earlier call was cut off.
    pub fn minimize_on(
        &mut self,
        root: &Board,
        upper: u16,
        guess: u16,
        effort: &mut Effort,
    ) -> (Option<u16>, bool) {
        // Proving a horizon costs about the same however far it is above the
        // length, and refuting one just below the length costs much more. So
        // look for the least horizon within reach of a share, then raise it.
        let budget = self.budget;
        let mut guess = Some(guess);
        let mut best = self.proven(self.key(root), upper);
        let (pause, put_off) = (effort.pause, effort.put_off);
        let Effort {
            low, share, trail, ..
        } = effort;
        loop {
            // The largest k not reached with this share.
            let mut short = *low;
            self.budget = budget;
            if let Some(n) =
                best.filter(|n| pause && put_off != Some(*n) && !self.is_sure(root, *n))
            {
                return (Some(n), false);
            }
            if let Some(n) = best {
                let trail = trail.get_or_insert_with(|| Trail::along(n));
                match self.refine(root, n, 0, trail) {
                    Ok(n) => best = Some(n),
                    // What was reached on the way is not lost.
                    Err(Stop) => {
                        self.budget = budget;
                        return (self.proven(self.key(root), n).or(best), false);
                    }
                }
            }
            loop {
                let goal = best.map_or(upper.div_ceil(2), |n| n.div_ceil(2) - 1);
                if *low >= goal {
                    self.budget = budget;
                    return (best, true);
                }
                if short >= goal {
                    break;
                }
                let k = guess
                    .take()
                    .map(|n| n.div_ceil(2))
                    .filter(|k| (short + 1..=goal).contains(k))
                    .unwrap_or(short + ((goal - short) * 3).div_ceil(4));
                let h = 2 * k - 1;
                self.budget = budget.min(self.nodes.saturating_add(*share));
                match self.within(root, h) {
                    Ok(true) => {
                        // The strategy found is often shorter than h. A
                        // lost table entry could hide a reply, so ask again.
                        let n = self.longest(&mut root.clone(), h, &mut FastMap::default());
                        best = Some(h);
                        if n < h && 2 * *low < n {
                            self.budget = budget.min(self.nodes.saturating_add(*share));
                            if let Ok(true) = self.within(root, n) {
                                best = Some(n);
                            }
                        }
                        self.keep(&mut root.clone(), best.unwrap_or(h));
                    }
                    Ok(false) => (*low, short) = (k, k),
                    Err(Stop) if self.nodes >= self.budget && self.budget < budget => short = k,
                    Err(Stop) => {
                        self.budget = budget;
                        return (best, false);
                    }
                }
            }
            *share *= 4;
            if let Some(trail) = trail {
                *share = (*share).min(trail.share * 4);
            }
        }
    }

    /// Is a mate within h plies known that rests on no assumed length?
    pub fn is_sure(&self, b: &Board, h: u16) -> bool {
        self.safe(self.key(b), h)
    }

    /// From now on take the known lengths of the replies for the least ones,
    /// or stop doing so. What was found before stays known.
    pub fn assume(&mut self, bold: bool) {
        self.bold = bold;
        self.spared.clear();
        self.unsettled.clear();
    }

    /// Prove a mate within h plies that was found with [`Exact::assume`]
    /// without assumed lengths. Proofs that used none stand as they are, so
    /// only the others are looked at, the last ones first. None if the limits
    /// run out, and false if there is no such mate.
    pub fn confirm(&mut self, root: &Board, h: u16) -> Option<bool> {
        const PATIENCE: u64 = 10_000;
        let budget = self.budget;
        let (mut share, mut force) = (2_000, false);
        let mut again = std::collections::HashSet::new();
        let r = loop {
            self.assume(true);
            // Where a wrong length was taken back, look for another way.
            match self.within(root, h) {
                Ok(true) => {}
                Ok(false) => break Some(false),
                Err(Stop) => break None,
            }
            let mut doubts = Doubts::default();
            self.path.clear();
            self.doubts(&mut root.clone(), h, &mut doubts);
            self.assume(false);
            let (mut wrong, before) = (doubts.stale, self.nodes);
            for (b, n) in &doubts.list {
                if wrong || self.is_sure(b, *n) || !force && !self.ready(b, *n) {
                    continue;
                }
                self.budget = budget.min(self.nodes.saturating_add(share));
                let r = self.within(b, *n);
                self.budget = budget;
                wrong = matches!(r, Ok(false));
                let at = (b.hash, *n);
                if r.is_err() && share > PATIENCE && doubts.loose.contains(&at) && again.insert(at)
                {
                    // Nothing known supports it, so find it once more.
                    self.forget_blocks(b, *n);
                    wrong = true;
                }
                if self.over() {
                    break;
                }
            }
            if self.is_sure(root, h) {
                break Some(true);
            }
            if self.over() {
                break None;
            }
            if wrong {
                for (b, _) in &doubts.list {
                    self.forget(b);
                }
            } else {
                share = share.saturating_mul(4);
            }
            // Positions that lead to each other are never ready.
            force = self.nodes == before;
        };
        self.assume(false);
        r
    }

    // The positions of a strategy of h plies whose proofs rest on assumed
    // lengths, each after those it needs.
    fn doubts(&mut self, b: &mut Board, h: u16, out: &mut Doubts) {
        let k = self.key(b);
        let Some(h) = self.proven(k, h) else {
            out.stale = true;
            return;
        };
        if self.safe(k, h) || !out.seen.insert((b.hash, h)) {
            return;
        }
        out.stale |= out.seen.len().is_multiple_of(1024) && self.over();
        if out.stale {
            return;
        }
        self.recall(b);
        if b.turn == self.attacker {
            match self.shortest(b, h) {
                Some((d, m)) => {
                    let undo = b.make_move(m);
                    self.doubts(b, d, out);
                    b.unmake_move(m, undo);
                }
                // The table lost the way.
                None => out.stale = true,
            }
        } else {
            for m in self.moves_from(b) {
                let after = b.apply(m);
                if let Some(d) = self.proven(self.key(&after), h - 1) {
                    self.doubts(&mut after.clone(), d, out);
                    continue;
                }
                let takes = self.recaptures(&after, m).into_iter();
                let known = takes.filter_map(|t| Some((self.proven(self.key(&t), h)?, t)));
                match known.min_by_key(|x| x.0) {
                    Some((d, mut next)) => self.doubts(&mut next, d, out),
                    None => {
                        out.loose.insert((b.hash, h));
                    }
                }
            }
        }
        out.list.push((b.clone(), h));
    }

    // Are the next positions of a proof known without assumptions?
    fn ready(&self, b: &Board, h: u16) -> bool {
        if b.turn == self.attacker {
            return true;
        }
        self.moves_from(b).into_iter().all(|m| {
            let after = b.apply(m);
            // A block that sends the attacker back needs no mate.
            self.safe(self.key(&after), h - 1) || {
                let takes = self.recaptures(&after, m);
                let mut known = takes.iter().map(|t| self.key(t));
                known.clone().any(|k| self.safe(k, h))
                    || known.all(|k| self.assumed_within(k, h).is_none())
            }
        })
    }

    /// A line of exactly h plies through the proof that leaves the attacker
    /// nothing in hand: proven attacks, and replies that are not known to be
    /// mated sooner. Ties follow the hint.
    pub fn line(&mut self, root: &Board, h: u16, hint: &[Move], nodes: u64) -> Option<Vec<Move>> {
        let budget = self.budget;
        let end = budget.min(self.nodes.saturating_add(nodes));
        let mut probe = 20_000;
        let mut found = None;
        // Moves left open by a small probe may hide the only clean line.
        while !self.past(end) && probe <= nodes {
            let mut line = vec![];
            self.path.clear();
            self.budget = end;
            let mut b = root.clone();
            if self.walk(&mut b, h, hint, probe, &mut line, &mut Default::default()) {
                let slow = self.hasten(root, &line, nodes / 200);
                found = Some(line);
                if !slow {
                    break;
                }
                continue;
            }
            // All lines found so far were too slow.
            if !self.past(end) {
                found = None;
            }
            probe *= 5;
        }
        self.budget = budget;
        found
    }

    // Is a position on the line, the last ones first, mated sooner than the
    // line says? Then the reply before it is not the longest one.
    fn hasten(&mut self, root: &Board, line: &[Move], share: u64) -> bool {
        let budget = self.budget;
        let mut at = vec![root.clone()];
        for &m in line {
            at.push(at[at.len() - 1].apply(m));
        }
        let mut misses = 0;
        for (i, b) in at.iter().enumerate().skip(2).step_by(2).rev() {
            let left = (line.len() - i) as u16;
            if left < 3 {
                continue;
            }
            self.path.clear();
            self.budget = budget.min(self.nodes.saturating_add(share));
            let r = self.within(b, left - 2);
            self.budget = budget;
            match r {
                Ok(true) => {
                    self.keep(&mut b.clone(), left - 2);
                    return true;
                }
                Ok(false) => {}
                Err(Stop) => misses += 1,
            }
            if misses == 8 || self.over() {
                break;
            }
        }
        false
    }

    /// A line two plies below the length h, for when every line of h plies
    /// leaves the attacker a piece. By convention such a defence is passed
    /// over for the best one that leaves nothing. The attacks still mate
    /// within h, and the defender gives up the two plies as late as possible.
    pub fn conceded(
        &mut self,
        root: &Board,
        h: u16,
        hint: &[Move],
        nodes: u64,
    ) -> Option<Vec<Move>> {
        let budget = self.budget;
        let end = budget.min(self.nodes.saturating_add(nodes));
        self.budget = end;
        let mut probe = 100_000;
        let mut line = vec![];
        let mut found = false;
        // Moves left open by a small probe may hide the only line.
        while !found && !self.past(end) && probe <= nodes {
            let mut dead = Default::default();
            line.clear();
            found = self.concede(&mut root.clone(), h, hint, probe, &mut line, &mut dead);
            self.path.clear();
            probe *= 5;
        }
        self.budget = budget;
        found.then_some(line)
    }

    fn concede(
        &mut self,
        b: &mut Board,
        h: u16,
        hint: &[Move],
        probe: u64,
        line: &mut Vec<Move>,
        dead: &mut std::collections::HashSet<(u64, u16)>,
    ) -> bool {
        if h < 4 || self.nodes >= self.budget || !dead.insert((b.hash, h)) {
            return false;
        }
        let attacks = b.turn == self.attacker;
        let mut moves;
        if attacks {
            moves = self.checks(b);
        } else {
            let mut blocks = vec![];
            moves = vec![];
            evasion_moves_into(b, &mut moves, &mut blocks);
            moves.append(&mut blocks);
        }
        let next = hint.get(line.len()).copied();
        moves.sort_by_key(|m| Some(*m) != next);
        moves.retain(|&m| self.asked(b, m, h - 1, probe) == Some(true));
        let mut sooner = vec![];
        for m in moves {
            if !attacks && self.asked(b, m, h - 3, probe) == Some(true) {
                sooner.push(m);
                continue;
            }
            let undo = b.make_move(m);
            line.push(m);
            let found = self.concede(b, h - 1, hint, probe, line, dead);
            b.unmake_move(m, undo);
            if found {
                return true;
            }
            line.pop();
        }
        for m in sooner {
            if h > 5 && self.asked(b, m, h - 5, probe) == Some(true) {
                continue;
            }
            let rest = hint.get(line.len() + 1..).unwrap_or(&[]);
            if let Some(tail) = self.line(&b.apply(m), h - 3, rest, 5 * probe) {
                line.push(m);
                line.extend(tail);
                return true;
            }
        }
        false
    }

    /// The line with its checks replaced by the usual choice among equals: a
    /// piece that can promote does, and a rook, bishop or lance is dropped as
    /// near to the king as possible. The rest is settled again after each
    /// change. A promotion is also taken without proof if it cannot matter.
    pub fn usual(&mut self, root: &Board, line: &[Move], nodes: u64) -> Vec<Move> {
        let mut line = line.to_vec();
        let mut b = root.clone();
        for i in 0..line.len() {
            let h = (line.len() - i) as u16;
            let twins = if i % 2 == 0 {
                self.twins(&b, line[i])
            } else {
                vec![]
            };
            for twin in twins {
                let child = b.apply(twin);
                let asked = self.asked(&mut b, twin, h - 1, nodes);
                let tail = match asked {
                    Some(true) => self.line(&child, h - 1, &line[i + 1..], nodes),
                    None if twin.promote => {
                        // Taken at once, the piece is the same again. A rook,
                        // bishop or pawn only gains moves. Whether another
                        // reply lasts longer is left to the variations.
                        let same = line.get(i + 1).is_some_and(|m| m.to == twin.to);
                        let kind = twin.from.and_then(|f| b.squares[f as usize]);
                        let gains = kind.is_some_and(|p| {
                            matches!(
                                p.kind,
                                PieceKind::Rook | PieceKind::Bishop | PieceKind::Pawn
                            )
                        });
                        (same || gains)
                            .then(|| self.follow(&child, twin.to, &line[i + 1..]))
                            .flatten()
                    }
                    _ => None,
                };
                if let Some(tail) = tail {
                    line.truncate(i);
                    line.push(twin);
                    line.extend(tail);
                    break;
                }
            }
            b.make_move(line[i]);
        }
        line
    }

    /// The replies of a mate that are soon seen to let the attacker keep a
    /// piece in time, the last one first. Some may be missed.
    pub fn weak(&mut self, root: &Board, line: &[Move]) -> Vec<usize> {
        const NODES: u64 = 4_000_000;
        const SHARES: [u64; 3] = [1 << 14, 1 << 16, 1 << 18];
        let boards = replay(root, line);
        let limit = self.budget;
        let end = limit.min(self.nodes.saturating_add(NODES));
        let mut open: Vec<_> = (1..line.len()).step_by(2).rev().collect();
        let mut weak = vec![];
        for share in SHARES {
            open.retain(|&i| {
                self.path.clear();
                self.budget = end.min(self.nodes.saturating_add(share));
                let h = (line.len() - i - 1) as u16;
                let r = self.spares(&mut boards[i + 1].clone(), h);
                if matches!(r, Ok(true)) {
                    weak.push(i);
                }
                r.is_err()
            });
        }
        self.path.clear();
        self.budget = limit;
        weak.sort_unstable_by(|a, b| b.cmp(a));
        weak
    }

    /// The line with each weak reply replaced by one that lasts as long and
    /// does not let the attacker keep a piece, if one is found.
    pub fn defended(&mut self, root: &Board, line: &[Move], nodes: u64) -> Vec<Move> {
        let mut line = line.to_vec();
        let boards = replay(root, &line);
        let limit = self.budget;
        let end = limit.min(self.nodes.saturating_add(nodes));
        for i in self.weak(root, &line) {
            let h = (line.len() - i - 1) as u16;
            if let Some(tail) = self.stronger(&boards[..=i], line[i], h, end) {
                line.truncate(i);
                line.extend(tail);
            }
        }
        self.path.clear();
        self.budget = limit;
        line
    }

    // A clean line that starts with another reply than m, is mated h plies
    // later, and never lets the attacker keep a piece.
    fn stronger(&mut self, past: &[Board], m: Move, h: u16, end: u64) -> Option<Vec<Move>> {
        let b = past.last()?;
        let mut open = self.moves_from(b);
        open.retain(|&other| other != m && !past.contains(&b.apply(other)));
        let mut share = 4096;
        self.budget = end;
        while !open.is_empty() && !self.over() {
            let mut left = vec![];
            for other in open {
                self.path.clear();
                self.budget = end.min(self.nodes.saturating_add(share));
                let mut child = b.apply(other);
                let mut lines = Default::default();
                let mut found = || {
                    Ok(self.prove(&mut child, h)?.pn == 0
                        && !self.spares(&mut child, h)?
                        && self.gather(
                            &mut child,
                            h,
                            &mut vec![other],
                            &mut Default::default(),
                            1,
                            &mut lines,
                        )?)
                };
                match found() {
                    Ok(true) => {
                        let line = lines.pop_first()?;
                        return line.iter().map(|m| Move::from_usi(m)).collect();
                    }
                    Ok(false) => {}
                    Err(Stop) => left.push(other),
                }
            }
            open = left;
            share = share.saturating_mul(2);
            self.budget = end;
        }
        None
    }

    // The checks to be preferred to m if they are as good, best first. A
    // piece that slides goes no farther than it has to.
    fn twins(&self, b: &Board, m: Move) -> Vec<Move> {
        let king = b.king_sq(b.turn.opp()).unwrap_or(m.to);
        let near = |from: Square| {
            let (file, rank) = (file_of(from), rank_of(from));
            let (x, y) = (file_of(m.to) - file, rank_of(m.to) - rank);
            let far = x.abs().max(y.abs());
            let slides = x == 0 || y == 0 || x.abs() == y.abs();
            (1..if slides { far } else { 0 })
                .filter_map(move |i| make_sq(file + i * x.signum(), rank + i * y.signum()))
        };
        let promoted = Move { promote: true, ..m };
        let mut wanted: Vec<Move> = match (m.from, m.drop_kind) {
            (None, Some(PieceKind::Rook | PieceKind::Bishop | PieceKind::Lance)) => {
                near(king).map(|to| Move { to, ..m }).collect()
            }
            (Some(from), _) => near(from)
                .flat_map(|to| [Move { to, ..promoted }, Move { to, ..m }])
                .collect(),
            _ => vec![],
        };
        if m.from.is_some() && !m.promote {
            wanted.push(promoted);
        }
        wanted.dedup();
        if wanted.is_empty() {
            return vec![];
        }
        let checks = self.checks(b);
        wanted.into_iter().filter(|t| checks.contains(t)).collect()
    }

    // The moves of tail from b, where the piece on at has already promoted.
    // None unless they still end in mate with nothing left in hand.
    fn follow(&mut self, b: &Board, mut at: Square, tail: &[Move]) -> Option<Vec<Move>> {
        let mut b = b.clone();
        let mut out = vec![];
        let mut alive = true;
        for &m in tail {
            let mut m = m;
            if alive && m.from == Some(at) {
                m.promote = false;
                at = m.to;
            } else if m.to == at {
                alive = false;
            }
            let legal = if b.turn == self.attacker {
                self.checks(&b).contains(&m)
            } else {
                let (mut real, mut blocks) = (vec![], vec![]);
                evasion_moves_into(&b, &mut real, &mut blocks);
                real.contains(&m) || blocks.contains(&m)
            };
            if !legal {
                return None;
            }
            b.make_move(m);
            out.push(m);
        }
        let over = b.turn != self.attacker && self.finished(&b).ok()?;
        (over && b.hand(self.attacker).iter().all(|&n| n == 0)).then_some(out)
    }

    fn checks(&self, b: &Board) -> Vec<Move> {
        let mut moves = vec![];
        checking_moves_into(b, &mut moves);
        moves
    }

    fn walk(
        &mut self,
        b: &mut Board,
        h: u16,
        hint: &[Move],
        probe: u64,
        line: &mut Vec<Move>,
        dead: &mut std::collections::HashSet<(u64, u16)>,
    ) -> bool {
        if h == 0 {
            return b.hand(self.attacker).iter().all(|&n| n == 0);
        }
        if dead.contains(&(b.hash, h)) {
            return false;
        }
        // Smaller is better. Unproven attacks are only tried last.
        let mut rated = vec![];
        let next = hint.get(line.len()).copied();
        if b.turn == self.attacker {
            let moves = self.checks(b);
            for &m in &moves {
                let twin = Move { promote: true, ..m };
                let twin = !m.promote && moves.contains(&twin);
                match self.known(b, m, h - 1) {
                    Some(true) => rated.push((u8::from(twin), m)),
                    Some(false) => {}
                    None => rated.push((2 + u8::from(twin), m)),
                }
            }
            // A piece promotes unless that spoils the mate.
            for i in 0..rated.len() {
                let (r, m) = rated[i];
                let twin = Move { promote: true, ..m };
                if r == 1 && self.asked(b, twin, h - 1, 10 * probe) == Some(true) {
                    if let Some(x) = rated.iter_mut().find(|x| x.1 == twin) {
                        x.0 = 0;
                    }
                }
            }
        } else {
            let (mut moves, mut blocks) = (vec![], vec![]);
            evasion_moves_into(b, &mut moves, &mut blocks);
            moves.extend(blocks);
            moves.sort_by_key(|&m| Some(m) != next);
            for m in moves {
                if self.asked(b, m, h - 1, probe) != Some(true) {
                    continue;
                }
                let sooner = if h < 3 {
                    Some(false)
                } else {
                    self.asked(b, m, h - 3, probe)
                };
                match sooner {
                    Some(true) => {}
                    // As good as any: no need to look at the others first.
                    Some(false) => {
                        if self.step(b, m, h, hint, probe, line, dead) {
                            return true;
                        }
                    }
                    None => rated.push((1, m)),
                }
            }
        }
        rated.sort_by_key(|x| (x.0, Some(x.1) != next));
        for (r, m) in rated {
            if b.turn == self.attacker && r > 1 && self.asked(b, m, h - 1, probe) != Some(true) {
                continue;
            }
            if self.step(b, m, h, hint, probe, line, dead) {
                return true;
            }
        }
        dead.insert((b.hash, h));
        false
    }

    // Goes on with m. The line keeps it only if that succeeds.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        b: &mut Board,
        m: Move,
        h: u16,
        hint: &[Move],
        probe: u64,
        line: &mut Vec<Move>,
        dead: &mut std::collections::HashSet<(u64, u16)>,
    ) -> bool {
        let undo = b.make_move(m);
        line.push(m);
        let found = self.walk(b, h - 1, hint, probe, line, dead);
        b.unmake_move(m, undo);
        if !found {
            line.pop();
        }
        found
    }

    fn after<T>(
        &mut self,
        b: &mut Board,
        m: Move,
        f: impl FnOnce(&mut Self, &mut Board) -> Step<T>,
    ) -> Step<T> {
        let undo = b.make_move(m);
        let r = f(self, b);
        b.unmake_move(m, undo);
        r
    }

    // The first question about a reply that is still open.
    fn settle(&mut self, b: &mut Board, m: Move, h: u16, stage: &mut Inspection) -> Step<Reply> {
        *stage = Inspection::first(h);
        if h > 2 && self.after(b, m, |s, b| Ok(s.prove(b, h - 2)?.pn == 0))? {
            let mut child = b.apply(m);
            let n = self.longest(&mut child, h - 2, &mut FastMap::default());
            return Ok(Reply::Shorter(n));
        }
        *stage = Inspection::Prove;
        if self.after(b, m, |s, b| Ok(s.prove(b, h)?.pn == 0))? {
            return Ok(Reply::Equal);
        }
        *stage = Inspection::Block;
        Ok(if self.answered(b, m, h + 1)? {
            Reply::Futile
        } else {
            Reply::Longer
        })
    }

    // Is the block m, which outlasts h, skipped by the profile at node b?
    fn answered(&mut self, b: &mut Board, m: Move, h: u16) -> Step<bool> {
        let (mut real, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut real, &mut blocks);
        if !blocks.contains(&m) || !self.folds(&real) {
            return Ok(false);
        }
        for &r in &real {
            if !self.after(b, r, |s, b| Ok(s.prove(b, h - 1)?.pn == 0))? {
                return Ok(false);
            }
        }
        let base = self.baseline(b, &real, h)?;
        if self.taken(b, m, base)?.pn == 0 {
            return Ok(true);
        }
        if self.policy != Profile::MidV3 {
            return Ok(false);
        }
        let kids: Vec<Child> = blocks
            .iter()
            .map(|&m| Child {
                mv: m,
                key: self.child_key(b, m),
                res: LOST,
                group: 0,
                block: true,
                taken: false,
                pending: false,
            })
            .collect();
        let j = blocks.iter().position(|&x| x == m).expect("a block of b");
        Ok(self.raise(b, &kids, j, base, h)?.pn == 0)
    }

    fn folds(&self, real: &[Move]) -> bool {
        match self.policy {
            Profile::Strict | Profile::TailV1 => false,
            Profile::MidV1 | Profile::MidV2 => !real.is_empty(),
            Profile::MidV3 => true,
        }
    }

    // Given a mate within h: can the attacker mate sooner or keep a piece in
    // hand, whatever the defender does? A reply that allows this is no
    // variation, even if other attacks would leave nothing.
    fn spares(&mut self, b: &mut Board, h: u16) -> Step<bool> {
        let mut share = 1024;
        loop {
            self.unsettled.clear();
            if let Some(known) = self.spares_with(b, h, share)? {
                return Ok(known);
            }
            share = share.saturating_mul(8);
        }
    }

    // The same with at most `share` nodes for each question about a length.
    // To keep a piece often takes few of them, whereas the refutation of a
    // shorter mate and of the other checks takes many. None if still open.
    fn spares_with(&mut self, b: &mut Board, h: u16, share: u64) -> Step<Option<bool>> {
        const KEPT: usize = 1 << 22;
        self.tick()?;
        if h == 0 {
            return Ok(Some(b.hand(self.attacker).iter().any(|&n| n > 0)));
        }
        let key = b.hash ^ u64::from(h);
        if let Some(&known) = self.spared.get(&key) {
            return Ok(Some(known));
        }
        if self.unsettled.contains(&key) {
            return Ok(None);
        }
        let attack = b.turn == self.attacker;
        let sooner = if h > 1 {
            self.tried(b, h - 2, share)?
        } else {
            Some(false)
        };
        // Holds unless a move shows otherwise.
        let mut result = if attack { sooner } else { Some(true) };
        if sooner != Some(true) {
            for m in self.moves_from(b) {
                let spares = self.after(b, m, |s, b| match s.tried(b, h - 1, share)? {
                    Some(true) => s.spares_with(b, h - 1, share),
                    // For the defender this is a block that the profile skips.
                    Some(false) => Ok(Some(!attack)),
                    None => Ok(None),
                })?;
                if spares == Some(attack) {
                    result = spares;
                    break;
                }
                if spares.is_none() {
                    result = None;
                }
            }
        }
        if let Some(known) = result {
            if self.spared.len() >= KEPT {
                self.spared.clear();
            }
            self.spared.insert(key, known);
        } else {
            self.unsettled.insert(key);
        }
        Ok(result)
    }

    fn moves_from(&self, b: &Board) -> Vec<Move> {
        if b.turn == self.attacker {
            return self.checks(b);
        }
        let (mut moves, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut moves, &mut blocks);
        moves.append(&mut blocks);
        moves
    }

    // The clean lines from b, mated in exactly h plies, in which no reply
    // lets the attacker keep a piece. Each line is complete by itself, so an
    // interrupted call leaves valid lines. Stops once out holds `most`.
    fn gather(
        &mut self,
        b: &mut Board,
        h: u16,
        prefix: &mut Vec<Move>,
        barren: &mut std::collections::HashSet<(u64, u16)>,
        most: usize,
        out: &mut std::collections::BTreeSet<Vec<String>>,
    ) -> Step<bool> {
        self.tick()?;
        if h == 0 {
            if b.hand(self.attacker).iter().all(|&n| n == 0) {
                out.insert(prefix.iter().map(Move::to_usi).collect());
                return Ok(true);
            }
            return Ok(false);
        }
        if barren.contains(&(b.hash, h)) {
            return Ok(false);
        }
        // The size of out does not tell: an earlier try may have left lines.
        let (mut any, attack) = (false, b.turn == self.attacker);
        for m in self.moves_from(b) {
            if out.len() >= most {
                break;
            }
            let kept = self.after(b, m, |s, b| {
                Ok(s.prove(b, h - 1)?.pn == 0 && (attack || !s.spares(b, h - 1)?))
            })?;
            if kept {
                prefix.push(m);
                any |= self.after(b, m, |s, b| s.gather(b, h - 1, prefix, barren, most, out))?;
                prefix.pop();
            }
        }
        if !any {
            barren.insert((b.hash, h));
        }
        Ok(any)
    }

    /// Every clean line of exactly h plies in which no reply lets the attacker
    /// keep a piece. None if the limits run out.
    pub fn all(&mut self, root: &Board, h: u16) -> Option<std::collections::BTreeSet<Vec<String>>> {
        let mut out = Default::default();
        self.path.clear();
        self.gather(
            &mut root.clone(),
            h,
            &mut vec![],
            &mut Default::default(),
            usize::MAX,
            &mut out,
        )
        .ok()?;
        Some(out)
    }

    /// Given a mate within h plies from b, the defender to have moved: can the
    /// attacker mate sooner or keep a piece in hand against any defence? None
    /// if the limits run out.
    pub fn outdone(&mut self, b: &Board, h: u16) -> Option<bool> {
        self.path.clear();
        self.spares(&mut b.clone(), h).ok()
    }

    /// Coequal variations of a line, like [`crate::pvs::review`], with every
    /// question answered by this search. The allowance of an open reply
    /// doubles each round, and the table keeps what was learnt.
    pub fn variations(&mut self, root: &Board, line: &[Move], nodes: u64) -> Variations {
        let plies = line.len() as u16;
        let boards = replay(root, line);
        let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
        let mut out = Variations::default();
        let left = boards[line.len()].hand(self.attacker);
        if left.iter().all(|&n| n == 0) {
            out.lines.insert(seed.clone());
        }
        let start = self.nodes;
        let budget = self.budget;
        let end = budget.min(start.saturating_add(nodes));
        // The last part is for the questions about the attacker.
        let mut own = vec![None; line.len()];
        let mut open = self.forks(
            &boards,
            line,
            end - (end - start) / 8,
            &mut out,
            Some(&mut own),
        );
        self.path.clear();
        self.budget = end - (end.saturating_sub(self.nodes)) / 2;
        out.target = self.target(root, plies).unwrap_or(Target::Open);
        self.budget = end;
        let wrong = own.iter().position(|x| *x == Some(false));
        let known = wrong.unwrap_or(line.len());
        self.others(&line[..known], plies, &boards, &mut out);
        // A replay certifies only the moves made. What a reply of the given
        // line allows also holds for all lines that share it.
        let through = |i: usize| move |l: &Vec<String>, seed: &[String]| l.starts_with(&seed[..=i]);
        if let Some(i) = wrong {
            out.lines.retain(|l| !through(i)(l, &seed));
        }
        // An open reply matters only if something depends on it.
        open.retain(|&(i, m, _)| {
            m != line[i]
                || out.lines.iter().any(|l| through(i)(l, &seed))
                || out.others.iter().any(|l| through(i)(l, &seed))
        });
        if let Some(i) = open.iter().filter(|x| x.1 == line[x.0]).map(|x| x.0).min() {
            for set in [&mut out.lines, &mut out.others] {
                let all = std::mem::take(set);
                let (held, sure) = all.into_iter().partition(|l| through(i)(l, &seed));
                *set = sure;
                out.pending.extend::<std::collections::BTreeSet<_>>(held);
            }
        }
        (out.open, out.stages) = open.into_iter().map(|(i, m, s)| ((i, m), s)).unzip();
        out.nodes = self.nodes - start;
        self.path.clear();
        self.budget = budget;
        out
    }

    /// Is some reply to a line known to last longer than the line?
    pub fn outlasted(&mut self, root: &Board, line: &[Move], nodes: u64) -> bool {
        let boards = replay(root, line);
        let budget = self.budget;
        let end = budget.min(self.nodes.saturating_add(nodes));
        let mut out = Variations::default();
        self.forks(&boards, line, end, &mut out, None);
        self.path.clear();
        self.budget = budget;
        out.replies.iter().any(|r| r.2 == Reply::Longer)
    }

    /// How the replies that outlast a line compare with it, and the nodes
    /// spent on each. None if still open when the common budget is used up.
    pub fn excess(
        &mut self,
        root: &Board,
        line: &[Move],
        forks: &[(usize, Move)],
        nodes: u64,
    ) -> Vec<(Option<Longer>, u64)> {
        let boards = replay(root, line);
        let budget = self.budget;
        let end = budget.min(self.nodes.saturating_add(nodes));
        let mut out = vec![(None, 0); forks.len()];
        let mut share = 4096;
        while !self.past(end) && out.iter().any(|x| x.0.is_none()) {
            for (&(i, m), (known, used)) in forks.iter().zip(&mut out) {
                if known.is_some() || self.past(end) {
                    continue;
                }
                let before = self.nodes;
                self.path.clear();
                self.budget = end.min(before.saturating_add(share));
                let left = (line.len() - i + 2) as u16;
                *known = self.longer(&mut boards[i].clone(), m, left).ok();
                *used += self.nodes - before;
            }
            share = share.saturating_mul(2);
        }
        self.path.clear();
        self.budget = budget;
        out
    }

    // The reply m at b lasts longer than h - 2 plies from b on.
    fn longer(&mut self, b: &mut Board, m: Move, h: u16) -> Step<Longer> {
        let mut child = b.apply(m);
        if self.prove(&mut child, h - 1)?.pn == 0 {
            return Ok(if self.spares(&mut child, h - 1)? {
                Longer::Surplus
            } else {
                Longer::Clean
            });
        }
        Ok(if self.answered(b, m, h)? {
            Longer::Futile
        } else {
            Longer::Beyond
        })
    }

    fn target(&mut self, root: &Board, plies: u16) -> Step<Target> {
        if plies > 2 && self.within(root, plies - 2)? {
            return Ok(Target::Shorter);
        }
        Ok(if self.within(root, plies)? {
            Target::Least
        } else {
            Target::Longer
        })
    }

    // Settle the replies beside a line and, if asked for, its own ones. For
    // these `own` tells whether they can stand in a variation. Returns what
    // is left open.
    fn forks(
        &mut self,
        boards: &[Board],
        line: &[Move],
        end: u64,
        out: &mut Variations,
        mut own: Option<&mut Vec<Option<bool>>>,
    ) -> Vec<(usize, Move, Inspection)> {
        let plies = line.len() as u16;
        let mut todo = vec![];
        for i in (1..line.len()).step_by(2).rev() {
            let (mut real, mut blocks) = (vec![], vec![]);
            evasion_moves_into(&boards[i], &mut real, &mut blocks);
            real.extend(blocks);
            let stage = Inspection::first(plies - i as u16 - 1);
            if own.is_some() {
                todo.push((i, line[i], stage));
            }
            for m in real {
                if m != line[i] && !boards[..=i].contains(&boards[i].apply(m)) {
                    todo.push((i, m, stage));
                }
            }
        }
        let start = self.nodes;
        let nodes = end.saturating_sub(start);
        let mut share = 4096;
        // Too much for the short questions of a settled line.
        const MANY_NODES: u64 = 3_000_000;
        let mut late = nodes >= MANY_NODES;
        while !todo.is_empty() && !self.past(end) {
            if late && self.nodes - start >= nodes / 2 {
                late = false;
                let stuck = |x: &&(usize, Move, Inspection)| x.2 == Inspection::Prove;
                let stuck: Vec<_> = todo.iter().filter(stuck).copied().collect();
                for (j, &(i, m, _)) in stuck.iter().enumerate() {
                    let left = end.saturating_sub(self.nodes) * 3 / 4;
                    self.budget = end;
                    let part = left / (stuck.len() - j) as u64;
                    self.within_by_steps(&boards[i].apply(m), plies - i as u16 - 1, part);
                }
            }
            out.rounds = out.rounds.saturating_add(1);
            let mut open = vec![];
            for (i, m, mut stage) in todo {
                if self.past(end) {
                    open.push((i, m, stage));
                    continue;
                }
                self.path.clear();
                self.budget = end.min(self.nodes.saturating_add(share));
                let h = plies - i as u16 - 1;
                if m == line[i] {
                    match self.stands(boards, line, i, &mut stage) {
                        Ok(good) => {
                            if let Some(own) = &mut own {
                                own[i] = Some(good);
                            }
                        }
                        Err(Stop) => open.push((i, m, stage)),
                    }
                    continue;
                }
                match self.settle(&mut boards[i].clone(), m, h, &mut stage) {
                    Ok(Reply::Equal) => {
                        let mut prefix = line[..i].to_vec();
                        prefix.push(m);
                        let mut b = boards[i].apply(m);
                        stage = Inspection::Surplus;
                        let r = self.spares(&mut b, h).and_then(|spares| {
                            stage = Inspection::Collect;
                            Ok(!spares
                                && self.gather(
                                    &mut b,
                                    h,
                                    &mut prefix,
                                    &mut Default::default(),
                                    usize::MAX,
                                    &mut out.lines,
                                )?)
                        });
                        if r.is_err() {
                            open.push((i, m, stage));
                        }
                    }
                    Ok(reply) => out.replies.push((i, m, reply)),
                    Err(Stop) => open.push((i, m, stage)),
                }
            }
            // Nothing after a reply that cannot stand is a variation.
            let wrong = own
                .iter()
                .flat_map(|x| x.iter().position(|x| *x == Some(false)));
            if let Some(wrong) = wrong.min() {
                open.retain(|x| x.0 < wrong || x.0 == wrong && x.1 != line[wrong]);
            }
            todo = open;
            share = share.saturating_mul(2);
        }
        todo
    }

    // Can the reply at i in a line stand in a variation? Not if the attacker
    // can mate sooner or keep a piece after it. One that outlasts the line
    // does so by a later reply, which is reported by itself.
    fn stands(
        &mut self,
        boards: &[Board],
        line: &[Move],
        i: usize,
        stage: &mut Inspection,
    ) -> Step<bool> {
        let h = (line.len() - i - 1) as u16;
        match self.settle(&mut boards[i].clone(), line[i], h, stage)? {
            Reply::Equal => {
                *stage = Inspection::Surplus;
                Ok(!self.spares(&mut boards[i + 1].clone(), h)?)
            }
            reply => Ok(reply == Reply::Longer),
        }
    }

    pub(crate) fn check_prefix(
        &mut self,
        boards: &[Board],
        line: &[Move],
        lines: &mut std::collections::BTreeSet<Vec<String>>,
    ) -> Option<(usize, Inspection)> {
        // A replay certifies only the moves made. A forced spare or shorter
        // win after a seed reply also invalidates later forks sharing it.
        let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
        for i in (1..line.len()).step_by(2) {
            if !lines.iter().any(|l| l.starts_with(&seed[..=i])) {
                break;
            }
            let mut stage = Inspection::first((line.len() - i - 1) as u16);
            self.path.clear();
            let checked = if self.nodes >= self.budget {
                Err(Stop)
            } else {
                self.stands(boards, line, i, &mut stage)
            };
            if !matches!(checked, Ok(true)) {
                lines.retain(|l| !l.starts_with(&seed[..=i]));
                return checked.is_err().then_some((i, stage));
            }
        }
        None
    }

    // Look for a mate within h plies the way a whole problem is solved: take
    // any strict mate and shorten it. The result is left in the table.
    fn within_by_steps(&mut self, b: &Board, h: u16, nodes: u64) {
        let k = self.key(b);
        if self.look(k, h).is_some_and(|r| r.pn == 0 || r.dn == 0) {
            return;
        }
        let budget = self.budget;
        let end = budget.min(self.nodes.saturating_add(nodes));
        let time = u32::MAX / 2;
        let (mate, d) =
            crate::compose::derive_proof_first(b, nodes / 4, true, (time, 0), 0, false, 1);
        self.nodes += d.work;
        self.budget = end;
        if let Some(mate) = mate {
            let bold = self.bold;
            let mut n = self.learn(b, &mate.strategy);
            let mut trail = Trail::new(50_000);
            self.assume(true);
            // Without a mate within h this would go on without a single node.
            while n > h && !self.over() && self.look(k, h).is_none_or(|r| r.dn > 0) {
                n = self.refine(b, n, h, &mut trail).unwrap_or(n);
            }
            // The last pass may have been cut off after some success.
            if let Some(n) = self.proven(k, n).filter(|&n| n <= h) {
                self.confirm(b, n);
            }
            self.assume(bold);
        }
        self.path.clear();
        self.budget = budget;
    }

    // The clean lines behind the checks that mate as soon as the ones of the
    // line. What the allowance leaves open is passed over.
    fn others(&mut self, line: &[Move], plies: u16, boards: &[Board], out: &mut Variations) {
        let end = self.budget;
        let mut open = vec![];
        for i in (0..line.len()).step_by(2).rev() {
            for m in self.checks(&boards[i]) {
                if m != line[i] && !boards[..=i].contains(&boards[i].apply(m)) {
                    open.push((i, m));
                }
            }
        }
        let mut share = 1024;
        while !open.is_empty() && !self.past(end) {
            open.retain(|&(i, m)| {
                self.path.clear();
                self.budget = end.min(self.nodes.saturating_add(share));
                let h = plies - i as u16 - 1;
                let mut b = boards[i].apply(m);
                let mut prefix = line[..i].to_vec();
                prefix.push(m);
                let mut found = || {
                    Ok(self.prove(&mut b, h)?.pn != 0
                        || self.gather(
                            &mut b,
                            h,
                            &mut prefix,
                            &mut Default::default(),
                            usize::MAX,
                            &mut out.others,
                        )?)
                };
                let r: Step<bool> = found();
                r.is_err()
            });
            share *= 4;
        }
        out.open_checks = open.len();
    }

    fn tick(&mut self) -> Step<()> {
        if self.nodes >= self.budget || self.nodes.is_multiple_of(1024) && self.late() {
            return Err(Stop);
        }
        self.nodes += 1;
        Ok(())
    }

    // ---- table ----

    fn key(&self, b: &Board) -> Key {
        Key(
            b.board_hash,
            b.board_hash2 as u32,
            pack_hand(b.hand(self.attacker)),
        )
    }

    fn child_key(&self, b: &Board, m: Move) -> Key {
        let (_, k, k2, captured) = b.peek_move_hashes(m);
        let mut hand = *b.hand(self.attacker);
        if b.turn == self.attacker {
            if let Some(kind) = m.drop_kind.and_then(PieceKind::as_hand_kind) {
                hand[kind as usize] -= 1;
            } else if let Some(kind) = captured.and_then(|p| p.kind.as_hand_kind()) {
                hand[kind as usize] += 1;
            }
        }
        Key(k, k2 as u32, pack_hand(&hand))
    }

    fn place(&self, k: Key) -> (usize, u32) {
        ((k.0 >> 8) as usize & self.mask, (k.0 >> 32) as u32 | 1)
    }

    // The ways of set i with this tag, as bits.
    #[inline]
    fn tagged(&self, i: usize, tag: u32) -> Ways {
        let mut bits = 0;
        for (j, &t) in self.tags[i].0.iter().enumerate() {
            bits |= u32::from(t == tag) << j;
        }
        Ways(bits)
    }

    #[inline]
    fn fetch(&self, k: Key) {
        let (i, _) = self.place(k);
        rust_tsume::tt_dfpn::prefetch(std::ptr::from_ref(&self.tags[i]).cast());
        rust_tsume::tt_dfpn::prefetch(std::ptr::from_ref(&self.table[i]).cast());
    }

    /// Largest horizon refuted for exactly this position.
    fn refuted(&self, k: Key) -> i16 {
        let (i, tag) = self.place(k);
        self.tagged(i, tag)
            .map(|j| &self.table[i][j])
            .filter(|s| s.key == k.0 && s.key2 == k.1 && s.hand == k.2)
            .map(|s| s.refuted)
            .max()
            .unwrap_or(-1)
    }

    // One more than the largest horizon the table refutes for a position: for
    // this very hand, and for every smaller one too.
    fn outlasts(&self, k: Key) -> (i16, i16) {
        let (i, tag) = self.place(k);
        let (mut own, mut low) = (-1, -1);
        for j in self.tagged(i, tag) {
            let s = &self.table[i][j];
            if s.key != k.0 || s.key2 != k.1 {
                continue;
            }
            if s.hand == k.2 {
                own = own.max(s.refuted);
                low = low.max(s.low);
            } else if self.dominance && hand_geq(s.hand, k.2) {
                low = low.max(s.low);
            }
        }
        (FAR.min(own.max(low) + 1), FAR.min(low + 1))
    }

    // A node refuted at h is refuted as far as the entries behind it reach.
    fn extend(&mut self, k: Key, h: u16, (own, low): (i16, i16)) {
        if own > h as i16 {
            self.store(
                k,
                own as u16,
                Res {
                    mono: false,
                    ..LOST
                },
                0,
            );
        }
        if low > h as i16 {
            self.store(k, low as u16, LOST, 0);
        }
    }

    // Has the test for a mate at once not failed yet?
    fn unfinished(&self, k: Key) -> bool {
        self.look(k, 0).is_none_or(|r| r.dn != 0)
    }

    fn look(&self, k: Key, h: u16) -> Option<Res> {
        let h = h as i16;
        let (i, tag) = self.place(k);
        let mut found = None;
        let mut near = i16::MAX;
        for j in self.tagged(i, tag) {
            let s = &self.table[i][j];
            if s.key != k.0 || s.key2 != k.1 {
                continue;
            }
            if s.hand == k.2 {
                if h >= s.safe {
                    return Some(Res {
                        mono: h >= s.up,
                        ..WON
                    });
                }
                if h >= s.proven && self.bold {
                    // Another entry may hold a proof without assumptions.
                    found = Some(Res {
                        mono: false,
                        sure: false,
                        ..WON
                    });
                    near = -1;
                    continue;
                }
                if h <= s.refuted {
                    return Some(Res {
                        mono: h <= s.low,
                        ..LOST
                    });
                }
                if near < 0 {
                    continue;
                }
                if s.h == h {
                    found = Some(open(s.pn, s.dn));
                    near = 0;
                } else if h >= s.proven && near > 0 {
                    // An assumed mate is likely to hold.
                    found = Some(open(1, 4));
                    near = 0;
                } else if s.h >= 0 && (s.h - h).abs() < near {
                    // Estimates at another horizon are a better start than
                    // none, but only at half their weight.
                    near = (s.h - h).abs();
                    found = Some(open(1 + (s.pn - 1) / 2, 1 + (s.dn - 1) / 2));
                }
            } else if self.dominance {
                if h >= s.up && hand_geq(k.2, s.hand) {
                    return Some(WON);
                }
                if h <= s.low && hand_geq(s.hand, k.2) {
                    return Some(LOST);
                }
            }
        }
        found
    }

    fn store(&mut self, k: Key, h: u16, r: Res, work: u64) {
        if r.dn == 0 && r.rep != FREE {
            return;
        }
        let h = h as i16;
        let work = work.min(u32::MAX as u64) as u32;
        let (i, tag) = self.place(k);
        let mut same = None;
        for j in self.tagged(i, tag) {
            let s = &self.table[i][j];
            if s.key == k.0
                && s.key2 == k.1
                && s.hand == k.2
                && (s.h == h || same.is_none() && (r.pn == 0 || r.dn == 0))
            {
                same = Some(j);
            }
        }
        let j = same.unwrap_or_else(|| {
            // Looking at every way of a full set would cost too much.
            let from = self.nodes as usize;
            let new = self.tagged(i, 0).next().unwrap_or_else(|| {
                (from..from + 8)
                    .map(|j| j % WAYS)
                    .min_by_key(|&j| self.table[i][j].work)
                    .expect("a way")
            });
            self.tags[i].0[new] = tag;
            self.table[i][new] = Slot {
                key: k.0,
                key2: k.1,
                hand: k.2,
                ..EMPTY
            };
            new
        });
        let s = &mut self.table[i][j];
        s.work = s.work.saturating_add(work);
        if r.pn == 0 {
            s.proven = s.proven.min(h);
            if r.mono {
                s.up = s.up.min(h);
            }
            if r.sure || r.mono {
                s.safe = s.safe.min(h);
            } else {
                // For a search without assumptions.
                (s.h, s.pn, s.dn) = (h, 1, 4);
            }
        } else if r.dn == 0 {
            s.refuted = s.refuted.max(h);
            if r.mono {
                s.low = s.low.max(h);
            }
            // A refutation holds with any allowance up to the assumed one, so
            // a shorter mate was assumed wrongly.
            for j in self.tagged(i, tag) {
                let s = &mut self.table[i][j];
                if s.key == k.0 && s.key2 == k.1 && s.hand == k.2 && s.proven <= h {
                    s.proven = s.safe;
                }
            }
        } else {
            (s.h, s.pn, s.dn) = (h, r.pn, r.dn);
        }
    }

    // ---- rules ----

    // A defender node with no moves but blocks: mate if every block can be
    // taken with check into another such node. Each pair gains a piece, so
    // the result does not depend on the path.
    fn tail(&mut self, b: &Board, blocks: &[Move]) -> Step<bool> {
        if self.policy == Profile::Strict {
            return Ok(blocks.is_empty());
        }
        if blocks.is_empty() {
            return Ok(true);
        }
        let id = b.position_key();
        let id = id.0 ^ id.1.rotate_left(17);
        if let Some(&known) = self.tails.get(&id) {
            return Ok(known);
        }
        let mut result = true;
        for &m in blocks {
            self.tick()?;
            let after = b.apply(m);
            let mut found = false;
            for c in captures_on(&after, m.to) {
                let next = after.apply(c);
                if !in_check(&next, next.turn) {
                    continue;
                }
                let (mut real, mut more) = (vec![], vec![]);
                evasion_moves_into(&next, &mut real, &mut more);
                if real.is_empty() && self.tail(&next, &more)? {
                    found = true;
                    break;
                }
            }
            if !found {
                result = false;
                break;
            }
        }
        if self.tails.len() < 1 << 22 {
            self.tails.insert(id, result);
        }
        Ok(result)
    }

    // Boards after taking the block on m.to with check, together with the
    // hand the profile assumes for the rest of the test.
    fn recaptures(&self, after: &Board, m: Move) -> Vec<Board> {
        let mut out = vec![];
        for c in captures_on(after, m.to) {
            let mut child = after.apply(c);
            if !in_check(&child, child.turn) {
                continue;
            }
            if self.policy != Profile::MidV1 {
                let kind = after.squares[m.to as usize]
                    .and_then(|p| p.kind.as_hand_kind())
                    .expect("a recapture takes the blocking piece")
                    as usize;
                child.hand_mut(self.attacker)[kind] -= 1;
                child.hand_mut(self.attacker.opp())[kind] += 1;
                child.hash = child.compute_hash();
            }
            out.push(child);
        }
        out
    }

    // ---- search ----

    fn prove(&mut self, b: &mut Board, h: u16) -> Step<Res> {
        let k = self.key(b);
        if let Some(r) = self.look(k, h).filter(|r| r.pn == 0 || r.dn == 0) {
            return Ok(r);
        }
        self.visit(b, k, h, INF, INF)
    }

    fn visit(&mut self, b: &mut Board, k: Key, h: u16, tp: u32, td: u32) -> Step<Res> {
        let before = self.nodes;
        let r = if b.turn == self.attacker {
            self.attack(b, k, h, tp, td)?
        } else {
            self.defend(b, k, h, tp, td)?
        };
        self.store(k, h, r, self.nodes - before);
        if r.pn == 0 && h > 1 {
            let n = self.tight(b, h);
            if n < h {
                let r = Res {
                    mono: false,
                    sure: self.surely(b, n),
                    ..WON
                };
                self.store(k, n, r, 0);
            }
        }
        Ok(r)
    }

    // A horizon the entries of the next positions prove for b, at most h.
    fn tight(&self, b: &mut Board, h: u16) -> u16 {
        if b.turn == self.attacker {
            return self.quickest(b, h).map_or(h, |x| x.0 + 1);
        }
        let (mut real, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut real, &mut blocks);
        real.extend(blocks);
        let mut n = 0;
        for m in real {
            match self.least(self.child_key(b, m), h - 1) {
                Some(d) => n = n.max(d + 1),
                None => return h,
            }
        }
        n
    }

    // Starting estimate for a check: the replies left to prove. All blocks
    // count as one, since most of them fall to the same recapture. A piece
    // that is just taken counts as one more.
    fn guess(&mut self, b: &mut Board, m: Move, key: Key, view: Option<&CheckView>) -> Res {
        let ((real, squares), lost) = if let Some(view) = view {
            view.replies_and_hanging(b, m)
        } else {
            let undo = b.make_move(m);
            let counts = count_evasions(b);
            let lost = is_attacked(b, m.to, self.attacker.opp())
                && attackers_of(b, m.to, self.attacker).is_empty();
            b.unmake_move(m, undo);
            (counts, lost)
        };
        let n = real + squares.min(1);
        if n == 0 {
            self.store(key, 0, WON, 1);
            return WON;
        }
        open(n + u32::from(lost), 1)
    }

    fn take_children(&mut self) -> Vec<Child> {
        let mut v = self.children.pop().unwrap_or_default();
        v.clear();
        v
    }
    fn take_moves(&mut self) -> Vec<Move> {
        let mut v = self.moves.pop().unwrap_or_default();
        v.clear();
        v
    }

    fn attack(&mut self, b: &mut Board, k: Key, h: u16, tp: u32, td: u32) -> Step<Res> {
        self.tick()?;
        if h == 0 {
            return Ok(LOST);
        }
        let mut moves = self.take_moves();
        checking_moves_into(b, &mut moves);
        if moves.is_empty() {
            self.moves.push(moves);
            self.extend(k, h, (FAR, FAR));
            return Ok(LOST);
        }
        if h == 1 {
            let mut res = LOST;
            // A flight or capture rules out mate even under the block
            // conventions. Only the remaining checks need a child position.
            let view = CheckView::new(b);
            for &m in &moves {
                if let Some(v) = &view {
                    let ((real, _), _) = v.replies(b, m);
                    if real > 0 {
                        continue;
                    }
                }
                let undo = b.make_move(m);
                let won = self.finished(b);
                b.unmake_move(m, undo);
                if won? {
                    res = WON;
                    break;
                }
            }
            self.moves.push(moves);
            return Ok(res);
        }
        let mut kids = self.take_children();
        for &m in &moves {
            let key = self.child_key(b, m);
            self.fetch(key);
            let group = m.from.map_or(1000 + u16::from(m.to), |f| {
                u16::from(f) * 81 + u16::from(m.to) + 2000
            });
            kids.push(Child {
                mv: m,
                key,
                res: WON,
                group,
                block: false,
                taken: false,
                pending: false,
            });
        }
        self.moves.push(moves);
        let mut view = None;
        for c in kids.iter_mut() {
            c.res = self.look(c.key, h - 1).unwrap_or_else(|| {
                let shared = view.get_or_insert_with(|| CheckView::new(b));
                self.guess(b, c.mv, c.key, shared.as_ref())
            });
            if c.res.pn == 0 {
                let win = c.res;
                self.children.push(kids);
                return Ok(win);
            }
        }
        let res = loop {
            let (mut best, mut second) = (None::<usize>, INF);
            // The hardest check to refute, plus one for every other.
            let (mut count, mut most) = (0, 0);
            let (mut rep, mut mono) = (FREE, true);
            let mut i = 0;
            while i < kids.len() {
                // Promotions and drops on one square count once.
                let g = kids[i].group;
                let mut top = 0;
                while i < kids.len() && kids[i].group == g {
                    let r = kids[i].res;
                    if r.dn == 0 {
                        rep = rep.min(r.rep);
                        mono &= r.mono;
                    }
                    top = top.max(r.dn);
                    match best {
                        Some(j) if kids[j].res.pn <= r.pn => second = second.min(r.pn),
                        _ => {
                            if let Some(j) = best {
                                second = kids[j].res.pn;
                            }
                            best = Some(i);
                        }
                    }
                    i += 1;
                }
                count += u32::from(top > 0);
                most = most.max(top);
            }
            let dn = (most + count.saturating_sub(1)).min(MANY);
            let j = best.expect("an attacker node with checks");
            let pn = kids[j].res.pn;
            if pn == 0 {
                break kids[j].res;
            }
            if dn == 0 {
                let mut far = (FAR, FAR);
                for c in &kids {
                    let (own, low) = self.outlasts(c.key);
                    far = (far.0.min(own), far.1.min(low));
                    if far.0 <= h as i16 {
                        break;
                    }
                }
                self.extend(k, h, far);
                break Res { rep, mono, ..LOST };
            }
            if pn >= tp || dn >= td {
                break open(pn, dn);
            }
            let c = kids[j];
            let np = tp.min(second.saturating_add(1 + second / 2));
            // The parent uses max(dn) + (count - 1), not a sum. A check
            // below the maximum can catch up without raising the parent.
            // Let it reach the actual cutoff before expanding us again.
            let nd = if td >= INF { INF } else { td - (count - 1) };
            let undo = b.make_move(c.mv);
            let r = self.visit(b, c.key, h - 1, np, nd);
            b.unmake_move(c.mv, undo);
            kids[j].res = r?;
        };
        self.children.push(kids);
        Ok(res)
    }

    // Defender to move with no plies left.
    fn finished(&mut self, b: &Board) -> Step<bool> {
        self.tick()?;
        let (n, s) = count_evasions(b);
        if n + s == 0 || n > 0 {
            return Ok(n == 0);
        }
        let mut real = self.take_moves();
        let mut blocks = self.take_moves();
        evasion_moves_into(b, &mut real, &mut blocks);
        let r = if real.is_empty() {
            self.tail(b, &blocks)
        } else {
            Ok(false)
        };
        self.moves.push(real);
        self.moves.push(blocks);
        r
    }

    fn defend(&mut self, b: &mut Board, k: Key, h: u16, tp: u32, td: u32) -> Step<Res> {
        // Only a chain of free pairs keeps the horizon, so nothing below the
        // last entry with another horizon can recur.
        for (i, e) in self.path.iter().enumerate().rev() {
            if e.1 != h {
                break;
            }
            if e.0 == k {
                return Ok(Res { rep: i, ..LOST });
            }
        }
        let at = self.path.len();
        self.path.push((k, h));
        let r = self.replies(b, k, h, tp, td);
        self.path.truncate(at);
        let mut r = r?;
        if r.rep != FREE && r.rep >= at {
            r.rep = FREE;
        }
        Ok(r)
    }

    fn replies(&mut self, b: &mut Board, k: Key, h: u16, tp: u32, td: u32) -> Step<Res> {
        self.tick()?;
        let mut real = self.take_moves();
        let mut blocks = self.take_moves();
        evasion_moves_into(b, &mut real, &mut blocks);
        let folds = !blocks.is_empty() && self.folds(&real);
        let done = if real.is_empty() && self.unfinished(k) && self.tail(b, &blocks)? {
            // Mate at once: valid for every horizon.
            self.store(k, 0, WON, 1);
            Some(WON)
        } else if h == 0 {
            Some(LOST)
        } else {
            None
        };
        if let Some(r) = done {
            self.moves.push(real);
            self.moves.push(blocks);
            return Ok(r);
        }
        let mut kids = self.take_children();
        for (i, &m) in real.iter().enumerate() {
            let key = self.child_key(b, m);
            self.fetch(key);
            kids.push(Child {
                mv: m,
                key,
                res: WON,
                group: i as u16,
                block: false,
                taken: false,
                pending: false,
            });
        }
        blocks.sort_by_key(|m| m.to);
        let mut limit = h;
        for &m in &blocks {
            let key = self.child_key(b, m);
            self.fetch(key);
            if folds {
                self.fetch(key.salted(Self::block_salt(m, limit)));
            }
            kids.push(Child {
                mv: m,
                key,
                res: WON,
                group: 1000 + u16::from(m.to),
                block: folds,
                taken: false,
                pending: false,
            });
        }
        for c in kids.iter_mut() {
            c.res = if c.block {
                self.block_look(c, h, limit)
            } else {
                (self.look(c.key, h - 1)).unwrap_or_else(|| open(1, self.effort(c.mv)))
            };
        }
        let mut settled = false;
        let res = loop {
            let (mut best, mut second) = (None::<usize>, INF);
            let mut pn = 0u32;
            let mut i = 0;
            while i < kids.len() {
                let g = kids[i].group;
                let mut top = 0;
                while i < kids.len() && kids[i].group == g {
                    let r = kids[i].res;
                    top = top.max(r.pn);
                    match best {
                        // At equal disproof cost, try the reply that looks
                        // harder to mate first. Keep the tie in second.
                        Some(j)
                            if kids[j].res.dn < r.dn
                                || (kids[j].res.dn == r.dn && kids[j].res.pn >= r.pn) =>
                        {
                            second = second.min(r.dn)
                        }
                        _ => {
                            if let Some(j) = best {
                                second = kids[j].res.dn;
                            }
                            best = Some(i);
                        }
                    }
                    i += 1;
                }
                pn = (pn + top).min(MANY);
            }
            let j = best.expect("a defender node with replies");
            let dn = kids[j].res.dn;
            if dn == 0 {
                if !kids[j].block {
                    self.extend(k, h, self.outlasts(kids[j].key));
                    break kids[j].res;
                }
                if limit == h || self.policy != Profile::MidV3 {
                    break kids[j].res;
                }
                if !settled {
                    settled = true;
                    limit = self.baseline(b, &real, h)?;
                    for c in kids.iter_mut().filter(|c| c.pending) {
                        c.pending = false;
                        c.res = self.block_look(c, h, limit);
                    }
                }
                // Taking this block fails at the present allowance, but a
                // block that is not futile may raise it.
                let r = self.raise(b, &kids, j, limit, h)?;
                if r.pn != 0 {
                    break r;
                }
                kids[j].res = r;
                continue;
            }
            if pn == 0 {
                if settled || !kids.iter().any(|c| c.pending) {
                    let mono = kids.iter().all(|c| c.res.mono);
                    let sure = self.certain(b, &real, &kids, h);
                    break Res { mono, sure, ..WON };
                }
                // The non-blocks are mated and every other block can be
                // taken in time. Now the exact allowance decides.
                if self.allowed(b, &real, &kids, h)? {
                    break Res {
                        mono: false,
                        sure: self.certain(b, &real, &kids, h),
                        ..WON
                    };
                }
                let base = match self.assumed(b, &real, h) {
                    Some(n) if self.bold || n < limit => {
                        settled = self.bold;
                        n
                    }
                    _ => {
                        settled = true;
                        self.baseline(b, &real, h)?
                    }
                };
                if base == h {
                    break Res {
                        mono: false,
                        sure: self.certain(b, &real, &kids, h),
                        ..WON
                    };
                }
                limit = base;
                for c in kids.iter_mut().filter(|c| c.pending) {
                    c.pending = false;
                    c.res = self.block_look(c, h, limit);
                }
                continue;
            }
            if pn >= tp || dn >= td {
                break open(pn, dn);
            }
            let mut c = kids[j];
            let nd = td.min(second.saturating_add(1 + second / 16));
            let top = if c.group < 1000 {
                c.res.pn
            } else {
                kids.iter()
                    .filter(|x| x.group == c.group)
                    .map(|x| x.res.pn)
                    .max()
                    .unwrap_or(0)
            };
            let np = if tp >= INF { INF } else { tp - pn + top };
            if c.block {
                let taken;
                (c.res, taken) = self.block(b, c.mv, c.key, h, limit, np, nd)?;
                c.taken = taken;
                c.pending = taken && !settled;
                if taken && c.mv.from.is_none() && self.policy != Profile::MidV1 {
                    // The profile hands the piece back, so every drop on
                    // this square leads to the same position once taken.
                    for x in kids.iter_mut().filter(|x| x.group == c.group) {
                        if x.mv.from.is_none() && x.res.pn != 0 {
                            x.res = c.res;
                            x.taken = c.taken;
                            x.pending = c.pending;
                        }
                    }
                }
            } else {
                let undo = b.make_move(c.mv);
                let r = self.visit(b, c.key, h - 1, np, nd);
                b.unmake_move(c.mv, undo);
                c.res = r?;
            }
            self.note(c.mv, c.res);
            kids[j] = c;
        };
        self.children.push(kids);
        self.moves.push(real);
        self.moves.push(blocks);
        Ok(res)
    }

    // Two blocks on different squares may lead to the same board, and only
    // one of them may be futile.
    fn block_salt(m: Move, limit: u16) -> u64 {
        let from = m
            .from
            .map_or(81 + m.drop_kind.map_or(0, |k| k as u64), u64::from);
        let way = (from * 2 + u64::from(m.promote)) * 81 + u64::from(m.to);
        way * 4096 + u64::from(limit) + 1
    }

    fn taken_salt(m: Move, limit: u16) -> u64 {
        Self::block_salt(m, limit) + (1 << 40)
    }

    fn block_look(&self, c: &mut Child, h: u16, limit: u16) -> Res {
        c.taken = false;
        if let Some(r) = self.look(c.key, h - 1).filter(|r| r.pn == 0) {
            return r;
        }
        let r = self.look(c.key.salted(Self::block_salt(c.mv, limit)), h);
        if let Some(r) = r {
            c.taken = r.pn == 0;
            c.pending = c.taken;
            return r;
        }
        open(1, self.effort(c.mv))
    }

    fn squares(m: Move) -> usize {
        let from = m.drop_kind.map_or(0, |k| 81 + k as usize);
        m.from.map_or(from, usize::from) * 81 + usize::from(m.to)
    }

    // The disproof number a reply starts with: one that seldom refuted a
    // mate so far is tried after the others.
    fn effort(&self, m: Move) -> u32 {
        let (good, tried) = self.replies[Self::squares(m)];
        match (tried + 4).div_ceil(4 * good + 2) {
            0 | 1 => 1,
            2 => 2,
            3..=4 => 4,
            5..=8 => 8,
            _ => 16,
        }
    }

    // Count a reply that refuted a mate, or did not for some effort.
    fn note(&mut self, m: Move, r: Res) {
        const EFFORT: u32 = 4;
        if r.dn == 0 || r.dn > EFFORT {
            let x = &mut self.replies[Self::squares(m)];
            *x = (x.0 + u32::from(r.dn == 0), x.1 + 1);
            if x.1 >= 1 << 16 {
                *x = (x.0 / 2, x.1 / 2);
            }
        }
    }

    // A block at b is answered if the mate behind it takes h-1 plies, or if
    // taking it with check mates within limit (second value).
    #[allow(clippy::too_many_arguments)]
    fn block(
        &mut self,
        b: &mut Board,
        m: Move,
        key: Key,
        h: u16,
        limit: u16,
        tp: u32,
        td: u32,
    ) -> Step<(Res, bool)> {
        let before = self.nodes;
        let undo = b.make_move(m);
        let r = self.block_at(b, m, key, h, limit, tp, td, undo);
        b.unmake_move(m, undo);
        let r = r?;
        self.store(
            key.salted(Self::block_salt(m, limit)),
            h,
            r.0,
            self.nodes - before,
        );
        Ok(r)
    }

    #[allow(clippy::too_many_arguments)]
    fn block_at(
        &mut self,
        after: &mut Board,
        m: Move,
        key: Key,
        h: u16,
        limit: u16,
        tp: u32,
        td: u32,
        undo: MoveUndo,
    ) -> Step<(Res, bool)> {
        self.tick()?;
        let mut main = self.look(key, h - 1).unwrap_or(open(2, 1));
        let mut takes = vec![];
        // Taking is seldom needed and does not use up the horizon, so it is
        // tried last. MidV1 gains the piece and needs it more often.
        let late = if self.policy == Profile::MidV1 { 1 } else { 8 };
        for board in self.recaptures(after, m) {
            let k = self.key(&board);
            let r = self.look(k, limit).unwrap_or(open(late, 1));
            takes.push((board, k, r));
        }
        loop {
            let mut pn = main.pn;
            let mut dn = main.dn;
            let mut rep = main.rep;
            // Within the full horizon even a looser rule finds no mate.
            let mut mono = main.mono && limit == h;
            let mut best = usize::MAX;
            let mut second = INF;
            for (i, t) in takes.iter().enumerate() {
                dn = (dn + t.2.dn).min(MANY);
                rep = rep.min(t.2.rep);
                mono &= t.2.mono;
                if t.2.pn <= pn {
                    second = pn;
                    pn = t.2.pn;
                    best = i;
                } else {
                    second = second.min(t.2.pn);
                }
            }
            if pn == 0 {
                let taken = main.pn != 0;
                let mono = !taken && main.mono;
                let sure = if taken { takes[best].2.sure } else { main.sure };
                return Ok((Res { mono, sure, ..WON }, taken));
            }
            if dn == 0 {
                if self.policy == Profile::MidV3 {
                    for t in &takes {
                        if self.goes_back(after, &t.0, m, limit, undo)? {
                            let r = Res {
                                mono: false,
                                sure: !self.bold,
                                ..WON
                            };
                            return Ok((r, true));
                        }
                    }
                }
                return Ok((Res { rep, mono, ..LOST }, false));
            }
            if pn >= tp || dn >= td {
                return Ok((open(pn, dn), false));
            }
            let np = tp.min(second.saturating_add(1 + second / 4));
            if best == usize::MAX {
                let nd = if td >= INF { INF } else { td - dn + main.dn };
                main = self.visit(after, key, h - 1, np, nd)?;
            } else {
                let (board, k, r) = &mut takes[best];
                let nd = if td >= INF { INF } else { td - dn + r.dn };
                *r = self.visit(board, *k, limit, np, nd)?;
            }
        }
    }

    // The longest non-block defence by the known lengths.
    fn assumed(&self, b: &Board, real: &[Move], h: u16) -> Option<u16> {
        let known = |&m: &Move| self.least(self.child_key(b, m), h - 1).unwrap_or(h - 1) + 1;
        real.iter().map(known).max().map(|n| n.max(2))
    }

    // Can every pending block be taken within the allowance? That can often
    // be told without the exact allowance: it is enough that one reply lasts
    // as long as the longest of these mates.
    fn allowed(&mut self, b: &mut Board, real: &[Move], kids: &[Child], h: u16) -> Step<bool> {
        let mut need = 2;
        for c in kids.iter().filter(|c| c.pending) {
            let takes = self.recaptures(&b.apply(c.mv), c.mv);
            match takes
                .iter()
                .filter_map(|t| self.least(self.key(t), h))
                .min()
            {
                Some(n) => need = need.max(n),
                None => return Ok(false),
            }
        }
        let Some(most) = self.assumed(b, real, h) else {
            return Ok(false);
        };
        if need < 4 || need > most {
            return Ok(need <= most);
        }
        // A reply lasts for n plies if it is not mated within n - 3 more.
        let short = need - 3;
        let mut order = vec![];
        for &m in real {
            let k = self.child_key(b, m);
            if self.refuted(k) >= short as i16 {
                return Ok(true);
            }
            let known = self.least(k, h - 1).unwrap_or(h);
            if known > short {
                order.push((known, m));
            }
        }
        order.sort_by_key(|x| std::cmp::Reverse(x.0));
        if self.bold {
            const KEPT: usize = 1 << 20;
            const GLANCE: u64 = 100;
            // One short look finds most of the lengths that are too long.
            if self.glanced.len() >= KEPT {
                self.glanced.clear();
            }
            if !self.glanced.insert((b.hash, need)) {
                return Ok(true);
            }
            for (_, m) in order {
                if self.tried(&b.apply(m), short, GLANCE)? != Some(true) {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        for (_, m) in order {
            let undo = b.make_move(m);
            let r = self.prove(b, short);
            b.unmake_move(m, undo);
            if r?.pn != 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Does the mate against all these replies rest on no assumed length? For
    // the blocks that are taken it is enough that one of the other replies
    // is known to last as long as the longest of these mates.
    fn certain(&self, b: &Board, real: &[Move], kids: &[Child], h: u16) -> bool {
        if !self.bold {
            return true;
        }
        let mut need = 0;
        for c in kids {
            if !c.taken {
                if !c.res.sure {
                    return false;
                }
                continue;
            }
            let takes = self.recaptures(&b.apply(c.mv), c.mv);
            let known = |t: &Board| self.written(self.key(t), |s| s.safe);
            need = need.max(takes.iter().map(known).min().unwrap_or(i16::MAX));
        }
        need < 4
            || need <= h as i16
                && (real.iter()).any(|&m| self.refuted(self.child_key(b, m)) >= need - 3)
    }

    // Longest non-block defence, given that all of them are mated within h.
    fn baseline(&mut self, b: &mut Board, real: &[Move], h: u16) -> Step<u16> {
        if real.is_empty() {
            return Ok(0);
        }
        let mut order: Vec<(i16, Move)> = real
            .iter()
            .map(|&m| (-self.refuted(self.child_key(b, m)), m))
            .collect();
        order.sort_by_key(|x| x.0);
        // A reply that lasts longer than n plies needs n + 2 of them.
        let mut d = (3 - order[0].0).max(2) as u16;
        for (_, m) in order {
            if d >= h {
                break;
            }
            let undo = b.make_move(m);
            let r = (|| {
                while d < h && self.prove(b, d - 1)?.pn != 0 {
                    d += 2;
                }
                Ok(())
            })();
            b.unmake_move(m, undo);
            r?;
        }
        Ok(d.min(h))
    }

    fn taken(&mut self, b: &mut Board, m: Move, d: u16) -> Step<Res> {
        let key = self.child_key(b, m);
        let salt = key.salted(Self::taken_salt(m, d));
        if let Some(r) = self.look(salt, d).filter(|r| r.pn == 0 || r.dn == 0) {
            return Ok(r);
        }
        let before = self.nodes;
        let undo = b.make_move(m);
        let r = self.taken_at(b, m, d, undo);
        b.unmake_move(m, undo);
        let r = r?;
        self.store(salt, d, r, self.nodes - before);
        Ok(r)
    }

    fn taken_at(&mut self, after: &mut Board, m: Move, d: u16, undo: MoveUndo) -> Step<Res> {
        let mut rep = FREE;
        for mut board in self.recaptures(after, m) {
            let r = self.prove(&mut board, d)?;
            if r.pn == 0 {
                return Ok(Res { mono: false, ..r });
            }
            rep = rep.min(r.rep);
        }
        if self.policy == Profile::MidV3 {
            for board in self.recaptures(after, m) {
                if self.goes_back(after, &board, m, d, undo)? {
                    return Ok(Res {
                        mono: false,
                        sure: !self.bold,
                        ..WON
                    });
                }
            }
        }
        Ok(Res {
            rep,
            mono: false,
            ..LOST
        })
    }

    // MidV3: blocks that are not futile raise the allowance, the shortest
    // first. Can kids[j], which outlasts h, be taken at the final one?
    fn raise(&mut self, b: &mut Board, kids: &[Child], j: usize, base: u16, h: u16) -> Step<Res> {
        let mut rep = kids[j].res.rep;
        if self.bold {
            // At most any block that is mated in time raises the allowance.
            // What fails even so fails with the right one.
            let mut d = base;
            for (_, c) in kids.iter().enumerate().filter(|x| x.0 != j && x.1.block) {
                let undo = b.make_move(c.mv);
                let r = self.prove(b, h - 1);
                b.unmake_move(c.mv, undo);
                if r?.pn == 0 {
                    d = d.max(self.least(c.key, h - 1).unwrap_or(h - 1) + 1);
                }
            }
            let r = self.taken(b, kids[j].mv, d)?;
            rep = rep.min(r.rep);
            return Ok(if r.pn == 0 {
                Res { sure: false, ..r }
            } else {
                Res { rep, ..r }
            });
        }
        if let Some(r) = self.raised(b, kids, j, base, h)? {
            return Ok(r);
        }
        let mut last = vec![];
        for (i, c) in kids.iter().enumerate() {
            if i == j || !c.block {
                continue;
            }
            let r = self.taken(b, c.mv, base)?;
            if r.pn == 0 {
                continue;
            }
            rep = rep.min(r.rep);
            let undo = b.make_move(c.mv);
            let r = (|| {
                if self.prove(b, h - 1)?.pn != 0 {
                    return Ok(None);
                }
                let mut d = base.max(2);
                while d < h && self.prove(b, d - 1)?.pn != 0 {
                    d += 2;
                }
                Ok(Some(d))
            })();
            b.unmake_move(c.mv, undo);
            last.extend(r?.map(|d| (d, c.mv)));
        }
        last.sort_by_key(|x| x.0);
        let mut d = base;
        for (w, m) in last {
            if w <= d {
                continue;
            }
            let r = self.taken(b, m, d)?;
            if r.pn == 0 {
                continue;
            }
            rep = rep.min(r.rep);
            d = w;
            let r = self.taken(b, kids[j].mv, d)?;
            if r.pn == 0 {
                return Ok(r);
            }
            rep = rep.min(r.rep);
        }
        Ok(Res {
            rep,
            mono: false,
            ..LOST
        })
    }

    // The allowance reaches d if some other block outlasts d - 2 plies and
    // cannot be taken within them: when its turn comes, either the allowance
    // is there already or this block raises it. So kids[j] can often be taken
    // without the exact length of every block.
    fn raised(
        &mut self,
        b: &mut Board,
        kids: &[Child],
        j: usize,
        base: u16,
        h: u16,
    ) -> Step<Option<Res>> {
        const TRIES: u64 = 20_000;
        let known = |s: &Self, c: &Child| {
            let n = s.written(c.key, |s| s.proven);
            (n < h as i16).then_some(n as u16 + 1)
        };
        let mut others: Vec<(u16, usize)> = (kids.iter().enumerate())
            .filter(|(i, c)| *i != j && c.block)
            .filter_map(|(i, c)| Some((known(self, c)?, i)))
            .collect();
        others.sort_by_key(|x| std::cmp::Reverse(x.0));
        let Some(&(most, _)) = others.first() else {
            return Ok(None);
        };
        let budget = self.budget;
        for d in (base + 2..=most.min(h)).step_by(2) {
            self.budget = budget.min(self.nodes.saturating_add(TRIES));
            let r = self.taken(b, kids[j].mv, d);
            self.budget = budget;
            if self.over() {
                return Err(Stop);
            }
            let Some(won) = r.ok().filter(|r| r.pn == 0) else {
                continue;
            };
            for &(_, i) in others.iter().take_while(|x| x.0 >= d) {
                self.budget = budget.min(self.nodes.saturating_add(TRIES));
                let holds = self.reaches(b, &kids[i], d, h);
                self.budget = budget;
                match holds {
                    Ok(true) => return Ok(Some(won)),
                    Ok(false) => {}
                    Err(Stop) if self.over() => return Err(Stop),
                    Err(Stop) => {}
                }
            }
        }
        Ok(None)
    }

    // Is this block mated in time, but not within d - 2 plies in any way?
    fn reaches(&mut self, b: &mut Board, c: &Child, d: u16, h: u16) -> Step<bool> {
        let undo = b.make_move(c.mv);
        let r =
            (|| Ok(self.prove(b, d.saturating_sub(3))?.pn != 0 && self.prove(b, h - 1)?.pn == 0))();
        b.unmake_move(c.mv, undo);
        Ok(r? && self.taken(b, c.mv, d - 2)?.pn != 0)
    }

    // Board follows from after by taking the block m. The test repeats on
    // every visit, so it is kept in the table.
    fn goes_back(
        &mut self,
        after: &Board,
        board: &Board,
        m: Move,
        limit: u16,
        undo: MoveUndo,
    ) -> Step<bool> {
        if limit < 2 {
            return Ok(false);
        }
        let mut node = after.clone();
        node.unmake_move(m, undo);
        let left = limit.min(RETURN);
        if !near(board, &node, self.attacker, left) {
            return Ok(false);
        }
        let k = self.key(board);
        let k = Key(
            k.0 ^ node.board_hash.rotate_left(23),
            k.1 ^ 0x5bd1_e995,
            k.2,
        );
        let k = k.salted(u64::from(limit));
        if let Some(r) = self.look(k, limit).filter(|r| r.pn == 0 || r.dn == 0) {
            return Ok(r.pn == 0);
        }
        let before = self.nodes;
        let r = self.returns(board, &node, &mut vec![], limit, left)?;
        let r0 = Res {
            mono: false,
            sure: !self.bold,
            ..if r { WON } else { LOST }
        };
        self.store(k, limit, r0, self.nodes - before);
        Ok(r)
    }

    // MidV3: can the attacker force the position before the block within
    // left plies, or a mate within limit against some of the replies?
    fn returns(
        &mut self,
        b: &Board,
        node: &Board,
        seen: &mut Vec<Board>,
        limit: u16,
        left: u16,
    ) -> Step<bool> {
        if !near(b, node, self.attacker, left) {
            return Ok(false);
        }
        self.tick()?;
        if b == node {
            return Ok(true);
        }
        if left < 2 || seen.contains(b) {
            return Ok(false);
        }
        seen.push(b.clone());
        let r = self.returns_from(b, node, seen, limit, left);
        seen.pop();
        r
    }

    fn returns_from(
        &mut self,
        b: &Board,
        node: &Board,
        seen: &mut Vec<Board>,
        limit: u16,
        left: u16,
    ) -> Step<bool> {
        let (mut moves, mut blocks) = (vec![], vec![]);
        evasion_moves_into(b, &mut moves, &mut blocks);
        let first_block = moves.len();
        moves.extend(blocks);
        let mut rest = vec![];
        let mut any = false;
        for (i, m) in moves.into_iter().enumerate() {
            let next = b.apply(m);
            let mut found = false;
            if quiet(b, m) && &next != node && !seen.contains(&next) {
                seen.push(next.clone());
                let mut checks = vec![];
                checking_moves_into(&next, &mut checks);
                for c in checks {
                    if quiet(&next, c)
                        && self.returns(&next.apply(c), node, seen, limit - 2, left - 2)?
                    {
                        found = true;
                        break;
                    }
                }
                seen.pop();
            }
            any |= found;
            if !found {
                rest.push((next, m, i >= first_block));
            }
        }
        if !any {
            return Ok(false);
        }
        for (mut next, m, block) in rest {
            if self.prove(&mut next, limit - 1)?.pn != 0
                && !(block && self.taken(&mut b.clone(), m, limit - 2)?.pn == 0)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The positions of a line, from the first to the one after the last move.
fn replay(root: &Board, line: &[Move]) -> Vec<Board> {
    let mut boards = vec![root.clone()];
    for &m in line {
        boards.push(boards[boards.len() - 1].apply(m));
    }
    boards
}

fn quiet(b: &Board, m: Move) -> bool {
    m.from.is_some() && b.squares[m.to as usize].is_none()
}

// Quiet moves keep both hands, and each puts at most one piece in place.
fn near(b: &Board, a: &Board, attacker: Color, left: u16) -> bool {
    let mut off = [0; 2];
    a.turn == b.turn
        && a.hand_black == b.hand_black
        && a.hand_white == b.hand_white
        && a.squares.iter().zip(&b.squares).all(|(x, y)| match x {
            Some(p) if x != y => {
                let side = &mut off[usize::from(p.color == attacker)];
                *side += 1;
                *side <= left / 2
            }
            _ => true,
        })
}
