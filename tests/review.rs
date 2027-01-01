use ayazume::{
    parse,
    pvs::{enumerate_profile, review},
    Generator, Outcome, Profile, Search,
};
use std::process::Command;
const MANY: &str = "8k/9/9/7SB/9/9/9/9/9 b 2S 1";
const SEED: &str = "S*1b 1a1b 1d2c+ 1b2a S*2b";

#[test]
fn completed_review_matches_every_fork_in_legacy_enumeration() {
    let root = parse(MANY, false).unwrap();
    for policy in [Profile::TailV1, Profile::MidV1] {
        let Outcome::Found(s) = Search::new(&root, policy, Generator::Replay, 500000)
            .solve(&root, 5)
            .0
        else {
            panic!()
        };
        for line in s.lines {
            let seq = line.moves.join(" ");
            let original = enumerate_profile(&root, &seq, 200000, policy).unwrap();
            assert!(original.complete);
            for level in [1, 3, 50] {
                let r = review(&root, &seq, None, 200000, policy, level).unwrap();
                assert!(r.pvs.complete);
                assert_eq!(r.unresolved, 0);
                assert!(r.pending.is_empty());
                assert_eq!(r.pvs.lines, original.lines);
            }
        }
    }
}

#[test]
fn round_limits_are_shared_and_incomplete_lines_are_not_certified() {
    let b = parse(MANY, false).unwrap();
    let p = Profile::TailV1;
    let complete = enumerate_profile(&b, SEED, 200000, p).unwrap();
    for n in [0, 1, 5, 20, 50, 100, 500] {
        let r = review(&b, SEED, None, n, p, 3).unwrap();
        assert_eq!(r.unresolved, r.unfinished.len());
        for fork in &r.unfinished {
            assert!(fork.ply == 2 || fork.ply == 4);
            if fork.reply == SEED.split_whitespace().nth(fork.ply - 1).unwrap() {
                let prefix = SEED
                    .split_whitespace()
                    .take(fork.ply)
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                assert!(!r.pvs.lines.iter().any(|l| l.starts_with(&prefix)));
            }
            assert!(fork.total_limit as usize > fork.ply);
            assert_eq!(fork.total_limit < 5, fork.stage == "Shorten");
            assert!(fork.total_limit <= 5);
        }
        assert!(r.pvs.visits <= n);
        // A late cheap sibling must not strand budget that an unresolved
        // defence can still use in the last round.
        assert!(r.pvs.complete || r.pvs.visits == n, "budget={n}");
        assert!(r.rounds <= 3);
        assert!(r.pvs.lines.is_subset(&complete.lines));
        assert_eq!(r.pvs.complete, r.unresolved == 0);
        if r.pvs.complete {
            assert_eq!(r.pvs.lines, complete.lines)
        }
        if n == 0 {
            assert!(!r.pvs.complete);
            assert_eq!(r.rounds, 0);
        }
    }
    for level in [0, 51] {
        assert!(review(&b, SEED, None, 200000, p, level).is_err());
    }
    assert!(review(&b, "S*1b", None, 200000, p, 3).is_err());
}

#[test]
fn mid_review_retries_keep_ordered_search_results_sound() {
    // MidV1 uses ordered checking/evasion generation and carries proven move
    // choices across retry rounds. Every budget must still yield a subset of
    // exhaustive lines and the exact set once complete.
    let root = parse(MANY, false).unwrap();
    let policy = Profile::MidV1;
    let exact = enumerate_profile(&root, SEED, 200000, policy).unwrap();
    assert!(exact.complete);
    for n in [0, 1, 5, 20, 50, 100, 500, 200000] {
        let r = review(&root, SEED, None, n, policy, 3).unwrap();
        assert!(r.pvs.visits <= n);
        // A late cheap sibling must not strand budget that an unresolved
        // defence can still use in the last round.
        assert!(r.pvs.complete || r.pvs.visits == n, "budget={n}");
        assert_eq!(r.pvs.complete, r.unresolved == 0);
        assert!(r.pvs.lines.is_subset(&exact.lines));
        if r.pvs.complete {
            assert_eq!(r.pvs.lines, exact.lines);
        }
    }
}

