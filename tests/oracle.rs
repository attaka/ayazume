//! Small-position oracle. Only the board and legal move primitives are shared.
//! No engine search, transposition table, history hints or tail discounts.
use ayazume::{parse, pvs::review, Generator, Outcome, Profile, Search};
use rust_tsume::{
    board::Board,
    movegen::{in_check, legal_moves},
    piece::Color,
};
use std::collections::BTreeSet;

type Lines = BTreeSet<(Vec<String>, u16)>;

// None means no forced mate within the remaining horizon, not a global disproof.
fn minimax(b: &Board, attacker: Color, left: usize, path: &mut Vec<Board>) -> Option<Lines> {
    if path.contains(b) {
        return None;
    }
    let attack = b.turn == attacker;
    let moves = legal_moves(b);
    if !attack && moves.is_empty() && in_check(b, b.turn) {
        let extra = b.hand(attacker).iter().map(|&n| u16::from(n)).sum();
        return Some(BTreeSet::from([(vec![], extra)]));
    }
    if left == 0 {
        return None;
    }
    path.push(b.clone());
    let mut best = Lines::new();
    for m in moves {
        let child = b.apply(m);
        if attack && !in_check(&child, child.turn) {
            continue;
        }
        let Some(lines) = minimax(&child, attacker, left - 1, path) else {
            if attack {
                continue;
            }
            path.pop();
            return None; // A single escape refutes this check.
        };
        let length = lines.first().unwrap().0.len() + 1;
        if let Some((old, _)) = best.first() {
            if length != old.len() {
                if (length < old.len()) != attack {
                    continue;
                }
                best.clear();
            }
        }
        for (mut line, extra) in lines {
            line.insert(0, m.to_usi());
            best.insert((line, extra));
        }
    }
    path.pop();
    (!best.is_empty()).then_some(best)
}

fn compare(sfen: &str, depth: u16) -> Option<Lines> {
    let root = parse(sfen, false).unwrap();
    let expected = minimax(&root, root.turn, depth.into(), &mut vec![]);
    let profile = Profile::Strict;
    let budget = 500_000;
    let result = Search::new(&root, profile, Generator::Staged, budget)
        .solve(&root, depth)
        .0;
    match (&expected, result) {
        (None, Outcome::Beyond(h)) => assert_eq!(h, depth),
        (Some(all), Outcome::Found(s)) => {
            assert_eq!(usize::from(s.length), all.first().unwrap().0.len());
            let got: Lines = s
                .lines
                .iter()
                .map(|l| (l.moves.clone(), l.surplus))
                .collect();
            assert_eq!(&got, all, "{sfen}");
            for (seed, _) in all {
                // Only a defence can be the first deviation from the seed.
                let clean: BTreeSet<_> = all
                    .iter()
                    .filter(|(line, extra)| {
                        *extra == 0
                            && seed
                                .iter()
                                .zip(line)
                                .position(|(a, b)| a != b)
                                .is_none_or(|i| i % 2 == 1)
                    })
                    .map(|(line, _)| line.clone())
                    .collect();
                for nodes in [0, budget] {
                    let r = review(&root, &seed.join(" "), None, nodes, profile, 3).unwrap();
                    assert!(r.pvs.lines.is_subset(&clean));
                    if nodes == budget {
                        assert!(r.pvs.complete);
                    }
                    if r.pvs.complete {
                        assert_eq!(r.pvs.lines, clean);
                    }
                }
            }
        }
        (want, got) => panic!("{sfen} depth={depth} expected {want:?}, got {got:?}"),
    }
    expected
}

#[test]
fn strict_depth_boundary() {
    let five = "7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
    assert!(compare(five, 3).is_none());
    assert_eq!(compare(five, 5).unwrap().first().unwrap().0.len(), 5);
}

#[test]
fn strict_equal_lines() {
    let lines = compare("8k/9/9/7SB/9/9/9/9/9 b 2S 1", 5).unwrap();
    assert!(lines.len() > 1);
}

#[test]
fn strict_surplus_is_not_a_clean_pv() {
    let lines = compare("8k/9/7R1/9/9/9/9/9/9 b 2G 1", 3).unwrap();
    assert!(lines
        .iter()
        .all(|(line, extra)| line.len() == 1 && *extra > 0));
}
