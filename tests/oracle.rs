//! Small-position oracle. Only the board and legal move primitives are shared.
//! Independent minimax with explicit interposition and recapture checks.
use ayazume::{parse, pvs::review, Generator, Outcome, Profile, Search};
use rust_tsume::{
    board::{Board, Move},
    movegen::{captures_on, checking_moves, evasion_moves, in_check, legal_moves},
    piece::Color,
};
use std::collections::BTreeSet;

type Lines = BTreeSet<(Vec<String>, u16)>;

fn block(b: &Board, m: Move) -> bool {
    b.squares[m.to as usize].is_none() && m.from != b.king_sq(b.turn)
}

// Test each interposition with actual hands. During a tail every pair
// increases attacker inventory, so only ancestors before this tail can recur.
fn terminal(
    b: &Board,
    ancestors: &[Board],
    memo: &mut std::collections::HashMap<u64, (Board, bool)>,
) -> bool {
    if ancestors.contains(b) {
        return false;
    }
    if let Some((pos, result)) = memo.get(&b.hash) {
        if pos == b {
            return *result;
        }
    }
    let (escapes, blocks) = evasion_moves(b);
    let result = escapes.is_empty()
        && blocks.into_iter().all(|m| {
            let after = b.apply(m);
            !ancestors.contains(&after)
                && captures_on(&after, m.to).into_iter().any(|take| {
                    let next = after.apply(take);
                    in_check(&next, next.turn) && terminal(&next, ancestors, memo)
                })
        });
    if memo.len() < 50000 {
        memo.insert(b.hash, (b.clone(), result));
    }
    result
}

// Hidden pairs are consecutive at depth two. Every capture adds a piece
// to the attacker's inventory. Only one paid defence can take a piece
// away, so the last pair and its parent suffice for repetition checks.
type Hidden = std::collections::HashMap<u64, (Board, Vec<Board>, bool)>;

fn hidden_win(next: &Board, path: &mut Vec<Board>, memo: &mut Hidden, profile: Profile) -> bool {
    // Returning the captured piece keeps inventory constant. Every earlier
    // position can be relevant to a MidV2 repetition.
    if profile == Profile::MidV2 {
        return minimax(next, next.turn.opp(), 2, profile, path, true, memo).is_some();
    }
    let start = path.len().saturating_sub(3);
    if let Some((pos, history, won)) = memo.get(&next.hash) {
        if pos == next && history == &path[start..] {
            return *won;
        }
    }
    let won = minimax(next, next.turn.opp(), 2, Profile::MidV1, path, true, memo).is_some();
    if memo.len() < 50000 {
        memo.insert(next.hash, (next.clone(), path[start..].to_vec(), won));
    }
    won
}

// None means no forced mate within the remaining horizon, not a global disproof.
fn minimax(
    b: &Board,
    attacker: Color,
    left: usize,
    profile: Profile,
    path: &mut Vec<Board>,
    witness_only: bool,
    memo: &mut Hidden,
) -> Option<Lines> {
    if path.contains(b) {
        return None;
    }
    let attack = b.turn == attacker;
    // Enumerate displayed lines using the general legal move list.
    // A hidden witness needs only checks and evasions.
    let mut moves = if !witness_only {
        legal_moves(b)
    } else if attack {
        checking_moves(b)
    } else {
        let (mut replies, blocks) = evasion_moves(b);
        replies.extend(blocks);
        replies
    };
    if !attack
        && (moves.is_empty()
            || (profile != Profile::Strict
                && moves.iter().all(|&m| block(b, m))
                && terminal(b, path, &mut Default::default())))
    {
        let extra = b.hand(attacker).iter().map(|&n| u16::from(n)).sum();
        return Some(BTreeSet::from([(vec![], extra)]));
    }
    if left == 0 {
        return None;
    }
    path.push(b.clone());
    let mut best = Lines::new();
    // With at most three visible plies, a non-block defence that
    // survives the horizon always refutes the check. Otherwise its
    // allowance is exactly two plies, including the defence.
    let allow_pair = matches!(profile, Profile::MidV1 | Profile::MidV2)
        && !attack
        && moves.iter().any(|&m| !block(b, m));
    if attack && witness_only {
        moves.sort_by_key(|m| (m.from.is_none(), !m.promote));
    }
    if allow_pair {
        moves.sort_by_key(|&m| block(b, m));
    }
    for m in moves {
        let child = b.apply(m);
        if attack && !in_check(&child, child.turn) {
            continue;
        }
        let Some(lines) = minimax(
            &child,
            attacker,
            left - 1,
            profile,
            path,
            witness_only,
            memo,
        ) else {
            if attack {
                continue;
            }
            if allow_pair && block(b, m) && !path.contains(&child) {
                assert_eq!(left, 2);
                path.push(child.clone());
                let hidden = captures_on(&child, m.to).into_iter().any(|take| {
                    let mut next = child.apply(take);
                    if profile == Profile::MidV2 {
                        // Identify the gain by comparing inventories, independently
                        // of the engine's conversion of the captured piece.
                        let gain = (0..7)
                            .find(|&k| next.hand(attacker)[k] > child.hand(attacker)[k])
                            .unwrap();
                        next.hand_mut(attacker)[gain] -= 1;
                        next.hand_mut(attacker.opp())[gain] += 1;
                        next.hash = next.compute_hash();
                    }
                    in_check(&next, next.turn) && hidden_win(&next, path, memo, profile)
                });
                path.pop();
                if hidden {
                    continue;
                }
            }
            path.pop();
            return None; // A single escape refutes this check.
        };
        // Inside a hidden pair only existence matters. One mating
        // check suffices, while the defender still needs every reply.
        if witness_only {
            best = lines;
            if attack {
                break;
            }
            continue;
        }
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
    compare_position(&root, depth, Profile::Strict)
}

fn compare_position(root: &Board, depth: u16, profile: Profile) -> Option<Lines> {
    assert!(!matches!(profile, Profile::MidV1 | Profile::MidV2) || depth <= 3);
    let expected = minimax(
        root,
        root.turn,
        depth.into(),
        profile,
        &mut vec![],
        false,
        &mut Hidden::new(),
    );
    let budget = 10_000_000;
    let result = Search::new(root, profile, Generator::Staged, budget)
        .with_cache(true)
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
    let profile = match std::env::var("AYAZUME_ORACLE_PROFILE").as_deref() {
        Ok("tail") => Profile::TailV1,
        Ok("mid") => Profile::MidV1,
        Ok("mid2") => Profile::MidV2,
        Ok("strict") | Err(_) => Profile::Strict,
        _ => panic!("unknown profile"),
    };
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
    let mut clean_matches = 0;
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
        let expected = compare_position(&endgame.unwrap(), remaining as u16, profile);
        let result = match expected {
            None => 2,
            Some(lines) if lines.iter().any(|(line, _)| line == suffix) => 0,
            Some(_) => 1,
        };
        let surplus: u16 = board.hand(attacker).iter().map(|&n| u16::from(n)).sum();
        if surplus > 0 {
            println!("{id}\treference-surplus={surplus}");
        }
        if result == 0 && surplus == 0 {
            clean_matches += 1;
        }
        counts[result] += 1;
        println!(
            "{id}\t{}",
            ["reference-optimal", "other-optimal", "beyond-horizon"][result]
        );
    }
    println!(
        "profile={profile:?} clean-matches={clean_matches} reference-optimal={} other-optimal={} beyond-horizon={} reference-ends-with-legal-reply={open_mates}",
        counts[0], counts[1], counts[2]
    );
}

