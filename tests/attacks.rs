//! The attacker's equal choices are grouped apart from the defender's replies.
use ayazume::{parse, Generator, Outcome, Profile, Search, Solution};
use rust_tsume::{
    board::Board,
    movegen::{in_check, legal_moves},
};
use std::collections::BTreeSet;

const MANY: &str = "8k/9/9/7SB/9/9/9/9/9 b 2S 1";
const FIVE: &str = "7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";

fn solve(root: &Board, max: u16) -> Solution {
    match Search::new(root, Profile::TailV1, Generator::Replay, 500000)
        .solve(root, max)
        .0
    {
        Outcome::Found(s) => s,
        other => panic!("{other:?}"),
    }
}

#[test]
fn lists_every_optimal_check_at_each_choice() {
    let root = parse(MANY, false).unwrap();
    let sol = solve(&root, 5);
    let forks = sol.attacks();
    assert_eq!(forks.len() as u64, sol.attack_forks);

    // Judge every legal check again, at every position an optimal line reaches.
    let nodes: BTreeSet<_> = sol
        .lines
        .iter()
        .flat_map(|l| (0..l.moves.len()).step_by(2).map(|i| l.moves[..i].to_vec()))
        .collect();
    for prefix in nodes {
        let mut b = root.clone();
        for usi in &prefix {
            let m = legal_moves(&b).into_iter().find(|m| m.to_usi() == *usi);
            b = b.apply(m.unwrap());
        }
        let mut best = BTreeSet::new();
        for m in legal_moves(&b) {
            let child = b.apply(m);
            if !in_check(&child, child.turn) {
                continue;
            }
            let line = format!("{} {}", prefix.join(" "), m.to_usi());
            match Search::new(&root, Profile::TailV1, Generator::Replay, 200000)
                .after(&root, &line, sol.length)
            {
                Ok((Outcome::Found(_), ..)) => {
                    best.insert(m.to_usi());
                }
                Ok((Outcome::Beyond(_), ..)) => {}
                // A check back into an earlier position fails.
                other => assert_eq!(other.unwrap_err(), "repeated position"),
            }
        }
        match forks.get(&prefix) {
            Some(fork) => assert_eq!(fork.moves.keys().cloned().collect::<BTreeSet<_>>(), best),
            None => assert_eq!(best.len(), 1, "{prefix:?}"),
        }
    }
}

#[test]
fn counts_the_lines_behind_each_choice() {
    let sol = solve(&parse(MANY, false).unwrap(), 5);
    for (prefix, fork) in sol.attacks() {
        assert_eq!(prefix.len() % 2, 0);
        for (usi, count) in &fork.moves {
            let mut start = prefix.clone();
            start.push(usi.clone());
            let lines: Vec<_> = sol
                .lines
                .iter()
                .filter(|l| l.moves.starts_with(&start))
                .collect();
            assert_eq!(count.clean + count.surplus, lines.len());
            assert_eq!(count.clean, lines.iter().filter(|l| l.surplus == 0).count());
            assert_eq!(count.hidden, lines.iter().filter(|l| l.hidden_tail).count());
        }
    }
}

#[test]
fn tells_a_free_promotion_from_another_solution() {
    // Only the promotion of the last move differs.
    let root = parse("7lk/9/6R2/6N2/9/9/9/9/9 b - 1", true).unwrap();
    let forks = solve(&root, 1).attacks();
    assert_eq!(forks.len(), 1);
    let fork = &forks[&vec![]];
    assert!(fork.moves.keys().eq(["3c1c", "3c1c+"]));
    assert!(fork.promotion_only);

    // Here another piece or a drop can go to the same square.
    let forks = solve(&parse(MANY, false).unwrap(), 5).attacks();
    let at = |line: &str| {
        let prefix: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        let fork = &forks[&prefix];
        (
            fork.moves.keys().cloned().collect::<Vec<_>>().join(" "),
            fork.promotion_only,
        )
    };
    assert_eq!(at("S*1b 1a1b"), ("1d2c+ 2d2c+".into(), false));
    assert_eq!(at("S*1b 1a2b"), ("1b2c 1b2c+ 2d2c+ S*2c".into(), false));
}

#[test]
fn a_forced_attack_has_no_choices() {
    let sol = solve(&parse(FIVE, false).unwrap(), 5);
    assert!(sol.attacks().is_empty());
}
