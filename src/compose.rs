//! Operational composition search; a displayed line never replaces the strict proof.
use rust_tsume::{
    board::{Board, Move},
    control::{Control, StopReason},
    dfpn::{DfpnResult, DfpnSolver, SolveMode},
    mudaai::{filter_and_truncate_pv_controlled, verify_line_modulo_controlled},
    proof::{verify_proof_dag_covering, ProofDag},
    sakui::{verify_sakui_with_budget, SakuiReport},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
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
        Limits::within(ms),
        alternatives,
        Run::Fixed,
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
        Limits::within(ms),
        alternatives,
        Run::Timed,
        SolveMode::Full,
    )
}

/// Stop after the verified strategy and its witness, before optional PV refinement.
///
/// A search that has found nothing after `ms` goes on for up to `more_ms`.
/// What more than one of `threads` find depends on how they happen to run.
pub fn derive_proof_first(
    root: &Board,
    budget: u64,
    staged: bool,
    (ms, more_ms): (u32, u32),
    alternatives: u64,
    auto_nodes: bool,
    threads: usize,
) -> (Option<Mate>, Diagnosis) {
    derive_diagnosed_inner(
        root,
        budget,
        staged,
        Limits {
            more_ms,
            threads,
            ..Limits::within(ms)
        },
        alternatives,
        if auto_nodes { Run::Timed } else { Run::Fixed },
        SolveMode::ProofDagOnly,
    )
}

/// [`derive_proof_first`] bounded by time alone, which `stop` can cut short
/// from another thread. The mate that was found is checked without a bound on
/// the nodes, and `budget` is for its line alone. `table_mb` is the size of
/// the search's table.
pub fn derive_until(
    root: &Board,
    budget: u64,
    ms: u32,
    stop: Arc<AtomicBool>,
    table_mb: usize,
    threads: usize,
) -> (Option<Mate>, Diagnosis) {
    derive_diagnosed_inner(
        root,
        budget,
        true,
        Limits {
            stop: Some(stop),
            table_mb: Some(table_mb),
            threads,
            ..Limits::within(ms)
        },
        0,
        Run::Timed,
        SolveMode::ProofDagOnly,
    )
}

#[derive(Default)]
struct Limits {
    ms: u32,
    /// Further time for a search that has found nothing.
    more_ms: u32,
    stop: Option<Arc<AtomicBool>>,
    /// The default of the solver when absent.
    table_mb: Option<usize>,
    threads: usize,
}

impl Limits {
    fn within(ms: u32) -> Self {
        Limits {
            ms,
            threads: 1,
            ..Limits::default()
        }
    }
}

enum Run {
    Fixed,
    Timed,
    WideRetry,
}

/// Avoid repeating an exhausted fixed-budget search with identical thresholds.
pub fn retry_wide(
    root: &Board,
    budget: u64,
    staged: bool,
    ms: u32,
    alternatives: u64,
    proof_first: bool,
) -> (Option<Mate>, Diagnosis) {
    let mode = if proof_first {
        SolveMode::ProofDagOnly
    } else {
        SolveMode::Full
    };
    derive_diagnosed_inner(
        root,
        budget,
        staged,
        Limits::within(ms),
        alternatives,
        Run::WideRetry,
        mode,
    )
}

