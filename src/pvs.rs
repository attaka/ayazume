//! Coequal variations of a replayed PV, partitioned by first differing defence.
mod promotion;
pub use promotion::promotion_seeds;
mod rebuild;
pub use rebuild::{spectrum, Comparison, Spectrum, StrategyLines};

use super::{legal_moves, Board, Generator, Move, Outcome, Profile, Search, Solution, Step};
use rust_tsume::mudaai::verify_line_modulo;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Longest line accepted by PV replay and enumeration. Award-winning works
/// include mates well beyond 127 plies; keep the bound large enough for them.
pub const MAX_PLIES: usize = 2048;

#[derive(Debug, PartialEq, Eq)]
pub struct Pvs {
    pub plies: u16,
    /// Lines that differ only by an equal choice of the attacker are listed
    /// too. See [`Pvs::variations`].
    pub lines: BTreeSet<Vec<String>>,
    /// Lines in which the attacker chooses another check of equal length on
    /// the way of the seed itself.
    pub others: BTreeSet<Vec<String>>,
    pub complete: bool,
    pub visits: u64,
}

impl Pvs {
    /// One line for each way to defend. Where the attacker has equal choices
    /// in a variation, only the one that leaves the fewest lines is followed,
    /// and a promotion before the same move without it.
    pub fn variations(&self) -> BTreeSet<&Vec<String>> {
        let lines: Vec<_> = self.lines.iter().collect();
        one_attack(&lines, 0).into_iter().collect()
    }
}

// The lines are sorted and agree up to the given ply.
fn one_attack<'a>(lines: &[&'a Vec<String>], mut ply: usize) -> Vec<&'a Vec<String>> {
    while let [first, .., last] = lines {
        if first[ply] == last[ply] {
            ply += 1;
            continue;
        }
        let groups = lines.chunk_by(|a, b| a[ply] == b[ply]);
        let kept = groups.map(|group| one_attack(group, ply + 1));
        return if ply % 2 == 1 {
            kept.flatten().collect()
        } else {
            kept.min_by_key(|kept| (kept.len(), !kept[0][ply].ends_with('+')))
                .unwrap_or_default()
        };
    }
    lines.to_vec()
}

struct Seed {
    boards: Vec<Board>,
    moves: Vec<Move>,
    prefix: Vec<String>,
    set: Pvs,
}

impl Seed {
    fn replay(root: &Board, seed: &str) -> Result<Self, String> {
        let n = seed.split_whitespace().count();
        if n > MAX_PLIES || n.is_multiple_of(2) {
            return Err(format!("expected an odd PV length in 1..={MAX_PLIES}"));
        }
        let plies = n as u16;
        let mut replay = Search::new(root, Profile::TailV1, Generator::Staged, 0);
        let (end, prefix) = replay.play_prefix(root, seed, plies)?;
        let moves = prefix
            .iter()
            .map(|s| Move::from_usi(s).ok_or("invalid PV"))
            .collect::<Result<Vec<_>, _>>()?;
        if !verify_line_modulo(root, &moves) {
            return Err("PV does not end in mate".into());
        }
        let mut set = Pvs {
            plies,
            lines: BTreeSet::new(),
            others: BTreeSet::new(),
            complete: true,
            visits: 0,
        };
        if end.hand(root.turn).iter().all(|&n| n == 0) {
            set.lines.insert(prefix.clone());
        }
        replay.path.push(end);
        Ok(Self {
            boards: replay.path,
            moves,
            prefix,
            set,
        })
    }

    // Share the bounded search across seed suffixes, even when the
    // alternative replies were enumerated with the original solver.
    fn check_prefix(&mut self, policy: Profile, budget: u64) -> Option<UnfinishedFork> {
        if self.set.lines.is_empty() || self.moves.len() < 3 {
            return None;
        }
        let left = budget - self.set.visits;
        let mut exact = crate::exact::Exact::new(
            &self.boards[0],
            policy,
            if left >= 100_000 { 16 } else { 1 },
        );
        exact.allow(left, None);
        let open = exact.check_prefix(&self.boards, &self.moves, &mut self.set.lines);
        self.set.visits += exact.nodes;
        open.map(|(i, stage)| UnfinishedFork::exact(i, self.moves[i], stage, self.set.plies))
    }