#[test]
fn cli_level_zero_preserves_output() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([MANY, "--pvs-from", SEED])
            .args(args)
            .output()
            .unwrap()
    };
    let base = run(&[]);
    assert!(base.status.success());
    assert_eq!(base.stdout, run(&["--level", "0"]).stdout);
    let r = run(&["--level", "3", "--nodes", "200000"]);
    assert!(r.status.success());
    let s = String::from_utf8(r.stdout).unwrap();
    assert!(
        s.contains("pvs=Complete target_plies=5 count=2 twins=1 "),
        "{s}"
    );
    // The attacker drops on either square after 1b1a. That is one variation.
    assert!(s.contains("pvs-line S*1b 1a1b 1d2c+ 1b1a S*1b\n"), "{s}");
    assert!(s.contains("pvs-twin S*1b 1a1b 1d2c+ 1b1a S*2b\n"), "{s}");
    assert!(s.contains("unresolved_forks=0"));
    assert!(!run(&["--level", "51"]).status.success());
}

#[test]
fn strategy_witnesses_cannot_add_uncertified_lines_to_the_set() {
    let root = parse(MANY, false).unwrap();
    let mate = ayazume::compose::derive(&root, 200000, true, 10000, 0).unwrap();
    let seed = mate
        .proposal
        .unwrap()
        .line
        .iter()
        .map(|m| m.to_usi())
        .collect::<Vec<_>>()
        .join(" ");
    let exact = enumerate_profile(&root, &seed, 200000, Profile::TailV1).unwrap();
    let run = |n| {
        review(
            &root,
            &seed,
            Some(&ayazume::pvs::StrategyLines::scan(
                &root,
                &mate.strategy,
                5,
                n,
            )),
            n,
            Profile::TailV1,
            3,
        )
        .unwrap()
    };
    let limited = run(0);
    assert_eq!(limited.scan_complete, Some(false));
    assert!(!limited.pvs.complete);
    assert!(limited.pending.is_empty());
    let done = run(200000);
    assert_eq!(done.scan_complete, Some(true));
    assert!(done.pvs.complete);
    assert_eq!(done.pvs.lines, exact.lines);
    assert!(done.pending.is_empty());
}

