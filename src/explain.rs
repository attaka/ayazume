//! Explain a TailV1 hidden terminal at a fixed legal prefix.
//!
//! The explanation is a certificate for the TailV1 rule only: at the
//! defender node there are no real defences, and every legal interposition
//! has at least one legal checking capture whose child is recursively a
//! TailV1 terminal. It does not claim author intent or strict mate length.
use super::{Board, Generator, Profile, Search, Step};
use std::fmt::Write;

#[derive(Debug, PartialEq, Eq)]
pub struct TailDefense {
    pub usi: String,
    pub witness: String,
    pub terminal: TailNode,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct TailNode {
    /// Empty only at a checkmate with no legal replies.
    pub defenses: Vec<TailDefense>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TailExplanation {
    Terminal { root: TailNode, visits: u64 },
    NotTerminal,
    Unknown,
}

impl Search {
    pub(super) fn tail_node(&mut self, b: &Board) -> Step<Option<TailNode>> {
        self.tick()?;
        if self.path.contains(b) {
            return Ok(None);
        }
        let (real, blocks) = self.defenses(b);
        if !real.is_empty() {
            return Ok(None);
        }
        self.path.push(b.clone());
        let mut node = TailNode::default();
        let result = self.tail(b, &blocks, Some(&mut node));
        self.path.pop();
        if !result? {
            return Ok(None);
        }
        node.defenses.sort_by(|a, b| a.usi.cmp(&b.usi));
        Ok(Some(node))
    }
}

/// Validate the fixed prefix and explain its final check, without judging earlier choices.
pub fn explain_tail(root: &Board, prefix: &str, budget: u64) -> Result<TailExplanation, String> {
    let mut search = Search::new(root, Profile::TailV1, Generator::Staged, budget);
    let (b, _) = search.play_prefix(root, prefix, 127)?;
    if b.turn == root.turn {
        return Err("expected a prefix ending in check".into());
    }
    Ok(match search.tail_node(&b) {
        Ok(Some(root)) => TailExplanation::Terminal {
            root,
            visits: search.visits,
        },
        Ok(None) => TailExplanation::NotTerminal,
        Err(_) => TailExplanation::Unknown,
    })
}

fn render_node(node: &TailNode, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    if node.defenses.is_empty() {
        writeln!(out, "{indent}terminal=checkmate").unwrap();
    }
    for d in &node.defenses {
        writeln!(out, "{indent}defense={} witness={}", d.usi, d.witness).unwrap();
        render_node(&d.terminal, depth + 1, out);
    }
}

pub fn render(outcome: &TailExplanation) -> String {
    match outcome {
        TailExplanation::Terminal { root, visits } => {
            let mut out = format!("explanation=Terminal visits={visits}\n");
            render_node(root, 0, &mut out);
            out
        }
        TailExplanation::NotTerminal => "explanation=NotTerminal\n".into(),
        TailExplanation::Unknown => "explanation=Unknown reason=Budget\n".into(),
    }
}
