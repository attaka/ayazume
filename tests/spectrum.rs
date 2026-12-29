use ayazume::{
    parse,
    pvs::{review, spectrum},
    Profile,
};
use rust_tsume::{
    board::Move,
    mudaai::verify_line_modulo,
    proof::{ProofDag, ProofDagNode, ProofId},
};

#[test]
fn scans_multiple_lengths_and_respects_limits() {
    let b = parse("7r1/9/9/9/8k/9/9/9/7R1 b 2PGB16p4l4n4s3gb 1", false).unwrap();
    // Two branches of the strategy, without a clock-dependent DFPN search.
    let mut dag = ProofDag::new();
    let mut replies = vec![];
    for suffix in [
        "L*2d P*1f 1e1f P*1g 1f1e G*2e",
        "1e1f P*1g 1f1g 3c4d+ L*2f P*1h 1g1h G*1i 1h1g 4d2f 2a2f L*1h",
    ] {
        let mut moves = suffix
            .split_whitespace()
            .map(|s| Move::from_usi(s).unwrap());
        let reply = moves.next().unwrap();
        let mut child = ProofDag::MATED_ID;
        for (i, mv) in moves.rev().enumerate() {
            child = if i % 2 == 0 {
                dag.add_attack(mv, child)
            } else {
                dag.add_defend(vec![(mv, child)])
            };
        }
        replies.push((reply, child));
    }
    let child = dag.add_defend(replies);
    dag.root = dag.add_attack(Move::from_usi("B*3c").unwrap(), child);
    let paths = spectrum(&b, &dag, 200000);
    assert!(paths.complete);
    assert_eq!(paths.lines.keys().copied().collect::<Vec<_>>(), [7, 13]);
    for (n, lines) in paths.lines {
        for l in lines {
            assert_eq!(n, l.len());
            assert!(verify_line_modulo(&b, &l));
            let end = l.iter().fold(b.clone(), |pos, &m| pos.apply(m));
            assert!(end.hand(b.turn).iter().all(|&n| n == 0));
        }
    }
    for limit in [0, 1, 2] {
        let partial = spectrum(&b, &dag, limit);
        assert!(!partial.complete);
        assert!(partial.visits <= limit);
        assert!(partial.lines.is_empty());
    }
}

#[test]
fn false_leaf_is_not_a_mate() {
    let b = parse("8k/9/9/7SB/9/9/9/9/9 b 2S 1", false).unwrap();
    let mut dag = ProofDag::new();
    dag.nodes.push(ProofDagNode::Attack {
        mv: Move::from_usi("S*1b").unwrap(),
        child: ProofDag::MATED_ID,
    });
    dag.root = ProofId(1);
    assert!(spectrum(&b, &dag, 500).lines.is_empty());
}

#[test]
fn shorter_bounds_include_the_defence_prefix() {
    let b = parse("5b+P2/5+B2k/9/9/6P2/7r1/9/9/9 b RGSP3g3s4n4l15p 1", false).unwrap();
    let pv = "S*2c 2f2c P*1c 1b1c G*1d 1c1b 1d2c 1b2c R*2d 2c1c R*1b 1c1b 2d2a+ 1b1c 4b2d";
    let r = review(&b, pv, None, 5000, Profile::MidV1, 3).unwrap();
    assert_eq!(r.shorter, r.reductions.len());
    assert!(r.reductions.contains(&(4, "1b1a".into(), 5)));
    for (ply, _, upper) in r.reductions {
        assert_eq!(ply % 2, 0);
        assert!(upper as usize > ply && upper < 15);
    }
}