#[test]
fn rebuild_uses_the_proof_but_preserves_other_defences() {
    use ayazume::{compose, pvs::StrategyLines};
    use rust_tsume::{
        board::Move,
        control::Control,
        proof::{check_proof_dag, ProofDag},
    };
    let b = parse(MANY, false).unwrap();
    let mv = |s: &str| Move::from_usi(s).unwrap();
    let mut d = ProofDag::new();
    let a = d.add_attack(mv("S*1b"), ProofDag::MATED_ID);
    let c = d.add_attack(mv("S*2b"), ProofDag::MATED_ID);
    let left = d.add_defend(vec![(mv("1b1a"), a), (mv("1b2a"), c)]);
    let left = d.add_attack(mv("1d2c+"), left);
    let right = d.add_attack(mv("2c3b+"), ProofDag::MATED_ID);
    let right = d.add_defend(vec![(mv("2b3a"), right)]);
    let right = d.add_attack(mv("S*2c"), right);
    let children = d.add_defend(vec![(mv("1a1b"), left), (mv("1a2b"), right)]);
    let root = d.add_attack(mv("S*1b"), children);
    d.set_root(root);
    assert!(check_proof_dag(&b, &d));
    let seq = "S*1b 1a2b S*2c 2b3a 2c3b+";
    let moves = seq.split_whitespace().map(mv).collect::<Vec<_>>();
    let mut p = compose::propose(&b, &moves, &mut Control::unlimited(), 0).unwrap();
    let mut scan = StrategyLines::scan(&b, &d, 5, 200000);
    assert!(!scan.rebuild(&mut p, 3, 0, 0));
    assert_eq!(p.line, moves);
    assert!(scan.rebuild(&mut p, 3, 200000, 0));
    assert_eq!(p.line[1], mv("1a1b"));
    assert!(scan.probes >= 2);
    assert_eq!(scan.comparisons.len(), 2);
    assert!(scan.comparisons.iter().all(|c| c.ply == 2
        && c.limit == 1
        && c.verdict == rust_tsume::shortest::StrictBoundedVerdict::DisprovenWithin));
    let new = p
        .line
        .iter()
        .map(Move::to_usi)
        .collect::<Vec<_>>()
        .join(" ");
    // A completed proof scan with no remaining review budget gives hints only.
    let limited = review(&b, &new, Some(&scan), scan.visits, Profile::TailV1, 3).unwrap();
    assert!(limited.pending.iter().any(|l| l.join(" ") == seq));
    assert!(limited.pending.is_disjoint(&limited.pvs.lines));
    assert!(limited.pvs.lines.is_empty());
    // Exercise the transition from hint to confirmed variation. Compare
    // against full enumeration without DAG hints under the same rules.
    for policy in [Profile::TailV1, Profile::MidV1] {
        let exact = enumerate_profile(&b, &new, 200000, policy).unwrap();
        assert!(exact.complete);
        for extra in [0, 1, 8, 64, 512, 4096, 200000] {
            let cap = scan.visits + extra;
            let run = review(&b, &new, Some(&scan), cap, policy, 3).unwrap();
            let case = format!("profile={policy:?} budget={cap} extra={extra}");
            assert!(run.pvs.visits <= cap, "{case}: exceeded budget");
            assert!(
                run.pending.is_disjoint(&run.pvs.lines),
                "{case}: a pending path cannot also be a PV"
            );
            assert!(
                run.pvs.lines.is_subset(&exact.lines),
                "{case}: proof hints added an unverified path"
            );
            if run.pvs.complete {
                assert!(
                    run.pending.is_empty(),
                    "{case}: complete with pending paths"
                );
                assert_eq!(run.pvs.lines, exact.lines, "{case}: missing variations");
            }
        }
    }
    let r = review(&b, &new, Some(&scan), 200000, Profile::TailV1, 3).unwrap();
    assert!(r.pvs.complete);
    // 2d2c+ mates 1a2b in the same five plies and always keeps a silver.
    assert!(!r.pvs.lines.iter().any(|l| l.join(" ") == seq));
    assert!(r.pvs.visits <= 200000);
}

#[test]
fn retry_is_opt_in_and_does_not_expand_review_budget() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([MANY, "--pvs", "--mid", "--level", "3", "--nodes", "1"])
            .args(args)
            .output()
            .unwrap()
    };
    let first = run(&[]);
    assert!(String::from_utf8(first.stdout)
        .unwrap()
        .contains("proposal=Unknown"));
    let next = run(&["--retry", "200000", "10000"]);
    assert!(next.status.success());
    let s = String::from_utf8(next.stdout).unwrap();
    assert!(s.contains("retry_recovered=true"), "{s}");
    assert!(
        s.contains("first_stage=Search first_reason=NodeBudget"),
        "{s}"
    );
    assert!(
        s.contains("retry_stage=Complete retry_reason=Complete"),
        "{s}"
    );
    assert!(
        s.contains("proposal_stage=Complete proposal_reason=Complete"),
        "{s}"
    );
    assert!(s.contains("pvs_nodes=1\n"), "{s}");
    assert!(!run(&["--retry", "0", "1"]).status.success());
}

