//! The limits of the proof file format in src/evidence.rs.

use ayazume::evidence::{decode, encode};
use rust_tsume::board::{Board, Move};
use rust_tsume::movegen::legal_moves;
use rust_tsume::proof::{ProofDag, ProofDagNode, ProofId};
use std::fmt::Write;

const MAX_BYTES: usize = 16 * 1024 * 1024;

// One-reply cycle at P0: white king 1a, black rook 2c, gold 3c, knight 2d,
// pawn 3b, black rook in hand, black to move.
// After 2c1c the rook checks along file 1 (1b is empty). The king's only
// reply is 1a2a: 1b is on the checking rook's file and 2b is covered by gold
// 3c; white has no other piece to interpose or capture.
// After 1a2a, 1c2c checks along file 2 (2b is empty). The only reply is 2a1a:
// 1b is covered by knight 2d, 2b by rook 2c, 3a by pawn 3b, and 3b is the
// black pawn protected by gold 3c.
// Thus 2c1c, 1a2a, 1c2c, 2a1a is a four-ply cycle returning to P0.
// A mate is always available: at P0 R*1b is mate (the rook is protected by
// knight 2d and 2a/2b are covered by rook 2c); at P1 (king 2a, rook 1c)
// R*2b is mate (protected by gold 3c, while 1a/1b are covered by rook 1c,
// 3a by pawn 3b, and 3b is the protected pawn).
const ONE_REPLY: &str = "8k/6P2/6GR1/7N1/9/9/9/9/9 b R 1";

// The same position as ONE_REPLY after 2c1c, with the defender to move and in
// check. The only legal reply is 1a2a for the reasons above: 1b is on the
// checking file and 2b is covered by gold 3c.
const ONE_REPLY_CHECK: &str = "8k/6P2/6G1R/7N1/9/9/9/9/9 w R 1";

// Two-reply cycle at T0: white king 1a, black rooks 2c and 4c, knight 2d,
// pawn 3b, no hand pieces, black to move.
// After 2c1c the rook checks along file 1 (1b empty). Both 1a2a and 1a2b are
// legal and are the only replies: 1b is on the rook's file, while 2a and 2b
// are not attacked by rook 4c (file 4/rank c), knight 2d (1b/3b), or pawn 3b
// (3a).
// After either reply, 1c2c checks along file 2.
// From king 2a only 2a1a is legal: 1b is covered by knight 2d, 2b by rook 2c,
// 3a by pawn 3b, and 3b is the black pawn protected by knight 2d.
// From king 2b only 2b1a is legal: 1b is covered by knight 2d, 2a by rook 2c
// through the vacated 2b, 3a by pawn 3b, 3b is the protected pawn, 1c and 3c
// are on rook 2c's rank, and capturing rook 2c is illegal because rook 4c
// protects 2c along rank c (capturing rook 4c is too far away).
// At T0, 4c4a is mate: rook 4a checks along rank a through 3a and 2a, rook 2c
// covers 2b, and knight 2d covers 1b; the king cannot reach 4a.
const TWO_REPLY: &str = "8k/6P2/5R1R1/7N1/9/9/9/9/9 b - 1";

fn board(sfen: &str) -> Board {
    Board::from_sfen(sfen).unwrap()
}

fn mv(usi: &str) -> Move {
    Move::from_usi(usi).unwrap()
}

// Serialize a proof without the depth and size limits of encode. It follows
// the same format and canonical defender reply order.
fn text(root: &Board, dag: &ProofDag) -> String {
    fn visit(b: &Board, id: ProofId, dag: &ProofDag, out: &mut String) {
        match dag.nodes.get(id.0 as usize).expect("known proof node") {
            ProofDagNode::Mated => out.push_str("D 0\n"),
            ProofDagNode::Attack { mv, child } => {
                writeln!(out, "A {}", mv.to_usi()).unwrap();
                visit(&b.try_apply(*mv).expect("legal attack"), *child, dag, out);
            }
            ProofDagNode::Defend { replies } => {
                let mut moves = legal_moves(b);
                moves.sort_by_cached_key(Move::to_usi);
                writeln!(out, "D {}", moves.len()).unwrap();
                for m in moves {
                    let child = replies
                        .iter()
                        .find(|(a, _)| *a == m)
                        .expect("reply in proof")
                        .1;
                    visit(&b.apply(m), child, dag, out);
                }
            }
        }
    }
    let mut out = format!("AYAZUME-1 {}\n", root.to_sfen());
    visit(root, dag.root, dag, &mut out);
    out
}

