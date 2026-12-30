//! Rebuild the displayed PV from clean paths in a verified strict strategy.
//! A shortening probe never changes the proof or certifies a nominal fork.
use crate::{compose, Board, Move, Profile};
use rust_tsume::{
    control::Control,
    mudaai::verify_line_modulo_controlled,
    proof::{ProofDag, ProofDagNode, ProofId},
    shortest::{BoundedStrictProver, StrictBoundedVerdict},
};

struct Sweep<'a> {
    target: usize,
    dead: Option<std::collections::HashMap<(ProofId, usize, u64), Board>>,
    dag: &'a ProofDag,
    ctl: Control<'static>,
    lines: Vec<Vec<Move>>,
}

impl Sweep<'_> {
    // Covering DAGs can share nodes between different hand configurations.
    // Traverse actual paths, not just ProofIds. Recheck legality at the leaf.
    fn visit(
        &mut self,
        id: ProofId,
        path: &mut Vec<Board>,
        line: &mut Vec<Move>,
    ) -> Result<bool, ()> {
        self.ctl.step().map_err(|_| ())?;
        let i = line.len();
        let b = path.last().unwrap();
        let root = &path[0];
        // Only the all-length scan memoizes empty subtrees. Check the full
        // board, including hands, and never cache a history-dependent cut.
        let key = (id, i, b.key());
        if self.dead.as_ref().and_then(|cache| cache.get(&key)) == Some(b) {
            return Ok(true);
        }
        let before = self.lines.len();
        let mut independent = true;
        if i == self.target || (self.dead.is_some() && i % 2 == 1) {
            if b.hand(root.turn).iter().all(|&n| n == 0)
                && verify_line_modulo_controlled(root, line, root.turn, &mut self.ctl)
                    .map_err(|_| ())?
            {
                self.lines.push(line.clone());
            }
            if i == self.target {
                return Ok(true);
            }
        }
        let edges = match self.dag.nodes.get(id.0 as usize).ok_or(())? {
            ProofDagNode::Mated => return Ok(true),
            ProofDagNode::Attack { mv, child } => {
                vec![(*mv, *child)]
            }
            ProofDagNode::Defend { replies } => replies.clone(),
        };
        for (m, next) in edges {
            let q = path.last().unwrap();
            let Some(child) = q.try_apply(m) else {
                continue;
            };
            if path.contains(&child) {
                independent = false;
                continue;
            }
            path.push(child);
            line.push(m);
            independent &= self.visit(next, path, line)?;
            line.pop();
            path.pop();
        }
        if independent && self.lines.len() == before {
            if let Some(cache) = &mut self.dead {
                if cache.len() < 65536 {
                    cache.insert(key, path.last().unwrap().clone());
                }
            }
        }
        Ok(independent)
    }
}

/// Replayed, clean paths from one strict strategy, grouped independently
/// of the representative. They are not necessarily optimal nominal lines.
pub struct Spectrum {
    pub lines: std::collections::BTreeMap<usize, Vec<Vec<Move>>>,
    pub visits: u64,
    pub complete: bool,
}

pub fn spectrum(root: &Board, dag: &ProofDag, budget: u64) -> Spectrum {
    let mut sweep = Sweep {
        target: 127,
        dead: Some(Default::default()),
        dag,
        ctl: Control::new(None, None, Some(budget)),
        lines: vec![],
    };
    let complete = budget > 0
        && sweep
            .visit(dag.root, &mut vec![root.clone()], &mut vec![])
            .is_ok();
    let mut lines = std::collections::BTreeMap::new();
    for line in sweep.lines {
        lines.entry(line.len()).or_insert_with(Vec::new).push(line);
    }
    Spectrum {
        lines,
        visits: sweep.ctl.nodes_used().min(budget),
        complete,
    }
}

/// Result of the last strict shortening probe for a given reply.
pub struct Comparison {
    pub ply: usize,
    pub reply: Move,
    pub limit: usize,
    pub verdict: StrictBoundedVerdict,
}

/// Lines from the already verified strategy. Rebuilding changes the
/// presentation only, never the strategy or its strict upper bound.
pub struct StrategyLines {
    pub(super) policy: Profile,
    pub(super) root: Board,
    pub(super) lines: Vec<Vec<Move>>,
    pub(super) complete: bool,
    pub visits: u64,
    pub probes: usize,
    pub comparisons: Vec<Comparison>,
    pub(super) solved: Option<(Vec<Move>, std::collections::BTreeSet<Vec<String>>)>,
}

