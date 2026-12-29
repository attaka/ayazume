//! Rebuild the displayed PV from clean paths in a verified strict strategy.
//! A shortening probe never changes the proof or certifies a nominal fork.
use crate::{compose, Board, Move};
use rust_tsume::{
    control::Control,
    mudaai::verify_line_modulo_controlled,
    proof::{ProofDag, ProofDagNode, ProofId},
    shortest::{BoundedStrictProver, StrictBoundedVerdict},
};

struct Sweep<'a> {
    target: usize,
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
    ) -> Result<(), ()> {
        self.ctl.step().map_err(|_| ())?;
        let i = line.len();
        let b = path.last().unwrap();
        let root = &path[0];
        if i == self.target {
            if b.hand(root.turn).iter().all(|&n| n == 0)
                && verify_line_modulo_controlled(root, line, root.turn, &mut self.ctl)
                    .map_err(|_| ())?
            {
                self.lines.push(line.clone());
            }
            return Ok(());
        }
        let edges = match self.dag.nodes.get(id.0 as usize).ok_or(())? {
            ProofDagNode::Mated => return Ok(()),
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
                continue;
            }
            path.push(child);
            line.push(m);
            self.visit(next, path, line)?;
            line.pop();
            path.pop();
        }
        Ok(())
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
    pub(super) root: Board,
    pub(super) lines: Vec<Vec<Move>>,
    pub(super) complete: bool,
    pub visits: u64,
    pub probes: usize,
    pub comparisons: Vec<Comparison>,
}

impl StrategyLines {
    pub fn scan(root: &Board, dag: &ProofDag, target: usize, budget: u64) -> Self {
        let cap = budget / 8;
        let mut sweep = Sweep {
            target,
            dag,
            ctl: Control::new(None, None, Some(cap)),
            lines: vec![],
        };
        let complete = (1..=127).contains(&target)
            && sweep
                .visit(dag.root, &mut vec![root.clone()], &mut vec![])
                .is_ok();
        Self {
            root: root.clone(),
            lines: sweep.lines,
            complete,
            visits: sweep.ctl.nodes_used().min(cap),
            probes: 0,
            comparisons: vec![],
        }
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