    fn forks(&self) -> Vec<Fork> {
        let mut forks = vec![];
        for i in (1..self.moves.len()).step_by(2).rev() {
            let board = &self.boards[i];
            for reply in legal_moves(board) {
                if reply != self.moves[i] && !self.boards[..=i].contains(&board.apply(reply)) {
                    forks.push(Fork { i, reply });
                }
            }
        }
        forks
    }

    fn branch(&self, f: Fork, policy: Profile, budget: u64) -> (Search, Board, Vec<String>) {
        let mut branch =
            Search::new(&self.boards[0], policy, Generator::Staged, budget).with_cache(true);
        branch.path.extend_from_slice(&self.boards[..=f.i]);
        branch.given = branch.path.len();
        let mut start = self.prefix[..f.i].to_vec();
        start.push(f.reply.to_usi());
        (branch, self.boards[f.i].apply(f.reply), start)
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
struct Fork {
    i: usize,
    reply: Move,
}

/// Verify the seed as well as its alternatives. Late forks first. Never publish a partial subtree.
pub fn enumerate(root: &Board, seed: &str, budget: u64) -> Result<Pvs, String> {
    enumerate_profile(root, seed, budget, Profile::TailV1)
}

pub fn enumerate_profile(
    root: &Board,
    seed: &str,
    budget: u64,
    policy: Profile,
) -> Result<Pvs, String> {
    Ok(enumerate_with_overruns(root, seed, budget, policy)?.0)
}

pub type Overrun = (usize, Move);

/// Return replies exceeding the target as zero-based offsets into the seed.
pub fn enumerate_with_overruns(
    root: &Board,
    seed: &str,
    budget: u64,
    policy: Profile,
) -> Result<(Pvs, Vec<Overrun>), String> {
    let mut seed = Seed::replay(root, seed)?;
    let mut overruns = Vec::new();
    for f in seed.forks() {
        let (branch, child, start) = seed.branch(f, policy, budget - seed.set.visits);
        let (outcome, used, _) = branch.solve_from(&child, seed.set.plies, start);
        seed.set.visits += used;
        match outcome {
            Outcome::Found(s) if s.length == seed.set.plies => {
                seed.set.lines.extend(s.variations(f.i + 1));
            }
            Outcome::Beyond(_) => overruns.push((f.i, f.reply)),
            Outcome::Interrupted { .. } => {
                seed.set.complete = false;
                break;
            }
            _ => {}
        }
    }
    if seed.check_prefix(policy, budget).is_some() {
        seed.set.complete = false;
    }
    Ok((seed.set, overruns))
}

/// The strict strategy can contain longer-than-necessary responses. Keep
/// those witnesses separate until their forks have been searched exactly.
pub struct Review {
    pub pvs: Pvs,
    pub pending: BTreeSet<Vec<String>>,
    pub scan_complete: Option<bool>,
    pub rounds: u8,
    pub unresolved: usize,
    pub unfinished: Vec<UnfinishedFork>,
    pub shorter: usize,
    /// (defence ply, reply, proven total upper bound including the prefix).
    pub reductions: Vec<(usize, String, u16)>,
    /// Replies not mated within the target length, by index and move.
    /// A futile block is listed too: see [`outlasts`].
    pub overruns: Vec<Overrun>,
    /// Only from the exact search: how the target compares with the least
    /// length, and the checks beside the seed that may still mate as soon.
    pub attack: Option<(crate::exact::Target, usize)>,
}

/// Next outstanding decision on a specific history, not a proven bound.
#[derive(Debug, PartialEq, Eq)]
pub struct UnfinishedFork {
    pub ply: usize,
    pub reply: String,
    pub stage: &'static str,
    pub total_limit: u16,
}

impl UnfinishedFork {
    fn exact(i: usize, reply: Move, stage: crate::exact::Inspection, plies: u16) -> Self {
        use crate::exact::Inspection::*;
        Self {
            ply: i + 1,
            reply: reply.to_usi(),
            stage: match stage {
                Shorten => "Shorten",
                Prove => "Prove",
                Block => "Block",
                Surplus => "Surplus",
                Collect => "Collect",
            },
            total_limit: if stage == Shorten { plies - 2 } else { plies },
        }
    }
}

// Only resume from a completed decision on exactly this fork, with
// the same prefix, profile and target. Never reuse an interrupted search.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Shorten(u16),
    Prove,
    Collect,
}

impl Search {
    // Try cheap short mates first. Asking for h-2 directly can spend
    // the whole round on an early, long check before finding a mate in
    // one. Resume at the first depth not decided on this exact path.
    fn at_target(
        &mut self,
        b: &Board,
        mut prefix: Vec<String>,
        plies: u16,
        stage: &mut Stage,
    ) -> Step<Option<Solution>> {
        let h = plies - prefix.len() as u16;
        while let Stage::Shorten(depth) = *stage {
            if depth >= h {
                *stage = Stage::Prove;
                break;
            }
            if self.win(b, depth)? {
                return Ok(None);
            }
            *stage = Stage::Shorten(depth + 2);
        }
        let mut sol = Solution {
            length: plies,
            lines: vec![],
            attack_forks: 0,
            defense_forks: 0,
            shorter_replies: 0,
        };
        if *stage == Stage::Prove {
            if !self.win(b, h)? {
                return Ok(Some(sol));
            }
            *stage = Stage::Collect;
        }
        self.collect(b, h, &mut prefix, &mut sol)?;
        Ok(Some(sol))
    }
}

/// Inspired by shtsume's make_tree / bns_plus loop. Increase the visit
/// allowance of unresolved forks on each pass, without increasing the
/// global budget. A completed fork is never searched again.
pub fn review(
    root: &Board,
    seed: &str,
    strategy: Option<&StrategyLines>,
    budget: u64,
    policy: Profile,
    level: u8,
) -> Result<Review, String> {
    if !(1..=50).contains(&level) {
        return Err("review level must be in 1..=50".into());
    }
    let mut seed = Seed::replay(root, seed)?;
    let mut todo = seed
        .forks()
        .into_iter()
        .map(|f| (f, Stage::Shorten(1)))
        .collect::<Vec<_>>();
    let mut witnesses = vec![];
    let mut scan_complete = None;
    if let Some(scan) = strategy {
        if scan.root != *root || scan.visits > budget {
            return Err("incompatible strategy scan".into());
        }
        seed.set.visits = scan.visits;
        scan_complete = Some(scan.complete);
        if let Some((representative, lines)) = &scan.solved {
            if policy == scan.policy && representative == &seed.moves {
                seed.set.lines.extend(
                    lines
                        .iter()
                        .filter(|line| {
                            line.iter()
                                .zip(&seed.prefix)
                                .position(|(x, y)| x != y)
                                .is_some_and(|i| i % 2 == 1)
                        })
                        .cloned(),
                );
            }
        }
        // A proof path is a search hint until this profile rules out a shorter mate.
        for line in &scan.lines {
            if line.len() != seed.moves.len() {
                continue;
            }
            if let Some(i) = line.iter().zip(&seed.moves).position(|(x, y)| x != y) {
                if i % 2 == 1 {
                    witnesses.push((
                        Fork { i, reply: line[i] },
                        line.iter().map(Move::to_usi).collect::<Vec<_>>(),
                    ));
                }
            }
        }
    }
    let guided: HashSet<_> = witnesses.iter().map(|(f, _)| *f).collect();
    todo.sort_by_key(|(f, _)| !guided.contains(f));
    let mut reductions = vec![];
    let mut overruns = vec![];
    let mut rounds = 0;
    let mut histories: HashMap<Fork, crate::FastMap<u64, Move>> = HashMap::new();
    // The last round can finish later siblings cheaply after a costly
    // earlier fork hit its share. Reassign that remainder to pending forks.
    while !todo.is_empty() && seed.set.visits < budget {
        let round = (rounds + 1).min(level);
        rounds = round;
        // Passes have weights 1, 2, ... level. Return unused visits to
        // siblings and later passes. Widen before multiplying the budget.
        let weight: u128 = (round..=level).map(u128::from).sum();
        let mut pool = (u128::from(budget - seed.set.visits) * u128::from(round) / weight) as u64;
        let count = todo.len();
        let mut pending = vec![];
        for (j, (f, mut stage)) in todo.into_iter().enumerate() {
            let cap = pool.div_ceil((count - j) as u64);
            if cap == 0 {
                pending.push((f, stage));
                continue;
            }
            let (mut branch, b, prefix) = seed.branch(f, policy, cap);
            if let Some(history) = histories.remove(&f) {
                branch.restore_history(history);
            }
            let outcome = branch.at_target(&b, prefix, seed.set.plies, &mut stage);
            if outcome.is_err() {
                histories.insert(f, branch.take_history());
            }
            match outcome {
                Ok(None) => {
                    let Stage::Shorten(depth) = stage else {
                        unreachable!()
                    };
                    reductions.push((f.i + 1, f.reply.to_usi(), (f.i + 1) as u16 + depth));
                }
                Ok(Some(sol)) if sol.lines.is_empty() => overruns.push((f.i, f.reply)),
                Ok(Some(sol)) => seed.set.lines.extend(sol.variations(f.i + 1)),
                Err(_) => pending.push((f, stage)),
            }
            pool -= branch.visits;
            seed.set.visits += branch.visits;
        }
        // Every interrupted search consumes its entire allowance. With no
        // completed sibling there is no remaining work to redistribute.
        let settled = pending.len() < count;
        todo = pending;
        if round == level && (!settled || pool == 0) {
            break;
        }
    }
    let mut unfinished: Vec<_> = todo
        .iter()
        .map(|(f, stage)| {
            let ply = f.i + 1;
            let (stage, total_limit) = match stage {
                Stage::Shorten(depth) if ply as u16 + depth < seed.set.plies => {
                    ("Shorten", ply as u16 + depth)
                }
                Stage::Shorten(_) | Stage::Prove => ("Prove", seed.set.plies),
                Stage::Collect => ("Collect", seed.set.plies),
            };
            UnfinishedFork {
                ply,
                reply: f.reply.to_usi(),
                stage,
                total_limit,
            }
        })
        .collect();
    unfinished.extend(seed.check_prefix(policy, budget));
    seed.set.complete = unfinished.is_empty();
    let unresolved = unfinished.len();
    let todo: HashSet<_> = todo.into_iter().map(|(f, _)| f).collect();
    let pending = witnesses
        .into_iter()
        .filter(|(f, line)| todo.contains(f) && !seed.set.lines.contains(line))
        .map(|(_, l)| l)
        .collect();
    Ok(Review {
        attack: None,
        pvs: seed.set,
        pending,
        scan_complete,
        rounds,
        unresolved,
        unfinished,
        shorter: reductions.len(),
        reductions,
        overruns,
    })
}

/// [`review`] and [`judge`] with every reply decided by the exact search,
/// which keeps its table between the replies.
pub fn review_exact(
    root: &Board,
    seed: &str,
    exact: &mut crate::exact::Exact,
    budget: u64,
) -> Result<(Review, Vec<Judged>), String> {
    use crate::exact::Reply;
    let line = Seed::replay(root, seed)?;
    exact.allow(u64::MAX, None);
    let found = exact.variations(root, &line.moves, budget);
    let plies = line.set.plies;
    let mut reductions = vec![];
    let mut judged = vec![];
    let mut longer = vec![];
    for &(i, reply, kind) in &found.replies {
        match kind {
            Reply::Equal => {}
            Reply::Shorter(n) => {
                reductions.push((i + 1, reply.to_usi(), (i + 1) as u16 + n));
            }
            Reply::Futile => judged.push(Judged {
                fork: (i, reply),
                outlasts: Some(false),
                longer: None,
                visits: 0,
            }),
            Reply::Longer => longer.push((i, reply)),
        }
    }
    let spare = budget.saturating_sub(found.nodes).max(budget / 4);
    let excess = exact.excess(root, &line.moves, &longer, spare);
    judged.extend(
        longer
            .iter()
            .zip(excess)
            .map(|(&fork, (longer, visits))| Judged {
                fork,
                outlasts: Some(true),
                longer,
                visits,
            }),
    );
    let unfinished: Vec<_> = found
        .open
        .iter()
        .zip(&found.stages)
        .map(|(&(i, reply), &stage)| UnfinishedFork::exact(i, reply, stage, plies))
        .collect();
    let review = Review {
        pvs: Pvs {
            plies,
            others: &found.others - &found.lines,
            lines: found.lines,
            complete: unfinished.is_empty(),
            visits: found.nodes,
        },
        pending: found.pending,
        attack: Some((found.target, found.open_checks)),
        scan_complete: None,
        rounds: found.rounds,
        unresolved: unfinished.len(),
        unfinished,
        shorter: reductions.len(),
        reductions,
        overruns: judged.iter().map(|j| j.fork).collect(),
    };
    Ok((review, judged))
}

/// Does an overrun from [`review`] really prolong the line? A block does not
/// if the profile skips it at this node. `None` means the budget ran out.
pub fn outlasts(
    root: &Board,
    line: &str,
    fork: Overrun,
    budget: u64,
    policy: Profile,
) -> (Option<bool>, u64) {
    let Ok(seed) = Seed::replay(root, line) else {
        return (None, 0);
    };
    let Some(mut node) = OverrunNode::new(&seed, fork.0, budget, policy) else {
        return (None, 0);
    };
    let verdict = node.outlasts(fork.1);
    (verdict, node.search.visits)
}

/// How a reply that outlasts the line compares with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Longer {
    /// Mate two plies later, and the attacker can always keep a piece in hand
    /// when the defence lasts that long.
    Surplus,
    /// Mate two plies later, but the defender can leave nothing in hand.
    Clean,
    /// A block that the profile skips once two more plies are allowed.
    Futile,
    /// No mate within two extra plies.
    Beyond,
}

