use ayazume::{parse, pvs::promotion_seeds};

#[test]
fn combines_early_promotions_without_promoting_twice() {
    let b = parse(
        "7r1/9/6B1p/5g1Pk/5+R1l1/8l/5P3/8S/9 b B3g3s4n2l15p 1",
        false,
    )
    .unwrap();
    let pv="B*3b 2a2c 3b2c 1d1e 2c1d+ 1e1d R*1e 1d1e 2d2c+ 1e2f 4e4f R*3f 3c4d 2f1e 4d3c+ 3f3c 4f1f 1e1f G*1g 1f1e L*1f";
    let lines = promotion_seeds(&b, pv).unwrap();
    assert_eq!(lines.len(), 3);
    assert!(lines
        .iter()
        .any(|l| l[2] == "3b2c+" && l[4] == "2c1d" && l[12] == "3c4d+" && l[14] == "4d3c"));
    assert!(promotion_seeds(&b, "B*3b").is_err());
}

#[test]
fn rejoin_on_final_check() {
    let b = parse(
        "9/4l2k1/3+p1+BP2/5B3/5p3/3L5/9/7p1/9 b LP2r4g4s4nl13p 1",
        false,
    )
    .unwrap();
    let pv="L*2g R*2d 2g2d 2b1c R*1a P*1b 2d2c+ 1c2c 1a2a+ L*2b 2a2b 2c2b L*2g R*2d 4c3b 2b1a 3b2a 1a2a 2g2d N*2c 2d2c N*2b 2c2b+ 2a2b 3c3b+ 2b3b R*3c 3b4a P*4b 4a4b N*5d 5b5d N*3d 4b5a 3c5c+ 6c5c 4d3c 5a4a 3c4b+";
    let lines = promotion_seeds(&b, pv).unwrap();
    assert!(lines.iter().any(|l| l[36] == "4d3c+" && l[38] == "3c4b"));
}

#[test]
fn terminal_choice_is_separate_from_defence_lines() {
    let sfen = "9/5n1+P1/4pP1P1/7kp/5G3/5S2P/2b3N2/9/9 b BN2r3g3sn4l12p 1";
    let pv="4f3e 2d3c 3e2d 3c2d B*6h R*4f 6h4f 2d3c 4f2d 3c2d R*4d B*3d 4d3d 4b3d B*4b N*3c N*3f 2d1c 3g2e 3c2e 4b2d";
    let run = |extra: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([sfen, "--pvs-from", pv, "--nodes", "100"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let base = run(&[]);
    let extended = run(&["--promotion-lines"]);
    assert!(extended.starts_with(&base));
    let field = |key: &str| -> u64 {
        extended
            .split_whitespace()
            .find_map(|s| s.strip_prefix(key))
            .unwrap()
            .parse()
            .unwrap()
    };
    assert_eq!(field("promotion_nodes="), 100);
    assert_eq!(
        field("total_with_promotions="),
        field("total_review_nodes=") + 100
    );
    assert!(!base.contains("attack-line"));
    // A terminal promotion is a valid candidate, but 100 nodes cannot
    // certify the earlier defences of this 21-ply line.
    assert!(extended.contains(&format!("attack-seed complete=false nodes=100 usi={pv}+")));
    assert!(!extended.contains("attack-line "));

    let mate = std::process::Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            "7lk/9/6R2/6N2/9/9/9/9/9 b - 1",
            "--explicit",
            "--pvs-from",
            "3c1c",
            "--promotion-lines",
            "--nodes",
            "100",
        ])
        .output()
        .unwrap();
    assert!(mate.status.success());
    let lines = String::from_utf8(mate.stdout).unwrap();
    assert!(lines.contains("pvs-line 3c1c\n"));
    assert!(lines.contains("attack-line 3c1c+\n"));
    assert!(!lines.contains("pvs-line 3c1c+"));
}

#[test]
fn rejects_unmerged_early_promotion() {
    let b = parse(
        "3B5/6+P2/4PS3/9/4+B1pnL/3G1Lk2/2p4pS/4S4/4S4 b P2r3g3n2l12p 1",
        false,
    )
    .unwrap();
    let pv="5h4g 3f4g 5e6e 4g3f 6a7b P*6c 7b6c P*5d 6c5d 3f4f 6e5e 4f4g 5d6e 4g3f P*3g 2e3g+ 6e5d 3f2e 4c3d 2e3d 5d4e 3d2e P*2f 2e1e 5e3c G*2d P*1f 1e1d 3c2d 1d2d 2f2e 2d2e G*1e";
    assert!(promotion_seeds(&b, pv).unwrap().is_empty());
}

#[test]
fn follows_early_promoted_rook_through_later_moves() {
    let b = parse("9/6S2/8k/9/9/9/9/9/K3R4 b - 1", true).unwrap();
    let pv = "5i5c 1c2b 5c2c 2b1a 2c1c+";
    let lines = promotion_seeds(&b, pv).unwrap();
    // The rook moves at plies 1, 3 and 5; the lines meet after 2c1c.
    let expected = "5i5c+ 1c2b 5c2c 2b1a 2c1c";
    assert!(lines.iter().any(|l| l.join(" ") == expected));
}