impl StrategyLines {
    pub fn scan(root: &Board, dag: &ProofDag, target: usize, budget: u64) -> Self {
        let cap = budget / 8;
        let mut sweep = Sweep {
            dead: None,
            target,
            dag,
            ctl: Control::new(None, None, Some(cap)),
            lines: vec![],
        };
        let complete = (1..=crate::pvs::MAX_PLIES).contains(&target)
            && sweep
                .visit(dag.root, &mut vec![root.clone()], &mut vec![])
                .is_ok();
        Self {
            policy: Profile::MidV1,
            root: root.clone(),
            lines: sweep.lines,
            complete,
            visits: sweep.ctl.nodes_used().min(cap),
            probes: 0,
            comparisons: vec![],
            solved: None,
        }
    }

    /// Mid-block rule for nominal searches. The default is MidV1.
    pub fn with_policy(mut self, policy: Profile) -> Self {
        self.policy = policy;
        self
    }

    /// Revisit tied defences on the longest clean paths. Test whether
    /// the attacker can save a pair of moves with a different check.
    /// Fresh-position strict probes are *ordering hints* only: they
    /// neither see the prefix history nor disprove a shorter nominal mate.
    pub fn rebuild(
        &mut self,
        proposal: &mut compose::Proposal,
        level: u8,
        budget: u64,
        check: u64,
    ) -> bool {
        if !self.complete
            || self.lines.is_empty()
            || self.lines[0].len() != proposal.line.len()
            || level == 0
            || level > 50
            || (proposal.surplus == 0 && !self.lines.contains(&proposal.line))
        {
            return false;
        }
        let cap = (budget / 2).saturating_sub(self.visits);
        if cap == 0 {
            return false;
        }
        let mut ctl = Control::new(None, None, Some(cap));
        let replacement = self
            .representative(proposal, level, &mut ctl)
            .and_then(|line| compose::propose(&self.root, &line, &mut ctl, check));
        self.visits += ctl.nodes_used().min(cap);
        let Some(p) = replacement else {
            return false;
        };
        if p.surplus != 0 || p.line.len() != proposal.line.len() || p.line == proposal.line {
            return false;
        }
        *proposal = p;
        true
    }

    fn representative(
        &mut self,
        original: &compose::Proposal,
        level: u8,
        ctl: &mut Control,
    ) -> Option<Vec<Move>> {
        use StrictBoundedVerdict::{DisprovenWithin, Unknown};
        let mut active: Vec<_> = self.lines.iter().collect();
        if active.len() == 1 {
            return (active[0] != &original.line).then(|| active[0].clone());
        }
        let mut prover = None;
        let mut board = self.root.clone();
        let len = original.line.len();
        for i in (1..len).step_by(2) {
            let attack = *active.first()?.get(i - 1)?;
            // A strategy supplies a single attack for this exact history.
            if active.iter().any(|l| l[i - 1] != attack) {
                return None;
            }
            board = board.apply(attack);
            let mut replies = vec![];
            for l in &active {
                if !replies.iter().any(|&(m, _)| m == l[i]) {
                    replies.push((l[i], Unknown));
                }
            }
            let remaining = len - i - 1;
            if replies.len() > 1 && remaining >= 3 {
                let solver = prover.get_or_insert_with(|| BoundedStrictProver::new(1 << 15));
                let mut limit = 16_384u64;
                for _ in 0..level {
                    for (m, verdict) in &mut replies {
                        if *verdict != Unknown {
                            continue;
                        }
                        if ctl.remaining_budget() == Some(0) {
                            break;
                        }
                        let mut local = ctl.sub_budget(limit);
                        *verdict = solver
                            .prove_within(
                                &board.apply(*m),
                                self.root.turn,
                                remaining - 2,
                                &mut local,
                            )
                            .0;
                        ctl.charge_nodes(local.nodes_used().min(limit));
                        self.probes += 1;
                    }
                    if ctl.remaining_budget() == Some(0)
                        || replies.iter().all(|(_, v)| *v != Unknown)
                    {
                        break;
                    }
                    limit = limit.saturating_mul(4);
                }
                self.comparisons
                    .extend(replies.iter().map(|&(reply, verdict)| Comparison {
                        ply: i + 1,
                        reply,
                        limit: remaining - 2,
                        verdict,
                    }));
                // Unresolved alternatives should never lose just because a
                // sibling happened to get a larger slice of the budget.
                if !replies.iter().any(|(_, v)| *v == DisprovenWithin)
                    || replies.iter().any(|(_, v)| *v == Unknown)
                {
                    return None;
                }
                replies.retain(|(_, v)| *v == DisprovenWithin);
            }
            // Like shtsume, break presentation ties by captures and
            // promotions. No move is removed from actual PV enumeration.
            let chosen = replies
                .iter()
                .max_by_key(|(m, _)| {
                    (
                        level >= 3
                            && replies
                                .iter()
                                .all(|(r, _)| r.from == board.king_sq(board.turn))
                            && remaining >= 3
                            && active.iter().filter(|l| l[i] == *m).take(2).count() > 1,
                        board.squares[m.to as usize].is_some(),
                        m.promote,
                        *m == original.line[i],
                        std::cmp::Reverse(m.to_usi()),
                    )
                })?
                .0;
            active.retain(|l| l[i] == chosen);
            if active.len() == 1 {
                break;
            }
            board = board.apply(chosen);
        }
        let line = active.first()?;
        (*line != &original.line).then(|| (*line).clone())
    }
}