// Add the four-ply P0 -> P1 -> P0 cycle above `next`, where `next` is the P0
// attack node at the end of the cycle.
fn wrap_one_reply_cycle(dag: &mut ProofDag, next: ProofId) -> ProofId {
    let q2 = dag.add_defend(vec![(mv("2a1a"), next)]);
    let p1 = dag.add_attack(mv("1c2c"), q2);
    let q1 = dag.add_defend(vec![(mv("1a2a"), p1)]);
    dag.add_attack(mv("2c1c"), q1)
}

// Add the Q1 -> P1 -> Q2 -> P0 -> Q1 cycle above `next`, where `next` is the
// Q1 defend node at the end of the cycle.
fn wrap_defender_cycle(dag: &mut ProofDag, next: ProofId) -> ProofId {
    let p0 = dag.add_attack(mv("2c1c"), next);
    let q2 = dag.add_defend(vec![(mv("2a1a"), p0)]);
    let p1 = dag.add_attack(mv("1c2c"), q2);
    dag.add_defend(vec![(mv("1a2a"), p1)])
}

fn two_reply_dag(cycles: usize) -> ProofDag {
    let mut dag = ProofDag::new();
    let mut next = dag.add_attack(mv("4c4a"), ProofDag::MATED_ID);
    for _ in 0..cycles {
        let s1 = dag.add_defend(vec![(mv("2a1a"), next)]);
        let r1 = dag.add_attack(mv("1c2c"), s1);
        let s2 = dag.add_defend(vec![(mv("2b1a"), next)]);
        let r2 = dag.add_attack(mv("1c2c"), s2);
        let q = dag.add_defend(vec![(mv("1a2a"), r1), (mv("1a2b"), r2)]);
        next = dag.add_attack(mv("2c1c"), q);
    }
    dag.set_root(next);
    dag
}