#[derive(Debug)]
pub struct Judged {
    pub fork: Overrun,
    /// See [`outlasts`].
    pub outlasts: Option<bool>,
    /// Only for a reply that outlasts the line. `None` if undecided.
    pub longer: Option<Longer>,
    pub visits: u64,
}

/// Judge every overrun of a line within a common budget. Replies at the same
/// node share their bounds.
pub fn judge(
    root: &Board,
    line: &str,
    forks: &[Overrun],
    budget: u64,
    policy: Profile,
) -> Result<Vec<Judged>, String> {
    let seed = Seed::replay(root, line)?;
    let mut nodes = HashMap::new();
    let mut out: Vec<_> = forks
        .iter()
        .map(|&fork| Judged {
            fork,
            outlasts: None,
            longer: None,
            visits: 0,
        })
        .collect();
    let mut left = budget;
    // Later replies fill the shared bounds, so a second try is often cheap.
    for _ in 0..2 {
        let mut todo: Vec<_> = out
            .iter_mut()
            .filter(|j| j.outlasts != Some(false) && j.longer.is_none())
            .collect();
        let count = todo.len();
        for (n, judged) in todo.iter_mut().enumerate() {
            let (i, reply) = judged.fork;
            let Some(node) = nodes
                .entry(i)
                .or_insert_with(|| OverrunNode::new(&seed, i, 0, policy))
            else {
                continue;
            };
            let before = node.search.visits;
            node.search.budget = before + left.div_ceil((count - n) as u64);
            judged.outlasts = judged.outlasts.or_else(|| node.outlasts(reply));
            if judged.outlasts == Some(true) {
                judged.longer = node.longer(reply);
            }
            let used = node.search.visits - before;
            judged.visits += used;
            left -= used;
        }
    }
    Ok(out)
}

