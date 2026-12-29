//! Exact bounded search under versioned tsume composition profiles.
pub mod strict;
use rust_tsume::{
    board::{Board, DefenderHandMode, Move},
    movegen::{checking_moves, evasion_moves, in_check, legal_moves},
    piece::{Color, PieceKind},
};
use std::collections::{BTreeSet, HashMap, HashSet};

pub fn parse(sfen: &str, explicit: bool) -> Result<Board, String> {
    let fields: Vec<_> = sfen.split_whitespace().collect();
    if fields.len() != 4
        || !sfen.is_ascii()
        || !fields[3].bytes().all(|c| c.is_ascii_digit())
        || fields[3].parse::<u32>().unwrap_or(0) == 0
    {
        return Err("expected four SFEN fields and a positive move number".into());
    }
    for row in fields[0].split('/') {
        let mut promoted = false;
        for c in row.chars() {
            if c == '0' || (promoted && !"PLNSBRplnsbr".contains(c)) {
                return Err("invalid SFEN rank".into());
            }
            promoted = c == '+';
        }
        if promoted {
            return Err("incomplete promotion".into());
        }
    }
    if fields[2] != "-" {
        let mut count = false;
        let mut seen = HashSet::new();
        for c in fields[2].chars() {
            if c.is_ascii_digit() {
                if !count && c == '0' {
                    return Err("invalid count".into());
                }
                count = true;
            } else {
                if !seen.insert(c) {
                    return Err("duplicate hand piece".into());
                }
                count = false;
            }
        }
        if count {
            return Err("dangling hand count".into());
        }
    }
    let side = match fields[1] {
        "b" => Color::Black,
        "w" => Color::White,
        _ => return Err("invalid turn".into()),
    };
    Board::from_sfen_init(
        sfen,
        side,
        if explicit {
            DefenderHandMode::Explicit
        } else {
            DefenderHandMode::ComplementIfOmitted
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Strict,
    TailV1,
    /// Skip a block and its checking recapture within the non-block allowance.
    MidV1,
    /// MidV1, but the recaptured piece goes back to the defender's hand
    /// before the allowance is tested. A gain the mate depends on is kept.
    MidV2,
}
impl Profile {
    pub(crate) fn is_mid(self) -> bool {
        matches!(self, Profile::MidV1 | Profile::MidV2)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generator {
    Staged,
    Eager,
    Replay,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Line {
    pub moves: Vec<String>,
    pub surplus: u16,
    pub hidden_tail: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Solution {
    pub length: u16,
    pub lines: Vec<Line>,
    pub attack_forks: u64,
    pub defense_forks: u64,
    pub shorter_replies: u64,
}
impl Solution {
    /// Terminal promotion/nonpromotion on the same squares is a single
    /// presentation class. The two original lines remain available.
    pub fn class_keys(&self) -> BTreeSet<Vec<String>> {
        self.lines
            .iter()
            .filter(|l| l.surplus == 0)
            .map(|l| {
                let mut seq = l.moves.clone();
                if let Some(last) = seq.last_mut() {
                    *last = last.trim_end_matches('+').into();
                }
                seq
            })
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Found(Solution),
    Beyond(u16),
    Interrupted { exact_length: Option<u16> },
}

struct Stop;
type Step<T> = Result<T, Stop>;

// Hashes only select buckets. Repetition depends on the complete path.
struct Entry {
    path: Vec<Board>,
    won: bool,
}
type Cache = std::collections::HashMap<(u64, u16), Entry>;

pub struct Search {
    tails: HashSet<[Option<rust_tsume::piece::Piece>; 81]>,
    cache: Option<Cache>,
    memo: Option<memo::Memo>,
    attacker: Color,
    policy: Profile,
    generator: Generator,
    budget: u64,
    pub visits: u64,
    pub deferred: u64,
    history: HashMap<u64, Move>,
    path: Vec<Board>,
}
impl Search {
    pub fn new(root: &Board, policy: Profile, generator: Generator, budget: u64) -> Self {
        Self {
            tails: HashSet::new(),
            cache: None,
            memo: None,
            attacker: root.turn,
            policy,
            generator,
            budget,
            visits: 0,
            deferred: 0,
            history: HashMap::new(),
            path: Vec::new(),
        }
    }
    /// Reuse completed decisions near the root within this search only.
    pub fn with_cache(mut self, enabled: bool) -> Self {
        self.cache = enabled.then(Cache::new);
        self
    }
    /// Share proven and refuted bounds between all paths to a position.
    /// Every paid ply lowers the horizon, so the length needs no history.
    /// Not for forks of a fixed line, where earlier positions matter.
    pub fn with_memo(mut self, enabled: bool) -> Self {
        self.memo = enabled.then(memo::Memo::default);
        self
    }
    fn tick(&mut self) -> Step<()> {
        if self.visits == self.budget {
            return Err(Stop);
        }
        self.visits += 1;
        Ok(())
    }
    fn remember(&mut self, b: &Board, m: Move) {
        if self.generator == Generator::Staged && self.history.len() < 131_072 {
            self.history.insert(b.hash, m);
        }
    }
    fn prefer_in(&self, b: &Board, moves: &mut Vec<Move>) {
        if self.generator == Generator::Staged {
            if let Some(&m) = self.history.get(&b.hash) {
                if let Some(i) = moves.iter().position(|&x| x == m) {
                    moves.remove(i);
                    moves.insert(0, m);
                }
            }
        }
    }
    pub(crate) fn take_history(&mut self) -> HashMap<u64, Move> {
        std::mem::take(&mut self.history)
    }
    pub(crate) fn restore_history(&mut self, history: HashMap<u64, Move>) {
        self.history = history;
    }
    fn checks(&self, b: &Board) -> Vec<Move> {
        if self.generator == Generator::Replay {
            legal_moves(b)
                .into_iter()
                .filter(|&m| in_check(&b.apply(m), b.turn.opp()))
                .collect()
        } else {
            let mut moves = checking_moves(b);
            if self.generator == Generator::Staged {
                // Near-king checks, captures and promotions first; this is
                // only move ordering, never a filter on legal checks.
                if let Some(ksq) = b.king_sq(b.turn.opp()) {
                    let kf = (ksq % 9) as i32;
                    let kr = (ksq / 9) as i32;
                    moves.sort_by_cached_key(|&m| {
                        let dist = ((m.to % 9) as i32 - kf)
                            .abs()
                            .max(((m.to / 9) as i32 - kr).abs());
                        let not_capture = i32::from(b.squares[m.to as usize].is_none());
                        let drop_pen = match m.drop_kind {
                            None => 0,
                            Some(PieceKind::Gold | PieceKind::Silver) => 1,
                            Some(PieceKind::Rook | PieceKind::Bishop) => 2,
                            Some(_) => 3,
                        };
                        (dist > 1, not_capture, dist, !m.promote, drop_pen)
                    });
                }
                self.prefer_in(b, &mut moves);
            }
            moves
        }
    }
    fn defenses(&mut self, b: &Board) -> (Vec<Move>, Vec<Move>) {
        debug_assert!(in_check(b, b.turn));
        if self.generator == Generator::Replay {
            return legal_moves(b).into_iter().partition(|m| {
                b.squares[m.to as usize].is_some()
                    || m.from
                        .is_some_and(|s| b.squares[s as usize].unwrap().kind == PieceKind::King)
            });
        }
        let (mut real, mut blocks) = evasion_moves(b);
        if self.generator == Generator::Staged {
            if blocks.len() > 1 {
                // Group by drop destination or by (from,to). Promotion first.
                blocks.sort_by_key(|m| {
                    (
                        m.from.is_none(),
                        m.to,
                        m.drop_kind.map(|k| k as u8),
                        !m.promote,
                    )
                });
                let mut seen = HashSet::new();
                let (mut first, rest): (Vec<_>, Vec<_>) = blocks
                    .into_iter()
                    .partition(|m| seen.insert((m.from, m.to)));
                self.deferred += rest.len() as u64;
                first.extend(rest);
                blocks = first;
            }
            // Capturing the checker before king flights tends to refute a
            // false check sooner; history moves take priority in either set.
            real.sort_by_key(|m| i32::from(b.squares[m.to as usize].is_none()));
            self.prefer_in(b, &mut real);
            self.prefer_in(b, &mut blocks);
        }
        (real, blocks)
    }
    // Called on a defender node already pushed onto the current path.
    // T(q): there are no real replies and every block has a checking
    // capture leading to T. Each pair removes one defending piece.
    fn tail(
        &mut self,
        b: &Board,
        blocks: &[Move],
        mut record: Option<&mut explain::TailNode>,
    ) -> Step<bool> {
        if self.policy == Profile::Strict {
            return Ok(blocks.is_empty());
        }
        for &a in blocks {
            self.tick()?;
            let after = b.apply(a);
            if self.memo.is_none() && self.path.contains(&after) {
                return Ok(false);
            }
            self.path.push(after.clone());
            let mut found = false;
            for c in self
                .checks(&after)
                .into_iter()
                .filter(|m| m.to == a.to && m.from.is_some())
            {
                let child = after.apply(c);
                if let Some(node) = record.as_deref_mut() {
                    let Some(terminal) = self.tail_node(&child)? else {
                        continue;
                    };
                    node.defenses.push(explain::TailDefense {
                        usi: a.to_usi(),
                        witness: c.to_usi(),
                        terminal,
                    });
                } else if !self.win(&child, 0)? {
                    continue;
                }
                found = true;
                break;
            }
            self.path.pop();
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn win(&mut self, b: &Board, h: u16) -> Step<bool> {
        self.tick()?;
        if self.memo.is_some() {
            return self.win_memo(b, h);
        }
        if self.path.contains(b) {
            return Ok(false);
        }
        self.path.push(b.clone());
        // A free block/capture pair never decreases the attacker's total
        // inventory (MidV2 returns the capture, leaving it unchanged). Each paid defender move can decrease it by at most
        // one. Earlier boards below this floor cannot recur, even during
        // a zero-cost chain. Compare every remaining board exactly.
        let mid = self.policy.is_mid();
        let attacker = self.attacker;
        let inventory = |pos: &Board| {
            pos.occ(attacker).count_ones()
                + pos
                    .hand(attacker)
                    .iter()
                    .map(|&x| u32::from(x))
                    .sum::<u32>()
        };
        let floor = if mid {
            inventory(b).saturating_sub(u32::from(h / 2))
        } else {
            0
        };
        let relevant = |p: &&Board| !mid || inventory(p) >= floor;
        let cacheable = self.cache.is_some() && (self.path.len() <= 8 || (mid && h <= 2));
        if cacheable {
            if let Some(entry) = self.cache.as_ref().and_then(|c| c.get(&(b.hash, h))) {
                if self.path.iter().filter(relevant).eq(&entry.path) {
                    self.path.pop();
                    return Ok(entry.won);
                }
            }
        }
        let result = self.win_here(b, h);
        if cacheable {
            if let (Some(cache), Ok(won)) = (&mut self.cache, &result) {
                let capacity = if mid { 32768 } else { 4096 };
                if cache.len() < capacity && (!mid || *won || h >= 2) {
                    cache.insert(
                        (b.hash, h),
                        Entry {
                            path: self.path.iter().filter(relevant).cloned().collect(),
                            won: *won,
                        },
                    );
                }
            }
        }
        self.path.pop();
        result
    }
    fn win_here(&mut self, b: &Board, h: u16) -> Step<bool> {
        if b.turn == self.attacker {
            if h == 0 {
                return Ok(false);
            }
            for m in self.checks(b) {
                if self.win(&b.apply(m), h - 1)? {
                    self.remember(b, m);
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let (real, blocks) = self.defenses(b);
        if self.policy.is_mid()
            && real.is_empty()
            && !blocks.is_empty()
            && self.cache.is_some()
            && self.can_share_tail(b)
            && self.universal_tail(b)?
        {
            return Ok(true);
        }
        if real.is_empty() && self.tail(b, &blocks, None)? {
            return Ok(true);
        }
        if h == 0 {
            return Ok(false);
        }
        if self.policy.is_mid() && !real.is_empty() && !blocks.is_empty() {
            return self.mid_win(b, &real, &blocks, h);
        }
        for m in real.into_iter().chain(blocks) {
            if !self.win(&b.apply(m), h - 1)? {
                self.remember(b, m);
                return Ok(false);
            }
        }
        Ok(true)
    }
    // Precondition: h is the exact optimal value with this prefix.
    fn collect(
        &mut self,
        b: &Board,
        h: u16,
        prefix: &mut Vec<String>,
        s: &mut Solution,
    ) -> Step<()> {
        self.tick()?;
        if h == 0 {
            s.lines.push(Line {
                moves: prefix.clone(),
                surplus: b.hand(self.attacker).iter().map(|&n| n as u16).sum(),
                hidden_tail: !legal_moves(b).is_empty(),
            });
            return Ok(());
        }
        self.path.push(b.clone());
        let attack = b.turn == self.attacker;
        let moves = if attack {
            self.checks(b)
        } else {
            let (mut real, blocks) = self.defenses(b);
            real.extend(blocks);
            real
        };
        let mut kept = 0;
        for m in moves {
            let child = b.apply(m);
            // Under MidV1/V2 a defender reply may be covered only by a
            // zero-cost pair. Do not splice that pair into a displayed PV.
            if (attack || self.policy.is_mid()) && !self.win(&child, h - 1)? {
                continue;
            }
            if !attack && h >= 3 && self.win(&child, h - 3)? {
                s.shorter_replies += 1;
                continue;
            }
            kept += 1;
            prefix.push(m.to_usi());
            self.collect(&child, h - 1, prefix, s)?;
            prefix.pop();
        }
        assert!(kept > 0);
        if kept > 1 {
            if attack {
                s.attack_forks += 1;
            } else {
                s.defense_forks += 1;
            }
        }
        self.path.pop();
        Ok(())
    }
    pub fn solve(self, root: &Board, horizon: u16) -> (Outcome, u64, u64) {
        assert_eq!(root.turn, self.attacker);
        self.solve_from(root, horizon, Vec::new())
    }
    fn solve_from(
        mut self,
        root: &Board,
        horizon: u16,
        mut prefix: Vec<String>,
    ) -> (Outcome, u64, u64) {
        assert!(horizon as usize <= pvs::MAX_PLIES);
        let offset = prefix.len() as u16;
        let mut result = Outcome::Beyond(horizon);
        for total in (1..=horizon).step_by(2).filter(|&n| n >= offset) {
            let h = total - offset;
            match self.win(root, h) {
                Ok(false) => continue,
                Err(_) => {
                    result = Outcome::Interrupted { exact_length: None };
                    break;
                }
                Ok(true) => {}
            }
            let mut s = Solution {
                length: total,
                lines: vec![],
                attack_forks: 0,
                defense_forks: 0,
                shorter_replies: 0,
            };
            result = match self.collect(root, h, &mut prefix, &mut s) {
                Ok(()) => {
                    s.lines.sort();
                    Outcome::Found(s)
                }
                Err(_) => Outcome::Interrupted {
                    exact_length: Some(total),
                },
            };
            break;
        }
        (result, self.visits, self.deferred)
    }
}

pub mod compose;
pub mod evidence;
pub mod explain;
pub mod price;

pub mod pvs;
pub mod variations;
pub mod why;

mod memo;
pub mod mid;
