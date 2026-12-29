//! Coequal variations of a replayed PV, partitioned by first differing defence.
mod promotion;
pub use promotion::promotion_seeds;
mod rebuild;
pub use rebuild::{spectrum, Comparison, Spectrum, StrategyLines};

use super::{legal_moves, Board, Generator, Move, Outcome, Profile, Search, Solution, Step};
use rust_tsume::mudaai::verify_line_modulo;
use std::collections::{BTreeSet, HashSet};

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

fn preferred_promotion_variant(
    root: &Board,
    seq: &str,
    defense: bool,
) -> Result<Option<Vec<String>>, String> {
    let mut best: Vec<String> = seq.split_whitespace().map(str::to_owned).collect();
    if best.is_empty() || best.len().is_multiple_of(2) {
        return Ok(None);
    }
    let attack = promotion_seeds(root, seq)?;
    let seeds: Vec<Vec<String>> = if defense {
        attack
            .into_iter()
            .chain(promotion::defender_promotion_seeds(root, seq)?)
            .collect()
    } else {
        attack.into_iter().collect()
    };
    for seed in seeds {
        if seed.len() != best.len()
            || !seed
                .iter()
                .zip(&best)
                .all(|(a, b)| a.trim_end_matches('+') == b.trim_end_matches('+'))
        {
            continue;
        }
        if seed
            .iter()
            .zip(&best)
            .find(|(a, b)| a != b)
            .is_some_and(|(a, b)| a.ends_with('+') && !b.ends_with('+'))
        {
            best = seed;
        }
    }
    let current: Vec<String> = seq.split_whitespace().map(str::to_owned).collect();
    Ok((best != current).then_some(best))
}

/// Choose a promotion variant of a clean representative when it is preferred
/// by the same capture/promotion tie-break used for presentation: scanning
/// attacker plies from the start, a promotion beats a non-promotion. Seeds
/// that alter anything other than promotion flags are ignored.
pub fn preferred_promotion_seed(root: &Board, seq: &str) -> Result<Option<Vec<String>>, String> {
    preferred_promotion_variant(root, seq, false)
}

/// Add the promotion-first form of each enumerated line when a promotion
/// variant rejoins the same proof. The original form is kept because some
/// official solutions use non-promotion and both forms are valid mates.
fn prefer_promotion_lines(root: &Board, lines: &mut BTreeSet<Vec<String>>) {
    let current: Vec<Vec<String>> = lines.iter().cloned().collect();
    for line in current {
        let seq = line.join(" ");
        if let Ok(Some(better)) = preferred_promotion_variant(root, &seq, true) {
            lines.insert(better);
        }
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
    let mut seed = Seed::replay(root, seed)?;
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
            Outcome::Interrupted { .. } => {
                seed.set.complete = false;
                break;
            }
            _ => {}
        }
    }
    prefer_promotion_lines(root, &mut seed.set.lines);
    Ok(seed.set)
}

/// The strict strategy can contain longer-than-necessary responses. Keep
/// those witnesses separate until their forks have been searched exactly.
pub struct Review {
    pub pvs: Pvs,
    pub pending: BTreeSet<Vec<String>>,
    pub scan_complete: Option<bool>,
    pub rounds: u8,
    pub unresolved: usize,
    pub shorter: usize,
    /// (defence ply, reply, proven total upper bound including the prefix).
    pub reductions: Vec<(usize, String, u16)>,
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
            if policy == Profile::MidV1 && representative == &seed.moves {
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
        // Clean same-length paths already verified in the proof DAG are
        // legitimate coequal variations. Keep those whose first difference
        // from the representative is a defender reply; later searches only
        // need to cover forks the DAG did not already settle.
        for line in &scan.lines {
            if line.len() == seed.moves.len()
                && line
                    .iter()
                    .zip(&seed.moves)
                    .position(|(x, y)| x != y)
                    .is_some_and(|i| i % 2 == 1)
            {
                seed.set
                    .lines
                    .insert(line.iter().map(Move::to_usi).collect());
            }
        }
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
    let mut rounds = 0;
    for round in 1..=level {
        if todo.is_empty() || seed.set.visits == budget {
            break;
        }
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
            match branch.at_target(&b, prefix, seed.set.plies, &mut stage) {
                Ok(None) => {
                    let Stage::Shorten(depth) = stage else {
                        unreachable!()
                    };
                    reductions.push((f.i + 1, f.reply.to_usi(), (f.i + 1) as u16 + depth));
                }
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
        todo = pending;
    }
    seed.set.complete = todo.is_empty();
    let unresolved = todo.len();
    let todo: HashSet<_> = todo.into_iter().map(|(f, _)| f).collect();
    let pending = witnesses
        .into_iter()
        .filter(|(f, _)| todo.contains(f))
        .map(|(_, l)| l)
        .collect();
    prefer_promotion_lines(root, &mut seed.set.lines);
    Ok(Review {
        pvs: seed.set,
        pending,
        scan_complete,
        rounds,
        unresolved,
        shorter: reductions.len(),
        reductions,
    })
}
