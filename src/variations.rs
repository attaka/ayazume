//! Group exactly optimal paths by actual defender decision, never by line count.
use super::*;
use std::collections::BTreeMap;
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub clean: usize,
    pub surplus: usize,
    pub hidden: usize,
}
impl Solution {
    pub fn forks(&self) -> BTreeMap<Vec<String>, BTreeMap<String, Reply>> {
        let mut groups = BTreeMap::<Vec<String>, BTreeMap<String, Reply>>::new();
        for l in &self.lines {
            for i in (1..l.moves.len()).step_by(2) {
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
