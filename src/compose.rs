//! Operational composition search; a displayed line never replaces the strict proof.
use rust_tsume::{
    board::{Board, Move},
    control::Control,
    dfpn::{DfpnResult, DfpnSolver},
    mudaai::{filter_and_truncate_pv_controlled, verify_line_modulo_controlled},
    proof::{verify_proof_dag_covering, ProofDag},
    sakui::{verify_sakui_with_budget, SakuiReport},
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

pub fn propose(
    root: &Board,
    raw: &[Move],
    ctl: &mut Control,
    alternatives: u64,
) -> Option<Proposal> {
    let (line, _, _) = filter_and_truncate_pv_controlled(root, raw, ctl).ok()?;
    if !verify_line_modulo_controlled(root, &line, root.turn, ctl).ok()? {
        return None;
    }
    let mut path = vec![root.clone()];
    for &m in &line {
        let child = path.last()?.try_apply(m)?;
        if path.contains(&child) {
            return None;
        }
        path.push(child);
    }
    let surplus = path.last()?.hand(root.turn).iter().map(|&n| n as u16).sum();
    let check = (alternatives > 0).then(|| verify_sakui_with_budget(root, &line, alternatives));
    Some(Proposal {
        line,
        surplus,
        check,
    })
}

pub fn derive(root: &Board, nodes: u64, staged: bool, ms: u32, alternatives: u64) -> Option<Mate> {
    if nodes == 0 || ms == 0 {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(ms.into());
    let mut solver = DfpnSolver::new(nodes);
    solver.set_use_tt_engine(true);
    solver.set_delayed_interpositions(staged);
    solver.set_cancellation(None, Some(deadline));
    let DfpnResult::Mate { pv, .. } = solver.solve(root) else {
        return None;
    };
    let strategy = solver.last_covering_proof_dag()?.clone();
    let mut ctl = Control::new(None, Some(deadline), Some(nodes));
    let proof = verify_proof_dag_covering(root, &strategy, root.turn, &mut ctl).ok()??;
    let proposal = propose(root, &pv, &mut ctl, alternatives);
    Some(Mate {
        upper: proof.upper_bound,
        strategy,
        proposal,
    })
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