impl StrategyLines {
    // The strict proof can outlive the displayed mate (futile blocks).
    // Reopen the target before partitioning PVs by first differing defence.
    pub fn reconsider(
        &mut self,
        dag: &ProofDag,
        upper: usize,
        proposal: &mut compose::Proposal,
        budget: u64,
        check: u64,
    ) -> Option<&'static str> {
        use crate::{Generator, Outcome, Search};
        let n = proposal.line.len();
        if !self.complete || !(3..=125).contains(&n) || proposal.surplus != 0 {
            return None;
        }
        let room = (budget / 2).saturating_sub(self.visits);
        if room < 64 {
            return None;
        }
        let mut ctl = Control::new(None, None, Some(room));
        let mut replacement = None;
        // A promotion followed by capture can rejoin immediately. Only
        // adopt an actual proof path with identical remaining moves.
        for l in &self.lines {
            if l.len() != n {
                continue;
            }
            if let Some(i) = l.iter().zip(&proposal.line).position(|(a, b)| a != b) {
                let mut promoted = proposal.line[i];
                promoted.promote = true;
                if i % 2 == 0
                    && i + 1 < n
                    && l[i] == promoted
                    && l[i + 1].to == promoted.to
                    && l[i + 1..] == proposal.line[i + 1..]
                {
                    replacement = Some((l.clone(), "PromotionRejoin"));
                    break;
                }
            }
        }
        let shorter = self.comparisons.last().is_some_and(|last| {
            self.comparisons
                .iter()
                .filter(|c| c.ply == last.ply)
                .all(|c| matches!(c.verdict, StrictBoundedVerdict::Proven { .. }))
        });
        // A late tie says nothing about earlier single-reply choices in
        // the strict strategy. Recheck the first move in that case too.
        let late = self.comparisons.first().is_some_and(|c| c.ply > 2);
        if replacement.is_none() && (shorter || late) {
            // Prefer a completed nominal minimax result after the actual
            // first check. A subtotal from an interrupted collect is unusable.
            let cap = room / 2;
            let search =
                Search::new(&self.root, self.policy, Generator::Staged, cap).with_cache(true);
            if let Ok((result, visits, _)) =
                search.after(&self.root, &proposal.line[0].to_usi(), n as u16)
            {
                ctl.charge_nodes(visits);
                if let Outcome::Found(s) = result {
                    if let Some(l) = s
                        .lines
                        .iter()
                        .find(|l| l.surplus == 0 && s.length as usize != n)
                    {
                        replacement = Some((
                            l.moves.iter().map(|m| Move::from_usi(m).unwrap()).collect(),
                            "AfterCheck",
                        ));
                    }
                } else if shorter && matches!(result, Outcome::Interrupted { .. }) {
                    // A separate clean branch outside the group just
                    // shortened is a presentation candidate, not a proof
                    // of the optimal length under this profile.
                    let pivot = self.comparisons.last().unwrap().ply - 1;
                    let mut sweep = Sweep {
                        dead: None,
                        target: n - 2,
                        dag,
                        ctl: ctl.sub_budget(room / 4),
                        lines: vec![],
                    };
                    let done = sweep
                        .visit(dag.root, &mut vec![self.root.clone()], &mut vec![])
                        .is_ok();
                    ctl.charge_nodes(sweep.ctl.nodes_used().min(room / 4));
                    if done {
                        replacement = sweep
                            .lines
                            .into_iter()
                            .find(|line| {
                                line.iter()
                                    .zip(&proposal.line)
                                    .position(|(a, b)| a != b)
                                    .is_some_and(|i| {
                                        i % 2 == 1
                                            && i <= pivot
                                            && !self.lines.iter().any(|l| l[..=i] == line[..=i])
                                    })
                            })
                            .map(|l| (l, "AlternateBranch"));
                    }
                }
            }
        }
        if replacement.is_none() && !shorter && n < upper {
            let mut sweep = Sweep {
                dead: None,
                target: n + 2,
                dag,
                ctl: ctl.sub_budget(room / 4),
                lines: vec![],
            };
            let done = sweep
                .visit(dag.root, &mut vec![self.root.clone()], &mut vec![])
                .is_ok();
            ctl.charge_nodes(sweep.ctl.nodes_used().min(room / 4));
            if done {
                // A longer witness alone is insufficient. Require the
                // previous horizon to fail on this very history.
                sweep.lines.sort_by_key(|l| {
                    std::cmp::Reverse(
                        l.iter()
                            .zip(&proposal.line)
                            .take_while(|(a, b)| a == b)
                            .count(),
                    )
                });
                let mut tried = std::collections::HashSet::new();
                for l in sweep.lines {
                    let Some(i) = l.iter().zip(&proposal.line).position(|(a, b)| a != b) else {
                        continue;
                    };
                    if i % 2 == 0 || !tried.insert((i, l[i])) {
                        continue;
                    }
                    let cap = ctl.remaining_budget().unwrap_or(0).saturating_sub(1024);
                    if cap == 0 {
                        break;
                    }
                    let mut search = Search::new(&self.root, self.policy, Generator::Staged, cap)
                        .with_cache(true);
                    let seq = l[..=i]
                        .iter()
                        .map(Move::to_usi)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let Ok((b, _)) = search.play_prefix(&self.root, &seq, n as u16) else {
                        continue;
                    };
                    let h = (n - i - 1) as u16;
                    // The next clean line is only a candidate. Its old
                    // bound must be disproved, even if the new upper
                    // bound has not been proved by nominal minimax.
                    let holds = matches!(search.win(&b, h), Ok(false));
                    let parent = search.path.last().unwrap();
                    let block = parent.squares[l[i].to as usize].is_none()
                        && l[i].from != parent.king_sq(parent.turn);
                    // Test the parent with all siblings, including the
                    // zero-cost recapture rule. Testing the reply alone
                    // would count a futile interposition as two plies.
                    let extends = if holds && block {
                        let parent = search.path.pop().unwrap();
                        matches!(search.win(&parent, h + 1), Ok(false))
                    } else {
                        holds
                    };
                    ctl.charge_nodes(search.visits);
                    if extends {
                        replacement = Some((l, "OldBoundExceeded"));
                        break;
                    }
                }
            }
        }
        // Different destinations of the same moving defence may both
        // be optimal but only one may leave the attacking hand empty.
        // A strict witness may also spend two extra plies on that piece.
        if replacement.is_none()
            && n == upper
            && n >= 5
            && self.comparisons.is_empty()
            && proposal.line[1].from.is_some()
            && proposal.line[1].to == proposal.line[2].to
        {
            let mut sweep = Sweep {
                dead: None,
                target: n - 2,
                dag,
                ctl: ctl.sub_budget(room / 8),
                lines: vec![],
            };
            let done = sweep
                .visit(dag.root, &mut vec![self.root.clone()], &mut vec![])
                .is_ok();
            ctl.charge_nodes(sweep.ctl.nodes_used().min(room / 8));
            if done {
                let original = proposal.line[1];
                let mut alternatives = Vec::new();
                for line in sweep.lines {
                    if line[0] == proposal.line[0]
                        && line[1].from == original.from
                        && line[1].to != original.to
                        && !alternatives.contains(&line[1])
                    {
                        alternatives.push(line[1]);
                    }
                }
                if !alternatives.is_empty() {
                    let mut solve = |reply: Move| {
                        let cap = ctl.remaining_budget()?.saturating_sub(1024).min(room / 2);
                        let prefix = format!("{} {}", proposal.line[0].to_usi(), reply.to_usi());
                        let (result, used, _) =
                            Search::new(&self.root, self.policy, Generator::Staged, cap)
                                .with_cache(true)
                                .after(&self.root, &prefix, (n - 2) as u16)
                                .ok()?;
                        ctl.charge_nodes(used);
                        match result {
                            Outcome::Found(s) => Some(s),
                            _ => None,
                        }
                    };
                    if let Some(first) =
                        solve(original).filter(|s| s.lines.iter().all(|l| l.surplus != 0))
                    {
                        for reply in alternatives {
                            if let Some(other) = solve(reply).filter(|s| s.length == first.length) {
                                if let Some(l) = other.lines.iter().find(|l| l.surplus == 0) {
                                    replacement = Some((
                                        l.moves
                                            .iter()
                                            .map(|m| Move::from_usi(m).unwrap())
                                            .collect(),
                                        "CleanDefence",
                                    ));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        let result = replacement.and_then(|(l, reason)| {
            let p = compose::propose(&self.root, &l, &mut ctl, check)?;
            if p.line != l || p.surplus != 0 || p.line == proposal.line {
                return None;
            }
            *proposal = p;
            Some(reason)
        });
        self.visits += ctl.nodes_used().min(room);
        result
    }
}

// At earlier defences the strategy must already cover every sibling
// within the proposed bound. Count literal plies, including all blocks.
fn fits(dag: &ProofDag, id: ProofId, left: usize, ctl: &mut Control) -> bool {
    if ctl.step().is_err() {
        return false;
    }
    match dag.nodes.get(id.0 as usize) {
        Some(ProofDagNode::Mated) => true,
        Some(ProofDagNode::Attack { child, .. }) if left > 0 => fits(dag, *child, left - 1, ctl),
        Some(ProofDagNode::Defend { replies }) if left > 0 => replies
            .iter()
            .all(|(_, child)| fits(dag, *child, left - 1, ctl)),
        _ => false,
    }
}

impl StrategyLines {
    /// Re-solve a late defence with its actual history. A shorter path
    /// alone does not show that the incumbent defence can be shortened.
    pub fn shorten_tail(
        &mut self,
        dag: &ProofDag,
        proposal: &mut compose::Proposal,
        budget: u64,
        check: u64,
    ) -> Option<usize> {
        let n = proposal.line.len();
        if !self.complete || proposal.surplus != 0 || !(5..=crate::pvs::MAX_PLIES).contains(&n) {
            return None;
        }
        let cap = (budget / 2).saturating_sub(self.visits);
        if cap < 4096 {
            return None;
        }
        let mut ctl = Control::new(None, None, Some(cap));
        let result = self.shorter_fork(dag, proposal, &mut ctl, check);
        self.visits += ctl.nodes_used().min(cap);
        result
    }

    fn shorter_fork(
        &mut self,
        dag: &ProofDag,
        proposal: &mut compose::Proposal,
        ctl: &mut Control<'static>,
        check: u64,
    ) -> Option<usize> {
        use crate::{Generator, Outcome, Search};
        let line = &proposal.line;
        let target = line.len() - 2;
        let scan_cap = ctl.remaining_budget()? / 5;
        let mut sweep = Sweep {
            target,
            dead: None,
            dag,
            ctl: ctl.sub_budget(scan_cap),
            lines: vec![],
        };
        let done = sweep.visit(dag.root, &mut vec![self.root.clone()], &mut vec![]);
        ctl.charge_nodes(sweep.ctl.nodes_used().min(scan_cap));
        done.ok()?;
        let pivot = sweep
            .lines
            .iter()
            .filter_map(|l| l.iter().zip(line).position(|(a, b)| a != b))
            .filter(|&i| i % 2 == 1 && line.len() - i <= 12)
            .min()?;
        let mut id = dag.root;
        for (i, m) in line[..pivot].iter().enumerate() {
            ctl.step().ok()?;
            id = match dag.nodes.get(id.0 as usize)? {
                ProofDagNode::Attack { mv, child } if mv == m => *child,
                ProofDagNode::Defend { replies } => {
                    for &(reply, child) in replies {
                        if reply != *m && !fits(dag, child, target - i - 1, ctl) {
                            return None;
                        }
                    }
                    replies.iter().find(|(reply, _)| reply == m)?.1
                }
                _ => return None,
            };
        }
        let prefix = line[..pivot]
            .iter()
            .map(Move::to_usi)
            .collect::<Vec<_>>()
            .join(" ");
        let search = Search::new(
            &self.root,
            self.policy,
            Generator::Staged,
            ctl.remaining_budget()?.checked_sub(1024)?,
        )
        .with_cache(true);
        let (outcome, visits, _) = search.after(&self.root, &prefix, target as u16).ok()?;
        ctl.charge_nodes(visits);
        let Outcome::Found(solution) = outcome else {
            return None;
        };
        if solution.length as usize != target {
            return None;
        }
        let clean: std::collections::BTreeSet<_> = solution
            .lines
            .into_iter()
            .filter(|l| l.surplus == 0)
            .map(|l| l.moves)
            .collect();
        let witness = sweep.lines.iter().find(|l| {
            l[..pivot] == line[..pivot]
                && clean.contains(&l.iter().map(Move::to_usi).collect::<Vec<_>>())
        })?;
        let p = compose::propose(&self.root, witness, ctl, check)?;
        if p.surplus != 0 || p.line != *witness {
            return None;
        }
        self.solved = Some((p.line.clone(), clean));
        self.lines = sweep.lines;
        *proposal = p;
        Some(pivot)
    }
}
