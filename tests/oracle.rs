//! Small-position oracle. Only the board and legal move primitives are shared.
//! No engine search, transposition table, history hints or tail discounts.
use ayazume::{parse, pvs::review, Generator, Outcome, Profile, Search};
use rust_tsume::{
    board::{Board, Move},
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
    compare_position(&root, depth)
}

fn compare_position(root: &Board, depth: u16) -> Option<Lines> {
    let expected = minimax(root, root.turn, depth.into(), &mut vec![]);
    let profile = Profile::Strict;
    let budget = 500_000;
    let result = Search::new(root, profile, Generator::Staged, budget)
        .solve(root, depth)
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
            assert_eq!(&got, all, "{}", root.to_sfen());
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
                    let r = review(root, &seed.join(" "), None, nodes, profile, 3).unwrap();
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
        (want, got) => panic!(
            "{} depth={depth} expected {want:?}, got {got:?}",
            root.to_sfen()
        ),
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

#[test]
#[ignore = "requires a local corpus prepared by bench/oracle.py"]
fn strict_corpus_endgames() {
    let input = std::env::var_os("AYAZUME_ORACLE_CASES").expect("run bench/oracle.py");
    let depth: usize = std::env::var("AYAZUME_ORACLE_PLIES")
        .unwrap()
        .parse()
        .unwrap();
    assert!(matches!(depth, 1 | 3 | 5));
    let cases = std::fs::read_to_string(input).unwrap();
    assert!(!cases.is_empty());
    let mut counts = [0; 3];
    let mut open_mates = 0;
    for row in cases.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let [id, sfen, line] = fields[..] else {
            panic!("expected ID, SFEN and USI moves");
        };
        let moves: Vec<_> = line.split_whitespace().collect();
        assert!(
            moves.len() % 2 == 1,
            "{id}: expected an odd number of plies"
        );
        let remaining = depth.min(moves.len());
        let (prefix, suffix) = moves.split_at(moves.len() - remaining);
        let mut board = parse(sfen, false).unwrap();
        let attacker = board.turn;
        // Validate the complete recorded line before using its cut position.
        let mut endgame = None;
        for (i, usi) in moves.iter().enumerate() {
            if i == prefix.len() {
                endgame = Some(board.clone());
            }
            let m = Move::from_usi(usi).unwrap_or_else(|| panic!("{id}: invalid move {usi}"));
            assert!(
                legal_moves(&board).contains(&m),
                "{id}: illegal move {} ({usi})",
                i + 1
            );
            let gives_check = board.turn == attacker;
            board = board.apply(m);
            if gives_check {
                assert!(
                    in_check(&board, board.turn),
                    "{id}: no check at ply {}",
                    i + 1
                );
            }
        }
        if !legal_moves(&board).is_empty() {
            open_mates += 1;
            println!("{id}\treference-ends-with-legal-reply");
        }

        eprintln!("{id}: verifying the final {remaining} plies as a standalone position");
        let expected = compare_position(&endgame.unwrap(), remaining as u16);
        let result = match expected {
            None => 2,
            Some(lines) if lines.iter().any(|(line, _)| line == suffix) => 0,
            Some(_) => 1,
        };
        counts[result] += 1;
        println!(
            "{id}\t{}",
            ["reference-optimal", "other-optimal", "beyond-horizon"][result]
        );
    }
    println!(
        "reference-optimal={} other-optimal={} beyond-horizon={} reference-ends-with-legal-reply={open_mates}",
        counts[0], counts[1], counts[2]
    );
}
