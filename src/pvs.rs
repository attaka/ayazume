//! Coequal variations of a replayed PV, partitioned by first differing defence.
use super::{legal_moves, Board, Generator, Outcome, Profile, Search};
use rust_tsume::{board::Move, mudaai::verify_line_modulo};
use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Pvs {
    pub plies: u16,
    pub lines: BTreeSet<Vec<String>>,
    pub complete: bool,
    pub visits: u64,
}

/// Keep the seed if clean. For every different defender reply on its path,
/// require the exact TailV1 distance to equal the remaining length. Never
/// publish a partial subtree or infer completeness from a budget cutoff.
pub fn enumerate(root: &Board, seed: &str, budget: u64) -> Result<Pvs, String> {
    enumerate_profile(root, seed, budget, Profile::TailV1)
}

pub fn enumerate_profile(
    root: &Board,
    seed: &str,
    budget: u64,
    policy: Profile,
) -> Result<Pvs, String> {
    let moves: Vec<_> = seed.split_whitespace().collect();
    if moves.len() > 127 || moves.len() % 2 == 0 {
        return Err("expected an odd PV length in 1..=127".into());
    }
    let plies = moves.len() as u16;
    let search = |n| Search::new(root, policy, Generator::Staged, n);
    let mut replay = search(0);
    let (end, mut prefix) = replay.play_prefix(root, seed, plies)?;
    let parsed = moves
        .iter()
        .map(|s| Move::from_usi(s).ok_or("invalid PV"))
        .collect::<Result<Vec<_>, _>>()?;
    if !verify_line_modulo(root, &parsed) {
        return Err("PV does not end in mate".into());
    }
    let mut result = Pvs {
        plies,
        lines: BTreeSet::new(),
        complete: true,
        visits: 0,
    };
    if end.hand(root.turn).iter().all(|&n| n == 0) {
        result.lines.insert(prefix.clone());
    }
    // Late forks first, so short suffixes are still available on interruption.
    for i in (1..moves.len()).step_by(2).rev() {
        let board = &replay.path[i];
        prefix.truncate(i);
        for reply in legal_moves(board) {
            if reply == parsed[i] {
                continue;
            }
            let child = board.apply(reply);
            if replay.path[..=i].contains(&child) {
                continue;
            }
            let mut branch = search(budget - result.visits).with_cache(true);
            branch.path.extend_from_slice(&replay.path[..=i]);
            let mut start = prefix.clone();
            start.push(reply.to_usi());
            let (outcome, used, _) = branch.solve_from(&child, plies, start);
            result.visits += used;
            match outcome {
                Outcome::Found(s) if s.length == plies => {
                    result.lines.extend(
                        s.lines
                            .into_iter()
                            .filter(|l| l.surplus == 0)
                            .map(|l| l.moves),
                    );
                }
                Outcome::Interrupted { .. } => {
                    result.complete = false;
                    return Ok(result);
                }
                _ => {}
            }
        }
    }
    Ok(result)
}
