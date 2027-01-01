//! Change a diagram until a given line is its only solution.
use super::{
    diagram::Diagram,
    dice::Dice,
    judge::{Judge, Keeps, Work},
};
use rust_tsume::board::Move;
use std::{collections::HashSet, time::Instant};

const REACH: usize = 3;

/// Diagrams looked at on the way to a mended one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mending {
    pub tried: u64,
    /// The line cannot be played, or a defence breaks it.
    pub broken: u64,
    pub cooked: u64,
    pub open: u64,
}

/// Works with this very line, one change away from the diagram, or two if
/// one is not enough. At most `want` of them, in random order.
pub fn mend(
    judge: &mut Judge,
    d: &Diagram,
    line: &[Move],
    want: usize,
    dice: &mut Dice,
    deadline: Option<Instant>,
) -> (Vec<Work>, Mending) {
    let mut count = Mending::default();
    let mut found = vec![];
    // Two changes lead to the same diagram in either order.
    let mut seen = HashSet::from([d.clone()]);
    // What mated in one diagram is tried first in the next ones.
    let mut cooks: Vec<(usize, Move)> = vec![];
    let mut spoiled = vec![d.clone()];
    if let Keeps::Cook(ply, check) = judge.keeps(d, line, &[]) {
        cooks.push((ply, check));
    }
    let late = || deadline.is_some_and(|t| Instant::now() >= t);
    while let Some(base) = dice.pick(&mut spoiled) {
        let mut all = base.changes(REACH);
        let mut next = vec![];
        while let Some(x) = dice.pick(&mut all) {
            if found.len() >= want || late() {
                return (found, count);
            }
            if !seen.insert(x.clone()) {
                continue;
            }
            count.tried += 1;
            match judge.keeps(&x, line, &cooks) {
                Keeps::Yes(w) => found.push(*w),
                Keeps::Broken => count.broken += 1,
                Keeps::Open => count.open += 1,
                Keeps::Cook(ply, check) => {
                    count.cooked += 1;
                    if !cooks.contains(&(ply, check)) {
                        cooks.push((ply, check));
                    }
                    next.push(x);
                }
            }
        }
        if base == *d {
            spoiled = next;
        }
    }
    (found, count)
}
