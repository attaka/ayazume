use ayazume::{
    parse,
    strict::{self, Strict},
    Generator, Outcome, Profile, Search, Solution,
};
const TAIL: &str = "7lk/9/7G1/6R2/9/9/9/9/9 b - 1";
const FIVE: &str = "7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
const MANY: &str = "8k/9/9/7SB/9/9/9/9/9 b 2S 1";

fn solve(s: &str, policy: Profile, h: u16) -> Solution {
    let root = parse(s, false).unwrap();
    let check = |g| Search::new(&root, policy, g, 200000).solve(&root, h).0;
    let staged = check(Generator::Staged);
    assert_eq!(staged, check(Generator::Eager));
    assert_eq!(staged, check(Generator::Replay));
    let Outcome::Found(sol) = staged else {
        panic!("expected exhaustive result")
    };
    sol
}

#[test]
fn no_prior_solution_needed() {
    let s = solve(FIVE, Profile::TailV1, 5);
    assert_eq!(s.length, 5);
    assert_eq!(s.lines.len(), 1);
    assert_eq!(s.class_keys().len(), 1);
    assert_eq!(s.lines[0].moves, ["G*2c", "2b1a", "3b2a+", "1a2a", "G*2b"]);
    assert_eq!(s, solve(FIVE, Profile::Strict, 5));
}
#[test]
fn hidden_tail_costs_no_display_plies() {
    let s = solve(TAIL, Profile::TailV1, 5);
    assert_eq!(s.length, 1);
    assert_eq!(s.lines.len(), 1);
    assert_eq!(s.lines[0].moves, ["3d1d"]);
    assert!(s.lines[0].hidden_tail);
    assert_eq!(s.lines[0].surplus, 0);
    let strict = solve(TAIL, Profile::Strict, 5);
    assert_eq!(strict.length, 5);
    assert!(strict.lines.iter().all(|l| l.surplus == 2));
    let b = parse(TAIL, false).unwrap();
    assert!(
        Search::new(&b, Profile::TailV1, Generator::Staged, 5000)
            .solve(&b, 1)
            .2
            > 0
    );
    let limited = parse(TAIL, true).unwrap();
    assert_ne!(b, limited);
    let (Outcome::Found(explicit), ..) =
        Search::new(&limited, Profile::Strict, Generator::Staged, 5000).solve(&limited, 1)
    else {
        panic!()
    };
    assert_eq!(explicit.length, 1);
}
#[test]
fn ties_are_kept() {
    let s = solve(MANY, Profile::TailV1, 5);
    assert_eq!(s.lines.len(), 20);
    assert_eq!(s.class_keys().len(), 16);
    assert!(s.attack_forks > 0 && s.defense_forks > 0 && s.shorter_replies > 0);
    assert!(s.lines.iter().any(|l| l.surplus > 0));
}
#[test]
fn stop_does_not_certify_a_partial_set() {
    let b = parse(FIVE, false).unwrap();
    let solve = |h, n| Search::new(&b, Profile::TailV1, Generator::Staged, n).solve(&b, h);
    assert_eq!(solve(3, 200000).0, Outcome::Beyond(3));
    assert_eq!(solve(5, 0).0, Outcome::Interrupted { exact_length: None });
    let n = solve(5, 200000).1;
    assert_eq!(
        solve(5, n - 1).0,
        Outcome::Interrupted {
            exact_length: Some(5)
        }
    );
}
#[test]
fn verified_frontend() {
    let b = parse(TAIL, false).unwrap();
    for staged in [true, false] {
        assert!(matches!(strict::search(&b,200000,staged),Strict::Upper(n) if n>=5));
    }
    let no = parse("8k/9/9/9/9/9/9/9/K8 b - 1", false).unwrap();
    assert_eq!(strict::search(&no, 5000, true), Strict::NoMate);
    assert_eq!(strict::search(&no, 0, true), Strict::Unknown);
}
#[test]
fn bad_diagrams_and_reverse_color() {
    for bad in [
        "8k+/9/9/9/9/9/9/9/9 b - 1",
        "8k/9/9/9/9/9/9/9/9 b 3 1",
        "8k/9/9/9/9/9/9/9/9 b 3R 1",
        "8k/9/8P/8P/9/9/9/9/9 b - 1",
    ] {
        assert!(parse(bad, false).is_err());
    }
    let s = solve("9/9/9/9/9/1n7/9/9/K8 w g 1", Profile::TailV1, 1);
    assert_eq!(s.lines[0].moves, ["G*9h"]);
}