#[test]
fn tail_and_mid_interpositions() {
    let tail = parse("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false).unwrap();
    assert!(compare_position(&tail, 1, Profile::Strict).is_none());
    for policy in [Profile::TailV1, Profile::MidV1, Profile::MidV2] {
        assert!(compare_position(&tail, 1, policy).is_some());
    }

    let b = parse("8k/9/7G1/6R2/6L2/9/9/9/9 b p 1", true).unwrap();
    let check = b.apply(Move::from_usi("3d1d").unwrap());
    for policy in [Profile::TailV1, Profile::MidV1, Profile::MidV2] {
        let expected = minimax(
            &check,
            b.turn,
            2,
            policy,
            &mut vec![b.clone()],
            false,
            &mut Hidden::new(),
        );
        assert_eq!(expected.is_some(), policy != Profile::TailV1);
        let (actual, _, _) = Search::new(&b, policy, Generator::Staged, 50000)
            .with_cache(true)
            .after(&b, "3d1d", 3)
            .unwrap();
        match actual {
            Outcome::Found(s) => {
                let got: Lines = s
                    .lines
                    .into_iter()
                    .map(|l| (l.moves[1..].to_vec(), l.surplus))
                    .collect();
                assert_eq!(Some(got), expected);
            }
            Outcome::Beyond(_) => assert_eq!(expected, None),
            Outcome::Interrupted { .. } => panic!("incomplete interposition check"),
        }
    }
}

// Only the cached search uses the shared certificate of universal_tail().
#[test]
fn cache_does_not_change_mid_results() {
    let cases = [
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nln 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nlnsb 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Npl 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Npn 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nl 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Ns 1", 3),
        ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Ng 1", 3),
        ("8k/6s2/6n1G/9/6S2/2R6/2R6/9/9 b N 1", 3),
    ];
    for (sfen, max) in cases {
        let b = parse(sfen, true).unwrap();
        for policy in [Profile::MidV1, Profile::MidV2, Profile::MidV3] {
            let solve = |cache: bool| -> Result<(u16, Lines), u16> {
                let (out, _, _) = Search::new(&b, policy, Generator::Staged, 5_000_000)
                    .with_cache(cache)
                    .solve(&b, max);
                match out {
                    Outcome::Found(s) => {
                        let lines: Lines = s
                            .lines
                            .iter()
                            .map(|l| (l.moves.clone(), l.surplus))
                            .collect();
                        Ok((s.length, lines))
                    }
                    Outcome::Beyond(h) => Err(h),
                    Outcome::Interrupted { .. } => {
                        panic!("{sfen} {policy:?} cache={cache} interrupted")
                    }
                }
            };
            assert_eq!(solve(true), solve(false), "{sfen} {policy:?}");
        }
    }

    // After 7f7a L*3a 7a3a the board is mate only if nothing is left to drop.
    // With a knight in hand N*2a is a real defence: after 3a2a the king takes
    // the rook, which nothing defends. A certificate found for an empty hand
    // must not end the line there.
    let b = parse("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nln 1", true).unwrap();
    let solution = match Search::new(&b, Profile::MidV3, Generator::Staged, 5_000_000)
        .with_cache(true)
        .solve(&b, 3)
        .0
    {
        Outcome::Found(s) => s,
        other => panic!("expected a mate, got {other:?}"),
    };
    assert_eq!(solution.length, 3);
    assert_eq!(solution.lines.len(), 4);
}
