//! The TT supplies a verified strict bound, never a composition score.
use rust_tsume::{
    board::Board,
    control::Control,
    proof::verify_proof_dag_covering,
    tt_dfpn::{TtSolver, TtVerifiedVerdict},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Strict {
    Upper(usize),
    NoMate,
    Unknown,
}

pub fn search(root: &Board, budget: u64, staged: bool) -> Strict {
    if budget == 0 {
        return Strict::Unknown;
    }
    let mut tt = TtSolver::new(8);
    tt.configure(true, staged, budget, None, None);
    tt.set_max_search_depth(128);
    let mut ctl = Control::new(None, None, Some(budget));
    let Ok(result) = tt.solve_verified(root, &mut ctl) else {
        return Strict::Unknown;
    };
    match result.verdict {
        TtVerifiedVerdict::Mate(dag) => {
            match verify_proof_dag_covering(root, &dag, root.turn, &mut ctl) {
                Ok(Some(proof)) => Strict::Upper(proof.upper_bound),
                _ => Strict::Unknown,
            }
        }
        TtVerifiedVerdict::NoMate(_) => Strict::NoMate,
        TtVerifiedVerdict::Unknown => Strict::Unknown,
    }
}
