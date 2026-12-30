//! Operational composition search; a displayed line never replaces the strict proof.
use rust_tsume::{
    board::{Board, Move},
    control::{Control, StopReason},
    dfpn::{DfpnResult, DfpnSolver, SolveMode},
    mudaai::{filter_and_truncate_pv_controlled, verify_line_modulo_controlled},
    proof::{verify_proof_dag_covering, ProofDag},
    sakui::{verify_sakui_with_budget, SakuiReport},
    shortest::{BoundedShortestOutcome, BoundedStrictProver},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub struct Proposal {
    pub line: Vec<Move>,
    pub surplus: u16,
    pub check: Option<SakuiReport>,
}
pub struct Mate {
    pub upper: usize,
    pub strategy: Arc<ProofDag>,
    pub proposal: Option<Proposal>,
}

/// Machine-readable account of where representative extraction stopped.
/// Fields only report facts observed at each stage; a condition that cannot
/// be told apart from the available data is left as `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnosis {
    pub stage: &'static str,
    pub reason: &'static str,
    pub search: &'static str,
    pub work: u64,
    pub entries: usize,
    pub tt_hits: u64,
    pub tt_misses: u64,
    pub tt_replacements: u64,
    pub search_ms: u128,
    pub elapsed_ms: u128,
    pub proof: &'static str,
    pub verify: &'static str,
    pub replay: &'static str,
}

impl Diagnosis {
    fn new(stage: &'static str, reason: &'static str) -> Self {
        Diagnosis {
            stage,
            reason,
            search: "Skipped",
            work: 0,
            entries: 0,
            tt_hits: 0,
            tt_misses: 0,
            tt_replacements: 0,
            search_ms: 0,
            elapsed_ms: 0,
            proof: "Absent",
            verify: "Skipped",
            replay: "Skipped",
        }
    }
}

fn stop_name(reason: StopReason) -> &'static str {
    match reason {
        StopReason::NodeBudget => "NodeBudget",
        StopReason::MemoryBudget => "MemoryBudget",
        StopReason::Deadline => "Deadline",
        StopReason::Cancelled => "Cancelled",
    }
}