// A defender node of the line, with the search rooted there.
struct OverrunNode {
    search: Search,
    board: Board,
    real: Vec<Move>,
    blocks: Vec<Move>,
    line_reply: Move,
    left: u16,
}

impl OverrunNode {
    fn new(seed: &Seed, i: usize, budget: u64, policy: Profile) -> Option<Self> {
        if i >= seed.moves.len() || i.is_multiple_of(2) {
            return None;
        }
        let mut search =
            Search::new(&seed.boards[0], policy, Generator::Staged, budget).with_cache(true);
        search.path.extend_from_slice(&seed.boards[..=i]);
        search.given = search.path.len();
        let board = seed.boards[i].clone();
        let (real, blocks) = search.defenses(&board);
        Some(Self {
            search,
            board,
            real,
            blocks,
            line_reply: seed.moves[i],
            left: seed.set.plies - i as u16,
        })
    }

    fn outlasts(&mut self, reply: Move) -> Option<bool> {
        let block = self.blocks.contains(&reply);
        if reply == self.line_reply || !block && !self.real.contains(&reply) {
            return None;
        }
        let policy = self.search.policy;
        if !block || !policy.is_mid() || (self.real.is_empty() && policy != Profile::MidV3) {
            return Some(true);
        }
        self.skips(reply, self.left).map(|skipped| !skipped)
    }

