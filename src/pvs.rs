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
    pub lines: BTreeSet<Vec<String>>,
    pub complete: bool,
    pub visits: u64,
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

/// Keep a clean seed. Late forks first. Never publish a partial subtree.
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
                seed.set.lines.extend(
                    s.lines
                        .into_iter()
                        .filter(|l| l.surplus == 0)
                        .map(|l| l.moves),
                );
            }
            Outcome::Beyond(_) => overruns.push((f.i, f.reply)),
            Outcome::Interrupted { .. } => {
                seed.set.complete = false;
                break;
            }
            _ => {}
        }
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
}

/// Next outstanding decision on a specific history, not a proven bound.
#[derive(Debug, PartialEq, Eq)]
pub struct UnfinishedFork {
    pub ply: usize,
    pub reply: String,
    pub stage: &'static str,
    pub total_limit: u16,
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
                Ok(Some(sol)) => seed.set.lines.extend(
                    sol.lines
                        .into_iter()
                        .filter(|l| l.surplus == 0)
                        .map(|l| l.moves),
                ),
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
    seed.set.complete = todo.is_empty();
    let unfinished: Vec<_> = todo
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
    let unresolved = unfinished.len();
    let todo: HashSet<_> = todo.into_iter().map(|(f, _)| f).collect();
    let pending = witnesses
        .into_iter()
        .filter(|(f, line)| todo.contains(f) && !seed.set.lines.contains(line))
        .map(|(_, l)| l)
        .collect();
    Ok(Review {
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

/// Does an overrun from [`review`] really prolong the line? A block does not
/// if the profile skips it at this node. `None` means the budget ran out.
pub fn outlasts(
    root: &Board,
    line: &str,
    (i, reply): (usize, Move),
    budget: u64,
    policy: Profile,
) -> (Option<bool>, u64) {
    let Ok(seed) = Seed::replay(root, line) else {
        return (None, 0);
    };
    let mut search = Search::new(root, policy, Generator::Staged, budget).with_cache(true);
    if i >= seed.moves.len() || i % 2 == 0 || seed.moves[i] == reply {
        return (None, 0);
    }
    search.path.extend_from_slice(&seed.boards[..=i]);
    let b = &seed.boards[i];
    let (real, blocks) = search.defenses(b);
    if !real.contains(&reply) && !blocks.contains(&reply) {
        return (None, 0);
    }
    if !policy.is_mid() || (real.is_empty() && policy != Profile::MidV3) || !blocks.contains(&reply)
    {
        return (Some(true), 0);
    }
    let left = seed.set.plies - i as u16;
    let result = search
        .allowance(b, &real, &blocks, left)
        .and_then(|d| match d {
            Some(d) => Ok(search.capture(&b.apply(reply), reply, d)?.is_none()),
            None => Ok(true),
        });
    (result.ok(), search.visits)
}