enum ProposeFailure {
    Stop(&'static str, StopReason),
    Rejected(&'static str),
    Replay,
}

fn propose_inner(
    root: &Board,
    raw: &[Move],
    ctl: &mut Control,
    alternatives: u64,
) -> Result<Proposal, ProposeFailure> {
    let (line, _, _) = filter_and_truncate_pv_controlled(root, raw, ctl)
        .map_err(|e| ProposeFailure::Stop("Filter", e))?;
    match verify_line_modulo_controlled(root, &line, root.turn, ctl) {
        Ok(true) => {}
        Ok(false) => return Err(ProposeFailure::Rejected("Verify")),
        Err(e) => return Err(ProposeFailure::Stop("Verify", e)),
    }
    let mut path = vec![root.clone()];
    for &m in &line {
        let Some(last) = path.last() else {
            return Err(ProposeFailure::Replay);
        };
        let Some(child) = last.try_apply(m) else {
            return Err(ProposeFailure::Replay);
        };
        if path.contains(&child) {
            return Err(ProposeFailure::Replay);
        }
        path.push(child);
    }
    let Some(end) = path.last() else {
        return Err(ProposeFailure::Replay);
    };
    let surplus = end.hand(root.turn).iter().map(|&n| n as u16).sum();
    let check = (alternatives > 0).then(|| verify_sakui_with_budget(root, &line, alternatives));
    Ok(Proposal {
        line,
        surplus,
        check,
    })
}

pub fn propose(
    root: &Board,
    raw: &[Move],
    ctl: &mut Control,
    alternatives: u64,
) -> Option<Proposal> {
    propose_inner(root, raw, ctl, alternatives).ok()
}

// The strict proof can contain clean modulo paths shorter than the solver's
// strict PV. Use a bounded scan of the verified strategy and only adopt a
// shorter line when an independent same-length review completes within a
// bounded budget. Incomplete scans or reviews keep the existing proposal.
fn shorten_clean(
    root: &Board,
    strategy: &ProofDag,
    proposal: &mut Proposal,
    budget: u64,
    ms: u32,
    alternatives: u64,
) -> bool {
    if proposal.line.len() <= 1 || budget < 4096 {
        return false;
    }
    let scan_budget = budget / 8;
    if scan_budget < 1024 {
        return false;
    }
    let paths = crate::pvs::spectrum(root, strategy, scan_budget);
    if !paths.complete {
        return false;
    }
    // Longest first: a shorter length often ignores a longer defence.
    let Some((&target, lines)) = paths
        .lines
        .iter()
        .rev()
        .find(|(&len, _)| len < proposal.line.len())
    else {
        return false;
    };
    if target == 0 || target % 2 == 0 {
        return false;
    }
    let mut candidates: Vec<&Vec<Move>> = lines.iter().collect();
    candidates.sort_by_key(|line| {
        line.iter()
            .zip(&proposal.line)
            .position(|(a, b)| a != b)
            .unwrap_or(line.len())
    });
    let mut remaining = budget / 2;
    let trial = (budget / 4).max(1024);
    let mut seen: std::collections::HashSet<Vec<Move>> = std::collections::HashSet::new();
    for line in candidates {
        if remaining < 1024 {
            break;
        }
        let key: Vec<Move> = line.iter().take(2).copied().collect();
        if !seen.insert(key) {
            continue;
        }
        let seq = line.iter().map(Move::to_usi).collect::<Vec<_>>().join(" ");
        let cap = remaining.min(trial);
        let Ok(review) = crate::pvs::review(root, &seq, None, cap, crate::Profile::MidV2, 3) else {
            remaining = remaining.saturating_sub(cap);
            continue;
        };
        remaining = remaining.saturating_sub(review.pvs.visits.min(cap));
        if !review.pvs.complete || review.unresolved != 0 {
            continue;
        }
        // A complete review can still contain a reply that lasts longer.
        // Adopt the line only if every such reply is a futile block.
        let refuted = review.overruns.iter().any(|&fork| {
            let cap = remaining.min(trial);
            let (longer, used) = crate::pvs::outlasts(root, &seq, fork, cap, crate::Profile::MidV2);
            remaining = remaining.saturating_sub(used);
            longer != Some(false)
        });
        if refuted {
            continue;
        }
        let mut ctl = Control::new(
            None,
            Some(Instant::now() + Duration::from_millis(ms.into())),
            Some(budget),
        );
        if let Some(p) = propose(root, line, &mut ctl, alternatives) {
            if p.surplus == 0 && p.line.len() == target && p.line.len() < proposal.line.len() {
                *proposal = p;
                return true;
            }
        }
    }
    false
}

struct BoundedDeepening {
    improved: Option<(usize, Arc<ProofDag>, Vec<Move>)>,
    visits: u64,
}

/// Cap the extra bounded-deepening phase relative to the requested budget.
/// Proof-first already holds a certified strategy; this phase may only spend a
/// bounded slice of the remaining time/nodes looking for a strictly shorter
/// one, so a hard work cannot burn the whole deadline on an unreachable bound.
fn bounded_deepening_cap_ms(ms: u32) -> u64 {
    (u64::from(ms) / 3).clamp(100, 4_000).min(u64::from(ms))
}

/// Shortest-first bounded iterative deepening over the strict-mate space.
/// The returned proof has already passed the prover's strict verification;
/// callers must still verify it independently before adopting it.
fn bounded_deepening_shortest(
    root: &Board,
    max_plies: usize,
    ctl: &mut Control,
) -> BoundedDeepening {
    if max_plies <= 1 {
        return BoundedDeepening {
            improved: None,
            visits: 0,
        };
    }
    let mut prover = BoundedStrictProver::new(1 << 15);
    match prover.prove_shortest_within(root, root.turn, max_plies, ctl) {
        BoundedShortestOutcome::Proven {
            strict_plies,
            pv,
            proof_dag,
            stats,
        } => BoundedDeepening {
            improved: (strict_plies < max_plies).then_some((strict_plies, proof_dag, pv)),
            visits: stats.bounded_visits,
        },
        BoundedShortestOutcome::Incomplete { stats, .. } => BoundedDeepening {
            improved: None,
            visits: stats.bounded_visits,
        },
    }
}

pub fn derive(root: &Board, nodes: u64, staged: bool, ms: u32, alternatives: u64) -> Option<Mate> {
    derive_diagnosed(root, nodes, staged, ms, alternatives).0
}

pub fn derive_diagnosed(
    root: &Board,
    budget: u64,
    staged: bool,
    ms: u32,
    alternatives: u64,
) -> (Option<Mate>, Diagnosis) {
    derive_diagnosed_inner(
        root,
        budget,
        staged,
        ms,
        alternatives,
        false,
        SolveMode::Full,
    )
}

/// Time-budgeted variant of [`derive_diagnosed`]. The main search is bounded
/// only by `ms`; verification, representative extraction and the caller's
/// fallback keep the original `budget`.
pub fn derive_diagnosed_auto(
    root: &Board,
    budget: u64,
    staged: bool,
    ms: u32,
    alternatives: u64,
) -> (Option<Mate>, Diagnosis) {
    derive_diagnosed_inner(
        root,
        budget,
        staged,
        ms,
        alternatives,
        true,
        SolveMode::Full,
    )
}

/// Stop after the verified strategy and its witness, before optional PV refinement.
pub fn derive_proof_first(
    root: &Board,
    budget: u64,
    staged: bool,
    ms: u32,
    alternatives: u64,
    auto_nodes: bool,
) -> (Option<Mate>, Diagnosis) {
    derive_diagnosed_inner(
        root,
        budget,
        staged,
        ms,
        alternatives,
        auto_nodes,
        SolveMode::ProofDagOnly,
    )
}

fn derive_diagnosed_inner(
    root: &Board,
    budget: u64,
    staged: bool,
    ms: u32,
    alternatives: u64,
    auto_nodes: bool,
    mode: SolveMode,
) -> (Option<Mate>, Diagnosis) {
    let started = Instant::now();
    if budget == 0 || ms == 0 {
        let reason = if budget == 0 { "ZeroNodes" } else { "ZeroTime" };
        let mut d = Diagnosis::new("Setup", reason);
        d.elapsed_ms = started.elapsed().as_millis();
        return (None, d);
    }
    let deadline = started + Duration::from_millis(ms.into());
    let stage_budget = if auto_nodes { u64::MAX } else { budget };
    let mut solver = DfpnSolver::new(stage_budget);
    solver.set_use_tt_engine(true);
    solver.set_solve_mode(mode);
    solver.set_delayed_interpositions(staged);
    solver.set_cancellation(None, Some(deadline));
    let search_started = Instant::now();
    let result = solver.solve(root);
    let search_ms = search_started.elapsed().as_millis();
    let mut diag = Diagnosis::new("Search", "Unknown");
    let timings = solver.last_timings();
    diag.tt_hits = timings.tt_hits;
    diag.tt_misses = timings.tt_misses;
    diag.tt_replacements = timings.tt_replacements;
    diag.search_ms = search_ms;
    diag.elapsed_ms = started.elapsed().as_millis();
    let mut pv = match result {
        DfpnResult::Mate {
            pv, visits, nodes, ..
        } => {
            diag.search = "Mate";
            diag.reason = "Found";
            diag.work = visits;
            diag.entries = nodes;
            pv
        }
        DfpnResult::NoMate { visits, nodes } => {
            diag.search = "NoMate";
            diag.reason = "NoMate";
            diag.work = visits;
            diag.entries = nodes;
            return (None, diag);
        }
        DfpnResult::Unknown { visits, nodes } => {
            diag.search = "Unknown";
            // Both limits can be reached by the time the solver returns.
            // Only name a limit when the observed data singles it out.
            let node_stop = visits > stage_budget;
            let time_stop = Instant::now() >= deadline;
            diag.reason = match (node_stop, time_stop) {
                (true, false) => "NodeBudget",
                (false, true) => "Deadline",
                _ => "Unknown",
            };
            diag.work = visits;
            diag.entries = nodes;
            return (None, diag);
        }
    };
    let Some(mut strategy) = solver.last_covering_proof_dag().cloned() else {
        diag.stage = "ProofDag";
        diag.reason = "Missing";
        return (None, diag);
    };
    diag.proof = "Present";
    // Verification and representative extraction are post-processing of a
    // proven mate. Each gets its own deadline and node allowance instead of
    // sharing the search deadline that may have just expired.
    let mut verify_ctl = Control::new(
        None,
        Some(Instant::now() + Duration::from_millis(ms.into())),
        Some(budget),
    );
    match verify_proof_dag_covering(root, &strategy, root.turn, &mut verify_ctl) {
        Ok(Some(mut proof)) => {
            diag.verify = "Ok";
            // Proof-first intentionally skips the solver's post-proof
            // refinement. Search the bounded strict-mate space from the
            // shortest horizon upward while the original search deadline is
            // still open, and adopt a strictly shorter proof only after a
            // second independent verification. Keep the incoming proof as a
            // proposal source too: a longer strict strategy can contain a
            // shorter TailV1 clean path than the newly found strict proof.
            let mut alternate: Option<(Arc<ProofDag>, Vec<Move>)> = None;
            let id_budget = if auto_nodes {
                None
            } else {
                Some(budget.saturating_sub(diag.work) / 3)
            };
            if mode == SolveMode::ProofDagOnly
                && proof.upper_bound > 1
                && Instant::now() < deadline
                && id_budget != Some(0)
            {
                let cap_ms = bounded_deepening_cap_ms(ms);
                let id_deadline = deadline.min(Instant::now() + Duration::from_millis(cap_ms));
                let mut id_ctl = Control::new(None, Some(id_deadline), id_budget);
                let id_started = Instant::now();
                let id = bounded_deepening_shortest(root, proof.upper_bound, &mut id_ctl);
                diag.search_ms = diag
                    .search_ms
                    .saturating_add(id_started.elapsed().as_millis());
                diag.work = diag.work.saturating_add(id.visits);
                if let Some((strict_plies, new_strategy, _)) = id.improved {
                    let mut id_verify = Control::new(
                        None,
                        Some(Instant::now() + Duration::from_millis(ms.into())),
                        Some(budget),
                    );
                    if let Ok(Some(vp)) = verify_proof_dag_covering(
                        root,
                        new_strategy.as_ref(),
                        root.turn,
                        &mut id_verify,
                    ) {
                        if vp.upper_bound == strict_plies && vp.upper_bound < proof.upper_bound {
                            let old_strategy = std::mem::replace(&mut strategy, new_strategy);
                            let old_pv = std::mem::replace(&mut pv, vp.pv.clone());
                            alternate = Some((old_strategy, old_pv));
                            proof = vp;
                        }
                    }
                }
            }
            diag.stage = "Proposal";
            let mut proposal_ctl = Control::new(
                None,
                Some(Instant::now() + Duration::from_millis(ms.into())),
                Some(budget),
            );
            let mut proposal_result = propose_inner(root, &pv, &mut proposal_ctl, alternatives);
            if let Some((_, old_pv)) = alternate.as_ref() {
                let mut alt_ctl = Control::new(
                    None,
                    Some(Instant::now() + Duration::from_millis(ms.into())),
                    Some(budget),
                );
                if let Ok(old_proposal) = propose_inner(root, old_pv, &mut alt_ctl, alternatives) {
                    let replace = match &proposal_result {
                        Ok(current) => {
                            old_proposal.line.len() < current.line.len()
                                || (old_proposal.line.len() == current.line.len()
                                    && old_proposal.surplus < current.surplus)
                        }
                        Err(_) => true,
                    };
                    if replace {
                        proposal_result = Ok(old_proposal);
                    }
                }
            }
            match proposal_result {
                Ok(mut proposal) => {
                    shorten_clean(
                        root,
                        strategy.as_ref(),
                        &mut proposal,
                        budget,
                        ms,
                        alternatives,
                    );
                    if let Some((old_strategy, _)) = alternate.as_ref() {
                        shorten_clean(
                            root,
                            old_strategy.as_ref(),
                            &mut proposal,
                            budget,
                            ms,
                            alternatives,
                        );
                    }
                    diag.replay = if proposal.surplus == 0 {
                        "Replayed"
                    } else {
                        "Surplus"
                    };
                    diag.stage = "Complete";
                    diag.reason = "Complete";
                    diag.elapsed_ms = started.elapsed().as_millis();
                    return (
                        Some(Mate {
                            upper: proof.upper_bound,
                            strategy,
                            proposal: Some(proposal),
                        }),
                        diag,
                    );
                }
                Err(ProposeFailure::Stop(stage, reason)) => {
                    diag.replay = match (stage, reason) {
                        ("Filter", StopReason::Deadline) => "FilterDeadline",
                        ("Filter", StopReason::NodeBudget) => "FilterNodeBudget",
                        ("Filter", StopReason::Cancelled) => "FilterCancelled",
                        ("Filter", StopReason::MemoryBudget) => "FilterMemoryBudget",
                        ("Verify", StopReason::Deadline) => "VerifyDeadline",
                        ("Verify", StopReason::NodeBudget) => "VerifyNodeBudget",
                        ("Verify", StopReason::Cancelled) => "VerifyCancelled",
                        ("Verify", StopReason::MemoryBudget) => "VerifyMemoryBudget",
                        _ => "FilterRejected",
                    };
                    diag.reason = stop_name(reason);
                }
                Err(ProposeFailure::Rejected(stage)) => {
                    diag.replay = if stage == "Verify" {
                        "VerifyRejected"
                    } else {
                        "FilterRejected"
                    };
                    diag.reason = "Rejected";
                }
                Err(ProposeFailure::Replay) => {
                    diag.replay = "ReplayRejected";
                    diag.reason = "Rejected";
                }
            }
            diag.elapsed_ms = started.elapsed().as_millis();
            (
                Some(Mate {
                    upper: proof.upper_bound,
                    strategy,
                    proposal: None,
                }),
                diag,
            )
        }
        Ok(None) => {
            diag.stage = "ProofVerify";
            diag.reason = "Rejected";
            diag.verify = "Rejected";
            diag.elapsed_ms = started.elapsed().as_millis();
            (None, diag)
        }
        Err(reason) => {
            diag.stage = "ProofVerify";
            diag.reason = stop_name(reason);
            diag.verify = stop_name(reason);
            diag.elapsed_ms = started.elapsed().as_millis();
            (None, diag)
        }
    }
}

/// Try a second search excluding futile interpositions. Keep the original
/// strategy and accept a replacement only after replay with no surplus.
pub fn refine_surplus(root: &Board, proposal: &mut Proposal, ms: u32, alternatives: u64) -> bool {
    if proposal.surplus == 0 || ms == 0 {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(ms.into());
    let Some(line) =
        rust_tsume::mudaai::select_nominal_pv(root, &proposal.line, None, Some(deadline))
    else {
        return false;
    };
    let mut ctl = Control::new(None, Some(deadline), None);
    let Some(new) = propose(root, &line, &mut ctl, alternatives) else {
        return false;
    };
    if new.surplus != 0 {
        return false;
    }
    *proposal = new;
    true
}

/// Try a tighter root bound using all defender replies. Never replace a
/// strategy with a single path or with an unchecked partial search result.
pub fn shorten_proof(root: &Board, mate: &mut Mate, ms: u32, nodes: u64, check: u64) -> bool {
    use rust_tsume::shortest::{
        minimize_strict_mate_controlled, MinimizationPolicy, ShortestOutcome,
    };
    if ms == 0 || nodes == 0 || mate.upper <= 1 {
        return false;
    }
    let mut ctl = Control::new(
        None,
        Some(Instant::now() + Duration::from_millis(ms.into())),
        Some(nodes),
    );
    let proof = match minimize_strict_mate_controlled(
        root,
        root.turn,
        mate.upper,
        Some(&mate.strategy),
        MinimizationPolicy::ProofDagGuided,
        &mut ctl,
    ) {
        ShortestOutcome::ExactMinimal { proof_dag, .. } => proof_dag,
        ShortestOutcome::Incomplete {
            best_proof: Some(dag),
            best_plies,
            ..
        } if best_plies < mate.upper => dag,
        _ => return false,
    };
    // The minimizer can return its last completed proof on timeout. Give
    // verification a separate bounded allowance, as in the initial search.
    let mut verify = Control::new(
        None,
        Some(Instant::now() + Duration::from_millis(ms.into())),
        Some(nodes),
    );
    let Ok(Some(v)) = verify_proof_dag_covering(root, &proof, root.turn, &mut verify) else {
        return false;
    };
    if v.upper_bound >= mate.upper {
        return false;
    }
    let Some(p) = propose(root, &v.pv, &mut verify, check) else {
        return false;
    };
    if mate
        .proposal
        .as_ref()
        .is_some_and(|old| old.line.len() < p.line.len())
    {
        return false;
    }
    *mate = Mate {
        upper: v.upper_bound,
        strategy: proof,
        proposal: Some(p),
    };
    true
}