    fn skips(&mut self, reply: Move, h: u16) -> Option<bool> {
        self.run(|s, node, real, blocks| s.skips(node, real, blocks, reply, h))
    }

    fn longer(&mut self, reply: Move) -> Option<Longer> {
        let h = self.left + 2;
        let child = self.board.apply(reply);
        let known = self.run(|s, _, _, _| {
            Ok(if !s.win(&child, h - 1)? {
                None
            } else if s.spares(&child, h - 1)? {
                Some(Longer::Surplus)
            } else {
                Some(Longer::Clean)
            })
        })?;
        if known.is_some() {
            return known;
        }
        let policy = self.search.policy;
        if self.blocks.contains(&reply)
            && policy.is_mid()
            && (!self.real.is_empty() || policy == Profile::MidV3)
            && self.skips(reply, h)?
        {
            return Some(Longer::Futile);
        }
        Some(Longer::Beyond)
    }

    // An interrupted search leaves its own positions on the path.
    fn run<T>(
        &mut self,
        f: impl FnOnce(&mut Search, &Board, &[Move], &[Move]) -> Step<T>,
    ) -> Option<T> {
        let result = f(&mut self.search, &self.board, &self.real, &self.blocks);
        self.search.path.truncate(self.search.given);
        result.ok()
    }
}

impl Search {
    // Precondition: mate within h. Can the attacker mate sooner than h or
    // keep a piece in hand, whatever the defender does?
    fn spares(&mut self, b: &Board, h: u16) -> Step<bool> {
        if h >= 2 && self.win(b, h - 2)? {
            return Ok(true);
        }
        let attack = b.turn == self.attacker;
        if h == 0 {
            return Ok(b.hand(self.attacker).iter().any(|&n| n > 0));
        }
        self.path.push(b.clone());
        let moves = if attack {
            self.checks(b)
        } else {
            let (mut real, blocks) = self.defenses(b);
            real.extend(blocks);
            real
        };
        let mut result = !attack;
        for m in moves {
            let child = b.apply(m);
            // For the defender this is a block that the profile skips.
            if !self.win(&child, h - 1)? {
                continue;
            }
            if self.spares(&child, h - 1)? == attack {
                result = attack;
                break;
            }
        }
        self.path.pop();
        Ok(result)
    }
}