#[test]
fn immediate_recapture_can_rejoin_a_promoted_proof_line() {
    use ayazume::{compose, pvs::StrategyLines};
    use rust_tsume::{board::Move, control::Control, proof::ProofDag};
    // Three-ply suffix from the z204 comparison.
    let b = parse(
        "1R7/4+b4/3+L1l3/+p1k1S4/6+b+R1/1L6K/3S5/9/9 b 17pl4n2s4g 1",
        false,
    )
    .unwrap();
    let mv = |s: &str| Move::from_usi(s).unwrap();
    let mut d = ProofDag::new();
    let finish = d.add_attack(mv("2e6e"), ProofDag::MATED_ID);
    let reply = d.add_defend(vec![(mv("3e7a"), finish)]);
    let root = d.add_attack(mv("8a7a+"), reply);
    d.set_root(root);
    let raw = [mv("8a7a"), mv("3e7a"), mv("2e6e")];
    let mut p = compose::propose(&b, &raw, &mut Control::unlimited(), 0).unwrap();
    let mut scan = StrategyLines::scan(&b, &d, 3, 200000);
    assert_eq!(scan.reconsider(&d, 3, &mut p, 0, 0), None);
    assert_eq!(p.line, raw);
    assert_eq!(
        scan.reconsider(&d, 3, &mut p, 200000, 0),
        Some("PromotionRejoin")
    );
    assert_eq!(p.line[0], mv("8a7a+"));
    assert_eq!(p.line[1..], raw[1..]);
    assert!(scan.visits <= 100000);
}

#[test]
fn shorter_tail_requires_a_completed_search_and_keeps_equal_defences() {
    use ayazume::{compose::Proposal, pvs::StrategyLines};
    use rust_tsume::{board::Move, proof::ProofDag};

    let b = parse("4+B2n1/8k/9/6ppB/9/7P1/9/9/9 b 2R4g4s3n4l15p 1", false).unwrap();
    let moves = |s: &str| {
        s.split_whitespace()
            .map(|m| Move::from_usi(m).unwrap())
            .collect::<Vec<_>>()
    };
    let long = moves(
        "R*3b N*2b 1d2c+ 1b2c R*4c L*3c 3b3c+ 2a3c 5a3c 2c1b 3c2c 1b1a L*1b 1a2a 4c4a B*3a N*1c",
    );
    let short = "R*3b N*2b 1d2c+ 1b2c R*4c 2c1b 3b2b+ 1b2b N*1d 2b1a 4c1c+ 2a1c 5a3c 1a2a 3c2b";
    // Supply just the hint path. The minimax search must independently
    // cover all legal replies after R*4c, including L*3c.
    let mut dag = ProofDag::new();
    for (i, m) in moves(short).into_iter().enumerate().rev() {
        dag.root = if i % 2 == 0 {
            dag.add_attack(m, dag.root)
        } else {
            dag.add_defend(vec![(m, dag.root)])
        };
    }
    let mut p = Proposal {
        line: long.clone(),
        surplus: 0,
        check: None,
    };
    let mut scan = StrategyLines::scan(&b, &dag, long.len(), 500000);
    assert_eq!(scan.shorten_tail(&dag, &mut p, 20000, 0), None);
    assert_eq!(p.line, long);
    assert_eq!(scan.shorten_tail(&dag, &mut p, 500000, 0), Some(5));
    assert_eq!(p.line, moves(short));
    let r = review(&b, short, Some(&scan), scan.visits, Profile::MidV1, 3).unwrap();
    assert!(!r.pvs.complete);
    assert!(r.pvs.lines.is_empty());
    let r = review(
        &b,
        short,
        Some(&scan),
        scan.visits + 2_000_000,
        Profile::MidV1,
        3,
    )
    .unwrap();
    assert!(r.pvs.lines.iter().any(|l| l[13] == "1a1b"));
    assert!(r.pvs.lines.iter().all(|l| l.len() == 15 && l[5] == "2c1b"));
}