#[test]
fn depth_255_encodes_and_decodes() {
    let root = board(ONE_REPLY);
    let mut dag = ProofDag::new();
    // P0 -> 2c1c -> 1a2a -> P1 -> R*2b mates (three plies), preceded by 63
    // four-ply cycles: 63 * 4 + 3 = 255 plies.
    let p1 = dag.add_attack(mv("R*2b"), ProofDag::MATED_ID);
    let q1 = dag.add_defend(vec![(mv("1a2a"), p1)]);
    let mut id = dag.add_attack(mv("2c1c"), q1);
    for _ in 0..63 {
        id = wrap_one_reply_cycle(&mut dag, id);
    }
    dag.set_root(id);
    let expected = text(&root, &dag);
    let encoded = encode(&root, &dag, 1_000_000).expect("255 plies fit");
    assert_eq!(encoded, expected);
    let (decoded, bound) = decode(&root, &encoded, 1_000_000).expect("decode 255 plies");
    assert_eq!(bound, 255);
    assert_eq!(text(&root, &decoded), expected);
    assert_eq!(
        encode(&root, &decoded, 1_000_000).as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn depth_257_is_rejected_by_encode_and_decode() {
    let root = board(ONE_REPLY);
    let mut dag = ProofDag::new();
    // 64 four-ply cycles followed by R*1b at P0: 64 * 4 + 1 = 257 plies.
    let mut id = dag.add_attack(mv("R*1b"), ProofDag::MATED_ID);
    for _ in 0..64 {
        id = wrap_one_reply_cycle(&mut dag, id);
    }
    dag.set_root(id);
    let proof = text(&root, &dag);
    assert!(encode(&root, &dag, 1_000_000).is_none());
    assert!(decode(&root, &proof, 1_000_000).is_none());
}

#[test]
fn defender_root_accepts_256_plies_but_not_258() {
    let root = board(ONE_REPLY_CHECK);

    // Q1 at depth 0, 63 four-ply cycles to Q1 at depth 252, then
    // 1a2a, 1c2c, 2a1a, R*1b: mate is 256 plies below the root.
    let mut dag = ProofDag::new();
    let p0 = dag.add_attack(mv("R*1b"), ProofDag::MATED_ID);
    let q2 = dag.add_defend(vec![(mv("2a1a"), p0)]);
    let p1 = dag.add_attack(mv("1c2c"), q2);
    let mut id = dag.add_defend(vec![(mv("1a2a"), p1)]);
    for _ in 0..63 {
        id = wrap_defender_cycle(&mut dag, id);
    }
    dag.set_root(id);
    let encoded = encode(&root, &dag, 1_000_000).expect("256 plies below defender root fit");
    assert_eq!(encoded, text(&root, &dag));

    // 64 four-ply cycles to Q1 at depth 256, then 1a2a and R*2b: mate is
    // 258 plies below the root.
    let mut dag = ProofDag::new();
    let p1 = dag.add_attack(mv("R*2b"), ProofDag::MATED_ID);
    let mut id = dag.add_defend(vec![(mv("1a2a"), p1)]);
    for _ in 0..64 {
        id = wrap_defender_cycle(&mut dag, id);
    }
    dag.set_root(id);
    assert!(encode(&root, &dag, 1_000_000).is_none());
}

// The shared node in this proof is always the same position, so its text can
// be reused while building the unrolled file.
fn two_reply_text(root: &Board, cycles: usize) -> String {
    let mut body = String::from("A 4c4a\nD 0\n");
    for _ in 0..cycles {
        let mut next = String::with_capacity(33 + 2 * body.len());
        next.push_str("A 2c1c\nD 2\n");
        next.push_str("A 1c2c\nD 1\n");
        next.push_str(&body);
        next.push_str("A 1c2c\nD 1\n");
        next.push_str(&body);
        body = next;
    }
    format!("AYAZUME-1 {}\n{}", root.to_sfen(), body)
}

#[test]
fn shared_proof_over_16_mib_is_rejected() {
    let root = board(TWO_REPLY);
    let dag = two_reply_dag(19);
    let proof = two_reply_text(&root, 19);
    assert!(proof.len() > MAX_BYTES);
    assert!(proof.len() < 24 * 1024 * 1024);
    assert!(encode(&root, &dag, 10_000_000).is_none());
    assert!(decode(&root, &proof, 10_000_000).is_none());
}

#[test]
fn shared_proof_below_16_mib_is_accepted() {
    let root = board(TWO_REPLY);
    let dag = two_reply_dag(17);
    let proof = two_reply_text(&root, 17);
    assert!(proof.len() <= MAX_BYTES);
    assert!(encode(&root, &dag, 10_000_000).as_deref() == Some(proof.as_str()));
    let (decoded, bound) = decode(&root, &proof, 10_000_000).expect("below the byte limit");
    assert_eq!(decoded.len(), 7 * (1 << 17) - 5);
    assert_eq!(bound, 4 * 17 + 1);
}

#[test]
fn node_budget_is_exact_for_encode_and_decode() {
    let root = board(ONE_REPLY);
    let mut dag = ProofDag::new();
    let mate = dag.add_attack(mv("R*2b"), ProofDag::MATED_ID);
    let defend = dag.add_defend(vec![(mv("1a2a"), mate)]);
    let top = dag.add_attack(mv("2c1c"), defend);
    dag.set_root(top);
    let proof = text(&root, &dag);
    assert_eq!(dag.len(), 4);
    assert_eq!(proof.lines().count(), 5);

    assert!(encode(&root, &dag, 4).is_some());
    assert!(encode(&root, &dag, 3).is_none());
    let (_, bound) = decode(&root, &proof, 4).expect("exact node budget");
    assert_eq!(bound, 3);
    assert!(decode(&root, &proof, 3).is_none());
}
