//! Strict strategy transcript. The checker rebuilds every move from legal_moves.
//! Defender children follow canonical USI order, without trusting a stored count.
use rust_tsume::{
    board::{Board, Move},
    movegen::{in_check, legal_moves},
    proof::{ProofDag, ProofDagNode, ProofId},
};
use std::fmt::Write;

fn replies(b: &Board) -> Vec<Move> {
    let mut moves = legal_moves(b);
    moves.sort_by_cached_key(Move::to_usi);
    moves
}
const MAX_DEPTH: usize = 256;
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub fn encode(root: &Board, dag: &ProofDag, mut limit: u64) -> Option<String> {
    fn visit(
        b: &Board,
        id: ProofId,
        dag: &ProofDag,
        out: &mut String,
        left: &mut u64,
        d: usize,
    ) -> Option<()> {
        if d > MAX_DEPTH || out.len() > MAX_BYTES {
            return None;
        }
        *left = left.checked_sub(1)?;
        match dag.nodes.get(id.0 as usize)? {
            ProofDagNode::Mated => out.push_str("D 0\n"),
            ProofDagNode::Attack { mv, child } => {
                writeln!(out, "A {}", mv.to_usi()).ok()?;
                visit(&b.try_apply(*mv)?, *child, dag, out, left, d + 1)?;
            }
            ProofDagNode::Defend { replies: edges } => {
                let moves = replies(b);
                writeln!(out, "D {}", moves.len()).ok()?;
                for m in moves {
                    let child = edges.iter().find(|(a, _)| *a == m)?.1;
                    visit(&b.apply(m), child, dag, out, left, d + 1)?;
                }
            }
        }
        Some(())
    }
    let mut out = format!("AYAZUME-1 {}\n", root.to_sfen());
    visit(root, dag.root, dag, &mut out, &mut limit, 0)?;
    Some(out)
}
pub fn verify(root: &Board, proof: &str, mut remaining: u64) -> Option<usize> {
    fn replay(b: &Board, lines: &mut std::str::Lines, left: &mut u64, d: usize) -> Option<usize> {
        if d > MAX_DEPTH {
            return None;
        }
        *left = left.checked_sub(1)?;
        let line = lines.next()?;
        if d.is_multiple_of(2) {
            let usi = line.strip_prefix("A ")?;
            let m = legal_moves(b).into_iter().find(|m| m.to_usi() == usi)?;
            let q = b.apply(m);
            if !in_check(&q, q.turn) {
                return None;
            }
            Some(1 + replay(&q, lines, left, d + 1)?)
        } else {
            let moves = replies(b);
            if line != format!("D {}", moves.len()) {
                return None;
            }
            let mut longest = 0;
            for m in moves {
                longest = longest.max(1 + replay(&b.apply(m), lines, left, d + 1)?);
            }
            Some(longest)
        }
    }
    if proof.len() > MAX_BYTES {
        return None;
    }
    let mut lines = proof.lines();
    if lines.next()? != format!("AYAZUME-1 {}", root.to_sfen()) {
        return None;
    }
    let bound = replay(root, &mut lines, &mut remaining, 0)?;
    lines.next().is_none().then_some(bound)
}