fn derive_diagnosed_inner(
    root: &Board,
    budget: u64,
    staged: bool,
    limits: Limits,
    alternatives: u64,
    run: Run,
    mode: SolveMode,
) -> (Option<Mate>, Diagnosis) {
    let Limits {
        ms,
        more_ms,
        stop,
        table_mb,
        threads,
    } = limits;
    let started = Instant::now();
    if budget == 0 || ms == 0 {
        let reason = if budget == 0 { "ZeroNodes" } else { "ZeroTime" };
        let mut d = Diagnosis::new("Setup", reason);
        d.elapsed_ms = started.elapsed().as_millis();
        return (None, d);
    }
    let deadline = started + Duration::from_millis(u64::from(ms) + u64::from(more_ms));
    let stage_budget = if matches!(run, Run::Timed) {
        u64::MAX
    } else {
        budget
    };
    let mut solver = DfpnSolver::new(stage_budget);
    solver.set_use_tt_engine(true);
    solver.set_wide_retry(matches!(run, Run::WideRetry));
    solver.set_solve_mode(mode);
    solver.set_delayed_interpositions(staged);
    solver.set_cancellation(stop.clone(), Some(deadline));
    if let Some(mb) = table_mb {
        solver.set_tt_mb(mb);
    }
    solver.set_threads(threads);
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
    let pv = match result {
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
    let Some(strategy) = solver.last_covering_proof_dag().cloned() else {
        diag.stage = "ProofDag";
        diag.reason = "Missing";
        return (None, diag);
    };
    diag.proof = "Present";
    // Verification and representative extraction are post-processing of a
    // proven mate. Each gets its own deadline and node allowance instead of
    // sharing the search deadline that may have just expired.
    let mut verify_ctl = Control::new(
        stop.as_deref(),
        Some(Instant::now() + Duration::from_millis(ms.into())),
        // The proof of a long search can be longer than `budget`.
        matches!(run, Run::Fixed | Run::WideRetry).then_some(budget),
    );
    match verify_proof_dag_covering(root, &strategy, root.turn, &mut verify_ctl) {
        Ok(Some(proof)) => {
            diag.verify = "Ok";
            diag.stage = "Proposal";
            let mut proposal_ctl = Control::new(
                stop.as_deref(),
                Some(Instant::now() + Duration::from_millis(ms.into())),
                Some(budget),
            );
            match propose_inner(root, &pv, &mut proposal_ctl, alternatives) {
                Ok(mut proposal) => {
                    let stopped = |s: &Arc<AtomicBool>| s.load(Ordering::Relaxed);
                    if !stop.as_ref().is_some_and(stopped) {
                        shorten_clean(
                            root,
                            strategy.as_ref(),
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

/// Outcome of [`settle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    /// Shortest length found under the profile of the search.
    pub length: Option<u16>,
    /// A mate within that length is proven without assumptions.
    pub sure: bool,
    /// Every shorter length is refuted.
    pub exact: bool,
    pub replaced: bool,
    pub nodes: u64,
    /// Milliseconds until the search with assumed lengths ended at this
    /// length, it was proven without them, and it was known to be the least.
    pub reached: [Option<u32>; 3],
}

/// Look for the length under a block rule and put a line of that length in
/// place of the proposal. A strict mate, which stays as it is, bounds the
/// length and lends its lengths to the search. Without a shorter line only
/// the choice among equal checks is changed.
///
/// Finding the length may take `length_ms`, and taking the line and
/// replaying it `ms` each.
pub fn settle(
    root: &Board,
    exact: &mut crate::exact::Exact,
    proposal: &mut Option<Proposal>,
    strict: Option<&ProofDag>,
    (length_ms, ms): (u32, u32),
    check: u64,
) -> Settled {
    const LINE_NODES: u64 = 50_000_000;
    const SOON: u32 = 5;
    const LINE_SHARE: u32 = 10;
    const PROMOTE_NODES: u64 = 300_000;
    const OUTLAST_NODES: u64 = 1_000_000;
    const DEFEND_NODES: u64 = 16_000_000;
    const NO_MOVE: Move = Move {
        from: None,
        to: 0,
        promote: false,
        drop_kind: None,
    };
    let before = exact.nodes;
    let old: Vec<Move> = proposal.as_ref().map_or(vec![], |p| p.line.clone());
    // More time is of use only with more nodes.
    let line_nodes = LINE_NODES.max(u64::from(ms) * 200);
    let time = Duration::from_millis(ms.into());
    let length_time = Duration::from_millis(length_ms.into());
    let started = Instant::now();
    exact.allow(u64::MAX, Some(started + length_time));
    const LONGEST: u16 = (crate::pvs::MAX_PLIES as u16 - 2) | 1;
    let upper = strict.map_or(LONGEST, |dag| exact.learn(root, dag).min(LONGEST));
    // Search with the known lengths of the replies taken for the least ones.
    // It is much faster, and what it finds is proven afterwards. A wrong
    // length found then is known in the next round.
    let mut effort = crate::exact::Effort::default();
    effort.pause = true;
    let mut proven = None;
    let mut reached = [None; 3];
    let mut kept = None;
    let ms_now = || Some(started.elapsed().as_millis() as u32);
    let guess = old.len() as u16;
    let (length, done) = loop {
        let now = Instant::now();
        let left = (started + length_time).saturating_duration_since(now);
        exact.assume(true);
        let end = now + left * 2 / 3;
        exact.allow(u64::MAX, Some(end));
        let (length, done) = exact.minimize_on(root, upper, guess, &mut effort);
        if let Some(n) = length.filter(|_| length != proven) {
            let at = ms_now();
            // A new length is looked at right away, which mostly takes a
            // moment. One that takes longer waits for the end.
            let found = Instant::now();
            let early = effort.put_off != length && !done && found < end;
            let limit = match early {
                true => found + left / SOON,
                false => {
                    // Taking back lengths may undo the mate that the line
                    // needs, so take the line first.
                    exact.allow(u64::MAX, Some(found + left / LINE_SHARE));
                    kept = exact.line(root, n, &old, line_nodes);
                    started + length_time
                }
            };
            exact.allow(u64::MAX, Some(limit));
            match exact.confirm(root, n) {
                Some(true) => (proven, reached) = (length, [at, ms_now(), None]),
                Some(false) => {
                    effort.put_off = None;
                    continue;
                }
                None if early => {
                    effort.put_off = length;
                    continue;
                }
                None => {
                    reached = [at, None, None];
                    break (length, done);
                }
            }
        }
        if done || left.is_zero() || exact.stopped() {
            reached[2] = ms_now().filter(|_| done && length.is_some());
            break (length, done);
        }
    };
    let sure = length.is_some() && length == proven;
    exact.assume(!sure);
    exact.allow(u64::MAX, Some(Instant::now() + time));
    // Without surplus and with nothing shorter known, keep the attack of the
    // old line unless a reply is seen to outlast it.
    let clean = proposal.as_ref().is_some_and(|p| p.surplus == 0);
    let outlasted =
        |exact: &mut crate::exact::Exact, line: &[Move]| exact.outlasted(root, line, OUTLAST_NODES);
    let stands = length.is_some_and(|n| {
        let n = usize::from(n);
        clean && (n == old.len() || n > old.len() && !done) && !outlasted(exact, &old)
    });
    // Which strict mate came first must not decide among equal replies.
    let attack: Vec<Move> = (old.iter().enumerate())
        .map(|(i, &m)| if i % 2 == 0 { m } else { NO_MOVE })
        .collect();
    let line = kept
        .filter(|l| !sure && !stands && length == Some(l.len() as u16))
        .or_else(|| {
            length.and_then(|n| match stands {
                true => exact.line(root, n, &attack, line_nodes),
                false => (exact.line(root, n, &old, line_nodes))
                    .or_else(|| exact.conceded(root, n, &old, line_nodes)),
            })
        })
        .or_else(|| (!old.is_empty()).then_some(old.clone()))
        .map(|line| {
            let usual = exact.usual(root, &line, PROMOTE_NODES);
            // Not every promotion is proven there.
            let line = if usual != line && outlasted(exact, &usual) && !outlasted(exact, &line) {
                line
            } else {
                usual
            };
            let defended = exact.defended(root, &line, DEFEND_NODES);
            if defended == line {
                return line;
            }
            // The new replies are followed by any of the equal checks.
            let usual = exact.usual(root, &defended, PROMOTE_NODES);
            let mut weak = |line| exact.weak(root, line).len();
            if weak(&usual) <= weak(&defended) && !outlasted(exact, &usual) {
                usual
            } else {
                defended
            }
        });
    let mut replaced = false;
    if let Some(line) = line.filter(|l| *l != old) {
        let mut ctl = Control::new(None, Some(Instant::now() + time), None);
        if let Some(p) = propose(root, &line, &mut ctl, check) {
            if p.line == line && p.surplus == 0 {
                *proposal = Some(p);
                replaced = true;
            }
        }
    }
    exact.assume(false);
    Settled {
        length,
        sure: sure && length.is_some(),
        exact: sure && done && length.is_some(),
        replaced,
        nodes: exact.nodes - before,
        reached,
    }
}