#[test]
fn final_promotion_preserves_both_legal_lines() {
    let sfen = "7lk/9/6R2/6N2/9/9/9/9/9 b - 1";
    let root = parse(sfen, true).unwrap();
    let Outcome::Found(sol) = Search::new(&root, Profile::TailV1, Generator::Staged, 5000)
        .solve(&root, 1)
        .0
    else {
        panic!()
    };
    assert_eq!(sol.lines.len(), 2);
    assert_eq!(sol.lines[0].moves, ["3c1c"]);
    assert_eq!(sol.lines[1].moves, ["3c1c+"]);
    assert_eq!(sol.class_keys().len(), 1);
    let diagram = parse(sfen, false).unwrap();
    assert_eq!(
        Search::new(&diagram, Profile::TailV1, Generator::Staged, 5000)
            .solve(&diagram, 1)
            .0,
        Outcome::Beyond(1)
    );
}

#[test]
fn partitions_by_defense_and_preserves_paths() {
    let sol = solve(MANY, Profile::TailV1, 5);
    let forks = sol.forks();
    assert_eq!(forks.len() as u64, sol.defense_forks);
    assert!(forks.keys().all(|p| p.len() % 2 == 1));
    assert!(forks.values().all(|g| g.len() >= 2));
    let b = parse(MANY, false).unwrap();
    for (prefix, replies) in forks {
        let (Outcome::Found(local), ..) =
            Search::new(&b, Profile::TailV1, Generator::Replay, 200000)
                .after(&b, &prefix.join(" "), 5)
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(local.length, sol.length);
        assert_eq!(
            local.lines,
            sol.lines
                .iter()
                .filter(|l| l.moves.starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            local.lines.len(),
            replies.values().map(|r| r.clean + r.surplus).sum()
        );
    }
}
#[test]
fn explains_tail_hidden_terminal_on_fixed_prefix() {
    use ayazume::explain::{explain_tail, TailExplanation, TailNode};
    use rust_tsume::movegen::{in_check, legal_moves};

    let b = parse(TAIL, false).unwrap();
    let TailExplanation::Terminal { root, visits } = explain_tail(&b, "3d1d", 200000).unwrap()
    else {
        panic!("expected a TailV1 terminal certificate")
    };
    assert_eq!(root.defenses.len(), 14);
    assert!(root
        .defenses
        .iter()
        .any(|d| !d.terminal.defenses.is_empty()));

    let first = legal_moves(&b)
        .into_iter()
        .find(|m| m.to_usi() == "3d1d")
        .unwrap();
    let after = b.apply(first);
    fn check_node(
        board: &rust_tsume::board::Board,
        node: &TailNode,
        path: &mut Vec<rust_tsume::board::Board>,
    ) {
        let mut legal = legal_moves(board)
            .into_iter()
            .map(|m| m.to_usi())
            .collect::<Vec<_>>();
        legal.sort();
        let shown = node
            .defenses
            .iter()
            .map(|d| d.usi.clone())
            .collect::<Vec<_>>();
        assert_eq!(shown, legal);
        for d in &node.defenses {
            assert!(d.usi.contains('*'));
            let mv = legal_moves(board)
                .into_iter()
                .find(|m| m.to_usi() == d.usi)
                .unwrap();
            let after = board.apply(mv);
            assert!(!path.contains(&after));
            path.push(after.clone());
            let cap = legal_moves(&after)
                .into_iter()
                .find(|m| m.to_usi() == d.witness)
                .expect("legal checking capture");
            assert!(cap.from.is_some());
            assert_eq!(cap.to, mv.to);
            let child = after.apply(cap);
            assert!(in_check(&child, child.turn));
            assert!(!path.contains(&child));
            path.push(child.clone());
            check_node(&child, &d.terminal, path);
            path.pop();
            path.pop();
        }
    }
    let mut path = vec![b.clone(), after.clone()];
    check_node(&after, &root, &mut path);

    assert_eq!(
        explain_tail(&b, "3d1d", 0).unwrap(),
        TailExplanation::Unknown
    );
    assert_eq!(
        explain_tail(&b, "3d1d", visits - 1).unwrap(),
        TailExplanation::Unknown
    );
    assert!(explain_tail(&b, "3d3c", 500).is_err());
    assert_eq!(
        explain_tail(&parse(FIVE, false).unwrap(), "G*2c", 500).unwrap(),
        TailExplanation::NotTerminal
    );
}

#[test]
fn tail_explanation_rejects_a_repeated_prefix() {
    let b = parse("8k/9/9/7R1/9/9/9/9/9 b - 1", true).unwrap();
    let cycle = "2d1d 1a2a 1d2d 2a1a 2d1d";
    assert_eq!(
        ayazume::explain::explain_tail(&b, cycle, 500).unwrap_err(),
        "repeated position"
    );
}

#[test]
fn prefixes_and_cutoffs() {
    let b = parse(FIVE, false).unwrap();
    let run =
        |seq: &str, n| Search::new(&b, Profile::TailV1, Generator::Staged, n).after(&b, seq, 5);
    assert!(run("G*9i", 500).is_err());
    assert!(run("G*2c 2b2b", 500).is_err());
    assert!(matches!(
        run("G*2c", 0).unwrap().0,
        Outcome::Interrupted { .. }
    ));
    let Outcome::Found(s) = run("G*2c 2b1a", 10000).unwrap().0 else {
        panic!()
    };
    assert_eq!(s.length, 5);
    assert!(s.forks().is_empty());
}

#[test]
fn cache_keeps_all_lines_and_cutoffs() {
    for (sfen, prefix) in [(TAIL, ""), (FIVE, ""), (FIVE, "G*2c"), (MANY, "")] {
        let board = parse(sfen, false).unwrap();
        for policy in [Profile::TailV1, Profile::Strict] {
            let run = |cache, budget| {
                Search::new(&board, policy, Generator::Staged, budget)
                    .with_cache(cache)
                    .after(&board, prefix, 5)
                    .unwrap()
            };
            let (base, before, _) = run(false, 200000);
            let (cached, after, _) = run(true, 200000);
            assert_eq!(base, cached);
            assert!(after <= before);
            if sfen == FIVE && prefix.is_empty() {
                assert!(after < before);
            }
            assert!(matches!(run(true, 0).0, Outcome::Interrupted { .. }));
        }
    }
}

#[test]
fn pvs_matches_full_enumeration_at_every_defender_fork() {
    use std::collections::BTreeSet;
    let board = parse(MANY, false).unwrap();
    let all = solve(MANY, Profile::TailV1, 5);
    // Include seeds with surplus: only the clean alternatives may remain.
    for seed in &all.lines {
        let expected: BTreeSet<_> = all
            .lines
            .iter()
            .filter(|line| {
                let first = line.moves.iter().zip(&seed.moves).position(|(a, b)| a != b);
                line.surplus == 0 && first.is_none_or(|i| i % 2 == 1)
            })
            .map(|line| line.moves.clone())
            .collect();
        let set = ayazume::pvs::enumerate(&board, &seed.moves.join(" "), 200000).unwrap();
        assert!(set.complete);
        assert_eq!(set.plies, 5);
        assert_eq!(set.lines, expected);
    }
}

#[test]
fn pvs_budget_and_invalid_seed() {
    let b = parse(MANY, false).unwrap();
    let run = |pv, n| ayazume::pvs::enumerate(&b, pv, n);
    let seed = "S*1b 1a1b 1d2c+ 1b2a S*2b";
    let full = run(seed, 200000).unwrap();
    assert_eq!(full.lines.len(), 10);
    for n in [0, full.visits - 1] {
        let partial = run(seed, n).unwrap();
        assert!(!partial.complete);
        assert_eq!(partial.visits, n);
        assert!(partial.lines.is_subset(&full.lines));
    }
    assert!(run("S*1b", 500).is_err());
    assert!(run("S*1b 1a1b", 500).is_err());
    assert!(run("S*9i", 500).is_err());
}
