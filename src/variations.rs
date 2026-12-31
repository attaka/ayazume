//! Group exactly optimal paths by actual defender decision, never by line count.
use super::*;
use std::collections::BTreeMap;
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub clean: usize,
    pub surplus: usize,
    pub hidden: usize,
}
/// Equal choices of the attacker at one position. They are second solutions
/// or free promotions, never variations of the defence.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Attack {
    pub moves: BTreeMap<String, Reply>,
    /// The moves differ only in whether the piece promotes.
    pub promotion_only: bool,
}
impl Solution {
    fn grouped(&self, parity: usize) -> BTreeMap<Vec<String>, BTreeMap<String, Reply>> {
        let mut groups = BTreeMap::<Vec<String>, BTreeMap<String, Reply>>::new();
        for l in &self.lines {
            for i in (parity..l.moves.len()).step_by(2) {
                let r = groups
                    .entry(l.moves[..i].to_vec())
                    .or_default()
                    .entry(l.moves[i].clone())
                    .or_default();
                if l.surplus == 0 {
                    r.clean += 1;
                } else {
                    r.surplus += 1;
                }
                r.hidden += usize::from(l.hidden_tail);
            }
        }
        groups.retain(|_, v| v.len() > 1);
        groups
    }
    pub fn forks(&self) -> BTreeMap<Vec<String>, BTreeMap<String, Reply>> {
        self.grouped(1)
    }
    pub fn attacks(&self) -> BTreeMap<Vec<String>, Attack> {
        self.grouped(0)
            .into_iter()
            .map(|(prefix, moves)| {
                let mut keys = moves.keys();
                let first = keys.next().unwrap().trim_end_matches('+');
                let promotion_only = keys.all(|k| k.trim_end_matches('+') == first);
                (
                    prefix,
                    Attack {
                        moves,
                        promotion_only,
                    },
                )
            })
            .collect()
    }
}
/// Collects the clean lines below a position in which no reply lets the
/// attacker keep a piece. Returns whether the attacker can do so here. The
/// lines are sorted and agree up to the given ply.
fn spares<'a>(lines: &[&'a Line], ply: usize, out: &mut Vec<&'a Line>) -> bool {
    if lines[0].moves.len() == ply {
        out.push(lines[0]);
        return lines[0].surplus > 0;
    }
    let (start, attack) = (out.len(), ply.is_multiple_of(2));
    let mut result = !attack;
    for group in lines.chunk_by(|a, b| a.moves[ply] == b.moves[ply]) {
        let kept = out.len();
        if spares(group, ply + 1, out) {
            out.truncate(kept);
            result |= attack;
        } else {
            result &= attack;
        }
    }
    if result {
        out.truncate(start);
    }
    result
}

impl Solution {
    /// The clean lines that count as variations, for a solution whose first
    /// `fixed` moves are given. If the attacker can keep a piece within the
    /// same length after a reply, that reply is no variation, even if other
    /// attacks would leave nothing.
    pub fn variations(&self, fixed: usize) -> BTreeSet<Vec<String>> {
        let mut lines: Vec<&Line> = self.lines.iter().collect();
        lines.sort();
        let mut out = vec![];
        if !lines.is_empty() {
            spares(&lines, fixed, &mut out);
        }
        out.into_iter().map(|l| l.moves.clone()).collect()
    }
}

impl Search {
    /// Analyze only the subtree following a legal checking sequence.
    /// The length includes the fixed prefix. Earlier decisions are not certified.
    pub fn after(
        mut self,
        root: &Board,
        usi: &str,
        horizon: u16,
    ) -> Result<(Outcome, u64, u64), String> {
        let (b, prefix) = self.play_prefix(root, usi, horizon)?;
        Ok(self.solve_from(&b, horizon, prefix))
    }

    pub(super) fn play_prefix(
        &mut self,
        root: &Board,
        usi: &str,
        horizon: u16,
    ) -> Result<(Board, Vec<String>), String> {
        let mut b = root.clone();
        let mut prefix = Vec::new();
        for token in usi.split_whitespace() {
            if prefix.len() >= usize::from(horizon) {
                return Err("prefix exceeds --max".into());
            }
            let m = legal_moves(&b)
                .into_iter()
                .find(|m| m.to_usi() == token)
                .ok_or_else(|| format!("illegal move: {token}"))?;
            let child = b.apply(m);
            if b.turn == self.attacker && !in_check(&child, child.turn) {
                return Err("expected a check".into());
            }
            self.path.push(b);
            if self.path.contains(&child) {
                return Err("repeated position".into());
            }
            prefix.push(token.to_owned());
            b = child;
        }
        self.given = self.path.len();
        Ok((b, prefix))
    }
}