#[test]
fn replayed_attacker_promotion_does_not_enter_defence_pvs() {
    let root = parse(
        "1R7/4+b4/3+L1l3/+p1k1S4/6+b+R1/1L6K/3S5/9/9 b 17pl4n2s4g 1",
        false,
    )
    .unwrap();
    let seed = "8a7a 3e7a 2e6e";
    for policy in [Profile::TailV1, Profile::MidV1] {
        let result = review(&root, seed, None, 0, policy, 3).unwrap();
        assert!(!result.pvs.complete);
        assert_eq!(result.pvs.visits, 0);
        assert!(result.pvs.lines.is_empty());
        let checked = review(&root, seed, None, 200000, policy, 3).unwrap();
        assert!(!checked.pvs.lines.iter().any(|l| l[0] == "8a7a+"));
    }
}

#[test]
fn z082_reports_the_defence_outlasting_a_saved_seven_ply_line() {
    for level in ["0", "3"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ayazume"));
        cmd.args([
            "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1",
            "--mid2",
            "--pvs-from",
            "R*3f 3c3f B*3d 5f4f 6g4g 4f3e G*2e",
            "--nodes",
            "2000000",
        ]);
        if level != "0" {
            cmd.args(["--level", level]);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let log = String::from_utf8(out.stdout).unwrap();
        assert!(
            log.contains("overrun-fork ply=6 reply=4f4g result=Outlasts"),
            "{log}"
        );
        assert!(
            log.contains("longer-fork ply=6 reply=4f4g over=2 surplus=Avoidable"),
            "{log}"
        );
    }
}

#[test]
fn z189_escape_does_not_imply_a_longer_mate() {
    use rust_tsume::movegen::{in_check, legal_moves};

    let sfen = "+P2n+P1s+pl/+P1+p1ssP1+p/1+R1+P1+ppP1/1P1PN3N/1pg+P+P2+p+B/+Pg1L5/N4+lS2/2G+R5/3G1LkB1 b - 1";
    let mut b = parse(sfen, false).unwrap();
    for token in ["3g4h", "3i2i"] {
        let mv = legal_moves(&b)
            .into_iter()
            .find(|m| m.to_usi() == token)
            .unwrap();
        b = b.apply(mv);
    }
    assert!(legal_moves(&b)
        .into_iter()
        .all(|m| !in_check(&b.apply(m), b.turn.opp())));

    for profile in ["--mid2", "--mid3", "--exact"] {
        let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args([
                sfen,
                profile,
                "--pvs-from",
                "3g4h 3i4i 6h5i",
                "--nodes",
                "50000",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let log = String::from_utf8(out.stdout).unwrap();
        let field = |name: &str| -> u64 {
            log.split_whitespace()
                .find_map(|word| word.strip_prefix(name))
                .unwrap()
                .parse()
                .unwrap()
        };
        let extra: u64 = log
            .lines()
            .filter(|line| line.starts_with("overrun-fork "))
            .map(|line| {
                line.split_once(" nodes=")
                    .unwrap()
                    .1
                    .parse::<u64>()
                    .unwrap()
            })
            .sum();
        assert_eq!(field("overrun_nodes="), extra);
        assert_eq!(field("total_review_nodes="), field("pvs_nodes=") + extra);
        if profile == "--exact" {
            assert!(extra > 0);
        }
        assert!(log.contains("longer-fork ply=2 reply=3i2i over=Beyond2　指定手数に2手足しても詰みを強制できない"), "{log}");
    }
}

#[test]
fn same_budget_retry_does_not_repeat_the_exhausted_tree() {
    // z056 reaches a verified strict proof only with the wider margin here.
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .env("RT_TT_MB", "64")
        .args([
            "4+B2n1/8k/9/6ppB/9/7P1/9/9/9 b 2R4g4s3n4l15p 1",
            "--proof-first",
            "--pvs",
            "--nodes",
            "14000",
            "--ms",
            "60000",
            "--retry",
            "14000",
            "60000",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(log.contains("first_reason=NodeBudget"), "{log}");
    assert!(
        log.contains("retry_recovered=true retry_wide=true"),
        "{log}"
    );
    assert!(log.contains("retry_verify=Ok"), "{log}");
}
