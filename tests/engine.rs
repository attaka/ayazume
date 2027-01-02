use ayazume::{parse, price};
use std::process::Command;
const FIVE: &str = "7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
const BLOCK: &str = "7lk/9/7G1/6R2/9/9/9/9/9 b sg 1";

#[test]
fn history_cost_and_exhaustion() {
    let root = parse(BLOCK, false).unwrap();
    let full = price::bounds(&root, 5, 100000);
    assert_eq!((full.lower, full.upper), (4, Some(4)));
    let cut = price::bounds(&root, 5, 0);
    assert_eq!((cut.lower, cut.upper), (1, None));
}

#[test]
fn strategy_round_trip() {
    let path = std::env::temp_dir().join(format!("aya-{}-proof", std::process::id()));
    let file = path.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&[FIVE, "--proof", file, "--check", "3000", "--audit"]);
    assert!(output.status.success(), "{:?}", output);
    let log = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "proposal=Replayed plies=5 surplus=0 pv=G*2c 2b1a 3b2a+ 1a2a G*2b",
        "nominal_check=Complete",
        "audit=Matched",
        "enumeration=OneClass",
    ] {
        assert!(log.contains(expected), "{log}");
    }
    assert!(run(&[FIVE, "--verify", file]).status.success());
    let reused = run(&[FIVE, "--from-proof", file, "--pvs", "--level", "3"]);
    assert!(reused.status.success(), "{reused:?}");
    let log = String::from_utf8(reused.stdout).unwrap();
    assert!(
        log.contains("pvs=Complete target_plies=5 count=1 "),
        "{log}"
    );
    assert!(!run(&[BLOCK, "--from-proof", file, "--pvs"])
        .status
        .success());
    assert!(!run(&[BLOCK, "--verify", file]).status.success());
    assert!(!run(&[FIVE, "--verify", file, "--nodes", "1"])
        .status
        .success());
    let proof = std::fs::read_to_string(file).unwrap();
    for bad in [
        proof.replacen("D 1", "D 0", 1),
        proof.replace("G*2c", "P*9i"),
        format!("{proof}D 0\n"),
        proof.replace("D 0", ""),
    ] {
        std::fs::write(file, bad).unwrap();
        assert!(!run(&[FIVE, "--from-proof", file, "--proposal-only"])
            .status
            .success());
        assert!(!run(&[FIVE, "--verify", file]).status.success());
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn proposal_only_skips_enumeration_and_reports_proposal() {
    let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([FIVE, "--proposal-only", "--check", "3000"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "proposal=Replayed plies=5 surplus=0 pv=G*2c 2b1a 3b2a+ 1a2a G*2b",
        "nominal_check=Complete",
        "strict_dfpn=Upper(5)",
        "enumeration=Skipped",
    ] {
        assert!(log.contains(expected), "{log}");
    }
    for absent in [
        "visits=",
        "enumeration=OneClass",
        "candidate ",
        "equal_replies=",
    ] {
        assert!(!log.contains(absent), "{log}");
    }
}

#[test]
fn proposal_only_preserves_unknown_without_proof() {
    let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([FIVE, "--proposal-only", "--nodes", "0"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8(output.stdout).unwrap();
    assert!(log.contains("proposal=Unknown"), "{log}");
    assert!(log.contains("strict_dfpn=Unknown"), "{log}");
    assert!(log.contains("enumeration=Skipped"), "{log}");
    assert!(!log.contains("proposal=Replayed"), "{log}");
    assert!(!log.contains("visits="), "{log}");
}

#[test]
fn proposal_diagnosis_reports_stage_and_observed_stop_reason() {
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .arg(FIVE)
            .arg("--proposal-only")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let zero = run(&["--nodes", "0"]);
    assert!(zero.contains("proposal=Unknown"), "{zero}");
    assert!(
        zero.contains("proposal_stage=Setup proposal_reason=ZeroNodes"),
        "{zero}"
    );
    let no_time = run(&["--ms", "0"]);
    assert!(
        no_time.contains("proposal_stage=Setup proposal_reason=ZeroTime"),
        "{no_time}"
    );
    let nodes = run(&["--nodes", "1", "--ms", "10000"]);
    assert!(nodes.contains("proposal=Unknown"), "{nodes}");
    assert!(
        nodes.contains("proposal_stage=Search proposal_reason=NodeBudget proposal_search=Unknown"),
        "{nodes}"
    );
    assert!(
        nodes.contains("proposal_proof=Absent proposal_verify=Skipped"),
        "{nodes}"
    );
    let time = run(&["--nodes", "1000000", "--ms", "1"]);
    assert!(time.contains("proposal=Unknown"), "{time}");
    assert!(
        time.contains("proposal_stage=Search proposal_reason=Deadline proposal_search=Unknown"),
        "{time}"
    );
    let done = run(&[]);
    assert!(
        done.contains("proposal_stage=Complete proposal_reason=Complete proposal_search=Mate"),
        "{done}"
    );
    assert!(
        done.contains("proposal_proof=Present proposal_verify=Ok proposal_replay=Replayed"),
        "{done}"
    );
    assert!(!done.contains("visits="), "{done}");
}

#[test]
fn auto_nodes_spends_time_budget_instead_of_tiny_node_cap() {
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .arg(FIVE)
            .arg("--proposal-only")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let capped = run(&["--nodes", "1", "--ms", "10000"]);
    assert!(capped.contains("proposal=Unknown"), "{capped}");
    assert!(
        capped.contains("proposal_stage=Search proposal_reason=NodeBudget"),
        "{capped}"
    );
    let auto = run(&["--nodes", "1", "--ms", "10000", "--auto-nodes"]);
    assert!(auto.contains("proposal=Unknown"), "{auto}");
    // Time alone limits the search and the check of its proof; the line has
    // only the one node.
    assert!(
        auto.contains("proposal_stage=Proposal proposal_reason=NodeBudget")
            && auto.contains("proposal_verify=Ok"),
        "{auto}"
    );
    assert!(auto.contains("proposal_search=Mate"), "{auto}");
    assert!(!auto.contains("visits="), "{auto}");
    let enough = run(&["--nodes", "20", "--ms", "10000", "--auto-nodes"]);
    assert!(enough.contains("proposal=Replayed plies=5"), "{enough}");
    assert!(
        enough.contains("proposal_stage=Complete proposal_reason=Complete proposal_search=Mate"),
        "{enough}"
    );
    let zero = run(&["--nodes", "0", "--ms", "10000", "--auto-nodes"]);
    assert!(zero.contains("proposal=Unknown"), "{zero}");
    assert!(
        zero.contains("proposal_stage=Setup proposal_reason=ZeroNodes"),
        "{zero}"
    );
}

#[test]
fn proposal_only_rejects_incompatible_options() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        vec![FIVE, "--proposal-only", "--after", "G*2c"],
        vec![FIVE, "--proposal-only", "--audit"],
        vec![FIVE, "--proposal-only", "--strict"],
        vec![FIVE, "--proposal-only", "--compare-rules"],
        vec![FIVE, "--proposal-only", "--price"],
        vec![FIVE, "--proposal-only", "--verify", "missing.aya"],
        vec![FIVE, "--proposal-only", "--explain-tail"],
    ] {
        let output = run(&args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
    }
}

#[test]
fn tail_explanation_cli_is_opt_in_and_unknown_on_budget() {
    let run = |nodes: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([
                "7lk/9/7G1/6R2/9/9/9/9/9 b - 1",
                "--explain-tail",
                "--after",
                "3d1d",
                "--nodes",
                nodes,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let full = run("200000");
    assert!(full.contains("explanation=Terminal"));
    assert!(full.contains("defense=P*1b"));
    assert!(full.contains("defense=P*1c witness=1d1c"));
    let stopped = run("0");
    assert!(stopped.contains("explanation=Unknown"));
    assert!(!stopped.contains("defense="));
    assert!(!stopped.contains("witness="));
}

#[test]
fn rule_comparison_requires_two_completed_enumerations() {
    let run = |depth: &str, nodes: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([
                "7lk/9/7G1/6R2/9/9/9/9/9 b - 1",
                "--compare-rules",
                "--audit",
                "--max",
                depth,
                "--nodes",
                nodes,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let full = run("5", "200000");
    assert_eq!(full.matches("audit=Matched").count(), 2);
    assert!(full.contains("length=5 "));
    assert!(full.contains("length=1 lines=1 hidden_tail_lines=1"));
    assert!(full.contains("strict_minus_tail=4"));
    let shallow = run("1", "200000");
    assert!(shallow.contains("lower_exclusive=1"));
    assert!(shallow.contains("strict_minus_tail=Unknown"));
    let stopped = run("5", "0");
    assert_eq!(stopped.matches("reason=Budget").count(), 2);
    assert!(stopped.contains("strict_minus_tail=Unknown"));
}

#[test]
fn refinement_preserves_a_clean_line_and_rejects_missing_mode() {
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .arg(FIVE)
            .args(flags)
            .output()
            .unwrap()
    };
    assert!(!run(&["--refine-ms", "1"]).status.success());
    let output = run(&["--proposal-only", "--refine-ms", "10"]);
    assert!(output.status.success());
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(out.contains("refinement=Unneeded"));
    assert!(out.contains("proposal=Replayed plies=5 surplus=0"));
}

#[test]
fn pvs_modes_report_the_set_not_a_ranked_choice() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .arg(FIVE)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for out in [
        run(&["--pvs"]),
        run(&["--pvs-from", "G*2c 2b1a 3b2a+ 1a2a G*2b"]),
    ] {
        assert!(out.contains("pvs=Complete target_plies=5 count=1 "));
        assert!(out.contains("pvs-line G*2c 2b1a 3b2a+ 1a2a G*2b"));
    }
    assert!(run(&["--pvs", "--nodes", "0"]).contains("pvs=Unknown"));
}

#[test]
fn why_defense_compares_drops_without_claiming_unknown_is_unique() {
    // Reduced diagram with an extra remote pawn, for a pawn-drop-mate trap.
    let sfen = "9/4n3s/2r4pg/6P1n/4B+RN1k/6p2/8S/9/P8 b Pb3g2sn4l13p 1";
    let run = |defense, n| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([
                sfen,
                "--after",
                "3e4c",
                "--why-defense",
                defense,
                "--max",
                "5",
                "--nodes",
                n,
            ])
            .output()
            .unwrap()
    };
    let report = run("B*3e", "10000");
    assert!(report.status.success(), "{report:?}");
    let text = String::from_utf8(report.stdout).unwrap();
    for expected in [
        "11通り",
        "5手以内の詰みを防ぐ唯一",
        "打歩詰",
        "2四",
        "角を打つ一手詰はありません",
        "▲2七桂打",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    let limited = String::from_utf8(run("B*3e", "0").stdout).unwrap();
    assert!(limited.contains("未確定"));
    assert!(!limited.contains("唯一"));
    assert!(!run("P*3e", "10000").status.success());
}

#[test]
fn proof_first_respects_limits() {
    for (ms, expected) in [("3000", "proposal=Replayed"), ("0", "strict_dfpn=Unknown")] {
        let output = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([
                FIVE,
                "--proposal-only",
                "--proof-first",
                "--auto-nodes",
                "--ms",
                ms,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let log = String::from_utf8(output.stdout).unwrap();
        assert!(log.contains(expected), "{log}");
    }
}

#[test]
fn threads_are_for_the_proof() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([FIVE, "--proposal-only"])
            .args(args)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    };
    for threads in ["1", "3"] {
        let (ok, log) = run(&["--proof-first", "--threads", threads]);
        assert!(ok && log.contains("proposal=Replayed plies=5 "), "{log}");
    }
    for bad in [
        &["--threads", "2"][..],
        &["--proof-first", "--threads", "0"],
        &["--proof-first", "--threads", "many"],
    ] {
        assert!(!run(bad).0, "{bad:?}");
    }
}

#[test]
fn proof_dag_clean_path_shortens_tailv1_proposal() {
    // The strict mate takes 9 plies and leaves a piece over, but its proof
    // also contains the clean 7-ply line.
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            "2l6/3RS4/B1nSp4/3k1+p3/9/1s2P4/9/9/9 b RSb4g3n3l15p 1",
            "--proposal-only",
            "--auto-nodes",
            "--proof-first",
            "--nodes",
            "2000000",
            "--ms",
            "12000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(
        log.contains("proposal=Replayed plies=7 surplus=0 pv=S*6e 7c6e R*9d B*8d 6c7d 8d6b 7d6c+"),
        "{log}"
    );
    assert!(log.contains("strict_dfpn=Upper(9)"), "{log}");
}

#[test]
fn z003_finds_and_keeps_the_official_line() {
    // The strict minimum is 19 plies; the official solution is the 17-ply
    // TailV1 line, whichever strict mate the search meets first.
    const Z003: &str = "7r1/9/9/9/8k/9/9/9/7R1 b BG2Pb3g4s4n4l16p 1";
    const LINE: &str =
        "B*3c L*2d P*1f 1e1f P*1g 1f1g 3c4d+ 1g1f 4d3d 1f1g 3d3e 1g1f G*1g 1f1e 3e2d 2a2d L*1f";
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            Z003,
            "--proposal-only",
            "--auto-nodes",
            "--proof-first",
            "--nodes",
            "2000000",
            "--ms",
            "12000",
            "--exact-ms",
            "10000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(log.contains("line_length_relation="), "{log}");
    assert!(
        log.contains(&format!("proposal=Replayed plies=17 surplus=0 pv={LINE}")),
        "{log}"
    );

    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            Z003,
            "--mid",
            "--pvs-from",
            LINE,
            "--level",
            "3",
            "--nodes",
            "2000000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(
        log.contains("pvs=Complete target_plies=17 count=1 "),
        "{log}"
    );
    assert!(log.contains(&format!("pvs-line {LINE}\n")), "{log}");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn time_for_the_length_goes_to_a_search_that_has_found_nothing() {
    // z005: the main search needs several times these 200 ms.
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            "+P+n1g1+Pp+P1/2gg+p+s+pLn/1gppP1S+Pp/1+s+PPSPPPk/N1L2N+PL1/6L1+P/9/9/9 b 2r2b 1",
            "--proposal-only",
            "--auto-nodes",
            "--proof-first",
            "--nodes",
            "2000000",
            "--ms",
            "200",
            "--exact-ms",
            "5000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(log.contains("proposal_search=Mate"), "{log}");
    assert!(log.contains("proposal=Replayed plies=103"), "{log}");
}

#[test]
fn clean_path_is_not_shortened_past_a_longer_defence() {
    // z082: the proof also contains a clean 7-ply path, but a defence
    // before its end lasts until the published 9 plies.
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args([
            "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1",
            "--proposal-only",
            "--auto-nodes",
            "--proof-first",
            "--nodes",
            "2000000",
            "--ms",
            "12000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(
        log.contains(
            "proposal=Replayed plies=9 surplus=0 pv=R*3f 3c3f B*3d 5f4f 6g4g 4f4g G*4h 4g4f 5i6h"
        ),
        "{log}"
    );
}

#[test]
fn shorter_proof_changes_both_display_and_enumeration() {
    let root = "8k/9/7R1/9/9/9/9/9/9 b G 1";
    let path = std::env::temp_dir().join(format!("aya-{}-short", std::process::id()));
    std::fs::write(
        &path,
        format!("AYAZUME-1 {root}\nA G*2a\nD 1\nA 2a2b\nD 0\n"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([root, "--explicit", "--pvs", "--from-proof"])
            .arg(&path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let original = run(&[]);
    assert!(
        original.contains("plies=3 surplus=0 pv=G*2a 1a1b 2a2b"),
        "{original}"
    );
    let revised = run(&["--shorten-ms", "3000"]);
    assert!(
        revised.contains("shortened=true previous_upper=3 strict_upper=1"),
        "{revised}"
    );
    assert!(revised.contains("plies=1 surplus=0 pv=G*2b"), "{revised}");
    assert!(
        revised.contains("pvs=Complete target_plies=1 count=1 "),
        "{revised}"
    );
    assert!(revised.contains("pvs-line G*2b\n"));
    assert!(revised.contains("strict_dfpn=Upper(1)"));
    std::fs::remove_file(path).unwrap();
}
