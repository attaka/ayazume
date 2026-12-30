//! MidV3: a block that really prolongs the mate also sets the allowance, so
//! another block that only delays the same mate is futile.
use ayazume::{
    mid::{classify_profile, Verdict},
    parse,
    pvs::{judge, Longer},
    Generator, Outcome, Profile, Search,
};
use rust_tsume::{
    board::{Board, Move},
    movegen::{captures_on, in_check, legal_moves},
    piece::Color,
};

const Z205: &str = "7+B1/3p2+r2/3l5/9/9/6+B2/9/1SkN2R2/G3G4 b P2g3s3n3l16p 1";
const Z217: &str = "4+R1l2/9/4lk1p+B/6N2/8+P/3+B5/4N4/9/9 b r4g4s2n2l16p 1";

fn solve(sfen: &str, policy: Profile, max: u16) -> ayazume::Solution {
    let b = parse(sfen, false).unwrap();
    match Search::new(&b, policy, Generator::Staged, 6_000_000)
        .with_memo(true)
        .solve(&b, max)
        .0
    {
        Outcome::Found(s) => s,
        other => panic!("{policy:?} {other:?}"),
    }
}

fn contains(s: &ayazume::Solution, line: &str) -> bool {
    s.lines
        .iter()
        .any(|l| l.surplus == 0 && l.moves.join(" ") == line)
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z205_skips_the_blocks_before_the_lance() {
    // Every 11-ply line leaves a captured piece unused.
    let old = solve(Z205, Profile::MidV2, 11);
    assert_eq!(old.length, 11);
    assert!(old.lines.iter().all(|l| l.surplus > 0));
    let new = solve(Z205, Profile::MidV3, 11);
    assert_eq!(new.length, 9);
    assert!(contains(
        &new,
        "2a1b L*3d 3f4e N*6g 6h5f 3d3h+ P*7i 6g7i+ 5f6d"
    ));
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z217_matches_the_published_length() {
    let s = solve(Z217, Profile::MidV3, 13);
    assert_eq!(s.length, 13);
    assert!(contains(
        &s,
        "6f7f R*5d 5a4a 4c3d 7f6g N*5f 6g5f 5d5f N*2f 5f2f 1c3e 3d3e 4a4e"
    ));
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn the_lance_raises_the_allowance() {
    let b = parse(Z205, false).unwrap();
    for (policy, allowance, futile) in [(Profile::MidV2, 6, false), (Profile::MidV3, 8, true)] {
        let r = classify_profile(&b, "2a1b", 11, 5_000_000, Generator::Staged, policy).unwrap();
        assert_eq!(r.allowance, Some(allowance));
        let verdict = |usi: &str| &r.blocks.iter().find(|(m, _)| m.to_usi() == usi).unwrap().1;
        assert_eq!(
            matches!(verdict("P*2c"), Verdict::Collapsed(m) if m.to_usi() == "1b2c"),
            futile
        );
        // The lance itself is never skipped.
        let own = if futile {
            Verdict::Within
        } else {
            Verdict::Extends
        };
        assert_eq!(verdict("L*3d"), &own);
    }
}

// Direct transcription of the rule on exact lengths, without bounds, move
// ordering or caches. Returns the length if it is at most h.
fn reference(
    b: &Board,
    attacker: Color,
    h: u16,
    path: &mut Vec<Board>,
    given: usize,
) -> Option<u16> {
    if path.contains(b) {
        return None;
    }
    path.push(b.clone());
    let result = if b.turn == attacker {
        let mut best = None;
        for m in legal_moves(b) {
            let child = b.apply(m);
            let limit = best.unwrap_or(h + 1);
            if limit < 1 || !in_check(&child, child.turn) || limit == 1 {
                continue;
            }
            if let Some(n) = reference(&child, attacker, limit - 2, path, given) {
                best = Some(n + 1);
            }
        }
        best
    } else {
        defender(b, attacker, h, path, given)
    };
    path.pop();
    result
}

fn defender(
    b: &Board,
    attacker: Color,
    h: u16,
    path: &mut Vec<Board>,
    given: usize,
) -> Option<u16> {
    let (blocks, real): (Vec<_>, Vec<_>) =
        legal_moves(b).into_iter().partition(|&m| is_block(b, m));
    if real.is_empty() && tail(b, path) {
        return Some(0);
    }
    if h < 2 {
        return None;
    }
    let mut d = 0;
    for m in real {
        d = d.max(reference(&b.apply(m), attacker, h - 1, path, given)? + 1);
    }
    let mut open: Vec<_> = blocks
        .into_iter()
        .map(|m| (m, reference(&b.apply(m), attacker, h - 1, path, given)))
        .collect();
    loop {
        open.retain(|&(m, n)| {
            n.is_none_or(|n| n + 1 > d) && !futile(b, m, attacker, d, path, given)
        });
        // The shortest block still standing is a real defence.
        match open.iter().filter_map(|&(_, n)| n).min() {
            Some(n) => d = n + 1,
            None => break,
        }
    }
    open.is_empty().then_some(d)
}

fn futile(
    b: &Board,
    m: Move,
    attacker: Color,
    d: u16,
    path: &mut Vec<Board>,
    given: usize,
) -> bool {
    let after = b.apply(m);
    if path.contains(&after) {
        return false;
    }
    let node = path.len() - 1;
    path.push(after.clone());
    let found = captures_on(&after, m.to).into_iter().any(|take| {
        let mut next = after.apply(take);
        let k = (0..7)
            .find(|&k| next.hand(attacker)[k] > after.hand(attacker)[k])
            .unwrap();
        next.hand_mut(attacker)[k] -= 1;
        next.hand_mut(attacker.opp())[k] += 1;
        next.hash = next.compute_hash();
        in_check(&next, next.turn)
            && (reference(&next, attacker, d, path, given).is_some()
                || returns(&next, attacker, d, 4.min(d), node, path, given))
    });
    path.pop();
    found
}

// Can the attacker force path[node], the position before the block, or one of
// the given boards at the start of path, within `left` plies of moves to empty
// squares? Other replies must be mated in time or be futile blocks themselves.
fn returns(
    b: &Board,
    attacker: Color,
    limit: u16,
    left: u16,
    node: usize,
    path: &mut Vec<Board>,
    given: usize,
) -> bool {
    if path[..given.min(node)].contains(b) || *b == path[node] {
        return true;
    }
    if left < 2 || path[node..].contains(b) {
        return false;
    }
    let quiet = |b: &Board, m: Move| m.from.is_some() && b.squares[m.to as usize].is_none();
    path.push(b.clone());
    let result = legal_moves(b).into_iter().all(|m| {
        let next = b.apply(m);
        if reference(&next, attacker, limit - 1, path, given).is_some() {
            return true;
        }
        if quiet(b, m) && !path[node..].contains(&next) {
            path.push(next.clone());
            let back = legal_moves(&next).into_iter().any(|c| {
                let child = next.apply(c);
                quiet(&next, c)
                    && in_check(&child, child.turn)
                    && returns(&child, attacker, limit - 2, left - 2, node, path, given)
            });
            path.pop();
            if back {
                return true;
            }
        }
        is_block(b, m) && futile(b, m, attacker, limit - 2, path, given)
    });
    path.pop();
    result
}

fn is_block(b: &Board, m: Move) -> bool {
    b.squares[m.to as usize].is_none() && m.from != b.king_sq(b.turn)
}

fn tail(b: &Board, path: &mut Vec<Board>) -> bool {
    legal_moves(b).into_iter().all(|m| {
        if b.squares[m.to as usize].is_some() || m.from == b.king_sq(b.turn) {
            return false;
        }
        let after = b.apply(m);
        !path.contains(&after)
            && captures_on(&after, m.to).into_iter().any(|take| {
                let next = after.apply(take);
                in_check(&next, next.turn) && !path.contains(&next) && tail(&next, path)
            })
    })
}

// The allowance as in defender(), but blocks without a length within h are
// left out instead of refuting the mate.
fn expected_allowance(
    b: &Board,
    real: &[Move],
    blocks: &[Move],
    attacker: Color,
    h: u16,
    path: &mut Vec<Board>,
    given: usize,
) -> Option<u16> {
    let mut length = |m: Move| {
        let left = h.checked_sub(1)?;
        Some(reference(&b.apply(m), attacker, left, path, given)? + 1)
    };
    let mut d = 0;
    for &m in real {
        d = d.max(length(m)?);
    }
    let mut open: Vec<_> = blocks.iter().map(|&m| (m, length(m))).collect();
    loop {
        open.retain(|&(m, len)| {
            len.is_none_or(|l| l > d) && !futile(b, m, attacker, d, path, given)
        });
        match open.iter().filter_map(|&(_, len)| len).min() {
            Some(len) => d = len,
            None => return Some(d),
        }
    }
}

// What classify_profile() should report: the other defences, the allowance and
// a letter for the verdict on each block.
type Rows = (Vec<String>, Option<u16>, Vec<(String, char)>);

fn expected_report(root: &Board, line: &str, max: u16) -> Rows {
    let mut path = vec![root.clone()];
    for m in line.split(' ') {
        let next = path.last().unwrap().try_apply(Move::from_usi(m).unwrap());
        path.push(next.unwrap());
    }
    let (p, given, attacker) = (path.last().unwrap().clone(), path.len(), root.turn);
    let h = max + 1 - given as u16;
    let (mut blocks, mut real): (Vec<_>, Vec<_>) =
        legal_moves(&p).into_iter().partition(|&m| is_block(&p, m));
    blocks.sort_by_cached_key(Move::to_usi);
    real.sort_by_cached_key(Move::to_usi);
    let allowance = expected_allowance(&p, &real, &blocks, attacker, h, &mut path, given);
    let mut verdict = |m: Move| {
        let Some(d) = allowance else { return '?' };
        let child = p.apply(m);
        if d > 0 && reference(&child, attacker, d - 1, &mut path, given).is_some() {
            'W'
        } else if futile(&p, m, attacker, d, &mut path, given) {
            'C'
        } else {
            'E'
        }
    };
    let rows = blocks.iter().map(|&m| (m.to_usi(), verdict(m))).collect();
    (real.iter().map(Move::to_usi).collect(), allowance, rows)
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn report_matches_the_rule() {
    const BUDGET: u64 = 100_000;
    for (sfen, line, max) in REPORTS {
        let b = parse(sfen, true).unwrap();
        let r = classify_profile(&b, line, max, BUDGET, Generator::Staged, Profile::MidV3).unwrap();
        assert!(r.visits < BUDGET, "{sfen} {line}");
        let letter = |v: &Verdict| match v {
            Verdict::Within => 'W',
            Verdict::Collapsed(_) => 'C',
            Verdict::Extends => 'E',
            Verdict::Unknown => '?',
        };
        let got: Rows = (
            r.non_blocks.iter().map(Move::to_usi).collect(),
            r.allowance,
            r.blocks
                .iter()
                .map(|(m, v)| (m.to_usi(), letter(v)))
                .collect(),
        );
        assert_eq!(got, expected_report(&b, line, max), "{sfen} {line}");
    }
}

const REPORTS: [(&str, &str, u16); 16] = [
    ("5B2+P/5gSk+r/9/9/8+R/9/9/9/9 b Lgp 1", "L*2f", 5),
    ("6R2/9/3R5/p8/2k6/+P8/4G4/9/9 b Pgp 1", "3a7a", 5),
    ("7k1/5+L3/7gS/9/7n1/3+B3N1/2l2p3/4p4/9 b Ppb 1", "6f7f", 7),
    ("7k1/5+L3/7gS/9/4+B4/3l3N1/5p3/9/9 b Pn 1", "5e6e", 7),
    (
        "7k1/5+L3/7gS/9/4+B4/3l3N1/5p3/9/9 b Lp 1",
        "1c1b 2a1b L*1e",
        7,
    ),
    ("6k2/4+L4/7S1/6g2/3+B5/2l3N2/4p4/9/9 b Pp 1", "6e7e", 7),
    ("6k2/4+L4/7S1/5g3/3+B3N1/2l6/4p4/9/9 b P2p 1", "6e7e", 7),
    (
        "7k1/3L1+L3/7gS/9/9/3l+B2N1/5p3/9/9 b - 1",
        "5f6e 2a1a 6e6f",
        7,
    ),
    ("6ks1/2B5G/6G2/6GP1/9/3+R5/9/9/9 b Pr 1", "6f6a", 5),
    ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Pg 1", "7f7a", 5),
    ("8k/9/7G1/6R2/9/9/9/9/9 b 2P2p 1", "3d3a+", 5),
    ("6k2/2B3s1G/6G2/6GP1/9/1+p1+R5/9/9/9 b pl 1", "6f6a", 5),
    (
        "6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b p 1",
        "1b2a 3b2a 6f6a",
        5,
    ),
    (
        "6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b Lp 1",
        "1b2b 3a4a 3c3b",
        5,
    ),
    (
        "4+P1s2/6S1k/6B2/5g3/5G3/4+R4/9/9/3+N5 b PNpls 1",
        "P*1c 1b1c 5f1f",
        5,
    ),
    (
        "8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nlnsb 1",
        "7f7a N*5a 7a5a+",
        5,
    ),
];

#[test]
fn small_positions_tell_the_rules_apart() {
    let want = [
        (Some(5), Some(3)),
        (Some(5), Some(3)),
        (None, Some(3)),
        (None, Some(7)),
        (None, Some(7)),
    ];
    for (&(sfen, explicit, max), (old, new)) in SMALL[5..].iter().zip(want) {
        let b = parse(sfen, explicit).unwrap();
        for (policy, want) in [(Profile::MidV2, old), (Profile::MidV3, new)] {
            let got = match Search::new(&b, policy, Generator::Staged, 5_000_000)
                .solve(&b, max)
                .0
            {
                Outcome::Found(s) => Some(s.length),
                Outcome::Beyond(_) => None,
                other => panic!("{sfen} {other:?}"),
            };
            assert_eq!(got, want, "{sfen} {policy:?}");
        }
    }
}

// (position, line, ply, replies)
fn judged(
    sfen: &str,
    line: &str,
    ply: usize,
    replies: &[&str],
    policy: Profile,
) -> Vec<(Option<bool>, Option<Longer>)> {
    let b = parse(sfen, false).unwrap();
    let forks: Vec<_> = replies
        .iter()
        .map(|m| (ply - 1, Move::from_usi(m).unwrap()))
        .collect();
    judge(&b, line, &forks, 4_000_000, policy)
        .unwrap()
        .into_iter()
        .map(|j| (j.outlasts, j.longer))
        .collect()
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z017_pawn_blocks_only_repeat_the_horse_saw() {
    // The last 21 plies. Both blocks send the horse back along its own path.
    let sfen = "9/2p3k2/2+P1+B2gS/1N1Pn4/1P5n1/+p5pN1/1l2PL3/3LpSP2/3+p1P3 b P6pl2s3gb2r 1";
    let line = "4g4b+ 3b2a 5c5d 2a1a 5d5e 1a2a 5e6e 2a1a 6e6f 1a2a 6f7f 2a1a 7f7g 1a2a 7g8g 9f8g N*3c 2c3c P*2b 2a1a L*1b";
    assert_eq!(
        judged(sfen, line, 12, &["P*4c", "P*6e"], Profile::MidV3),
        [(Some(false), None); 2]
    );
    // Here the defender can block again while the horse is on its way.
    assert_eq!(
        judged(sfen, line, 4, &["P*4c"], Profile::MidV3),
        [(Some(false), None)]
    );
    assert_eq!(
        judged(sfen, line, 12, &["P*6e"], Profile::MidV2)[0].0,
        Some(true)
    );
}

#[test]
fn longer_variations_with_a_piece_to_spare() {
    // z139, last 15 plies: the king flight noted as a longer variation.
    let z139 = "4pg3/+R3PPk1g/1PPn4+N/1p2+P1Pp+P/1gp2p3/2S4B1/3NLnSP1/5Ks1g/2B3+P+p1 b 3p3lsr 1";
    let line = "5d4c 3b4c 5g5c+ 4c3b 3d3c+ 3b3c 1d2d 3c3b P*3c 3b2a 1c1b 2a1b 2d1c 1b2a G*2b";
    assert_eq!(
        judged(z139, line, 2, &["3b2a"], Profile::MidV3),
        [(Some(true), Some(Longer::Surplus))]
    );
    // z150, last 7 plies: the captured rook is needed, so the block counts.
    let z150 = "3p1p3/1+P1n1B1sG/sp2G1sps/3n1n2p/2l3l2/1k7/l3p3l/+B8/1PPNG1gP1 b PR7pr 1";
    let line = "R*8h 8f9e P*9f 9e9f 9h9g 9f9g L*9i";
    assert_eq!(
        judged(z150, line, 2, &["R*8g"], Profile::MidV3),
        [(Some(true), Some(Longer::Surplus))]
    );
    // z082: the longer variation can end with nothing in hand.
    let z082 = "9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1";
    let line = "R*3f 3c3f B*3d 5f4f 6g4g 4f3e G*2e";
    assert_eq!(
        judged(z082, line, 6, &["4f4g"], Profile::MidV2),
        [(Some(true), Some(Longer::Clean))]
    );
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z063_pawn_block_is_futile_beside_the_longer_variation() {
    let sfen = "9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1";
    let line = "G*4h 5g4h G*3i 4h3i R*9h P*8h 9h8h 3h3g 8e8g 3g3f 8h3h 3i3h P*3g 3h3g 8g8f";
    assert_eq!(
        judged(sfen, line, 8, &["P*4h", "L*4h"], Profile::MidV3),
        [
            (Some(true), Some(Longer::Futile)),
            (Some(true), Some(Longer::Surplus))
        ]
    );
}

#[test]
fn search_agrees_with_the_rule() {
    for (sfen, explicit, max) in SMALL {
        let b = parse(sfen, explicit).unwrap();
        let want = reference(&b, b.turn, max, &mut vec![], 0);
        for memo in [false, true] {
            let got = Search::new(&b, Profile::MidV3, Generator::Staged, 5_000_000)
                .with_cache(!memo)
                .with_memo(memo)
                .solve(&b, max)
                .0;
            let got = match got {
                Outcome::Found(s) => Some(s.length),
                Outcome::Beyond(_) => None,
                other => panic!("{sfen} {other:?}"),
            };
            assert_eq!(got, want, "{sfen} memo={memo}");
        }
    }
}

const SMALL: [(&str, bool, u16); 13] = [
    ("8k/9/7G1/6R2/6L2/9/9/9/9 b p 1", true, 5),
    ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", false, 3),
    ("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false, 3),
    ("8k/9/9/7SB/9/9/9/9/9 b 2S 1", false, 3),
    (
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        false,
        3,
    ),
    // MidV2 gives 5, 5 and none within 5.
    ("4+P1s2/6S1k/6B2/5g3/5G3/4+R4/9/9/9 b NPslp 1", true, 5),
    ("6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b lp 1", true, 5),
    ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nbsnl 1", true, 5),
    // Horse saws. A pawn block on the way only sends the horse back.
    ("7k1/5+L3/7gS/9/4+B4/3l3N1/5p3/9/9 b Pp 1", true, 7),
    ("7k1/5+L3/7gS/9/7n1/3+B3N1/2l2p3/4p4/9 b P2p 1", true, 7),
    // No mate within 7 plies: some block on the way back is a real defence.
    ("7k1/5+L3/7gS/9/7n1/3+B3N1/2l2p3/4p4/9 b Np 1", true, 7),
    ("7k1/5+L3/7gS/9/8n/3+B3N1/2l2p3/L3p4/9 b p 1", true, 7),
    ("7k1/5+L3/7gS/9/4+B4/3l+P2N1/5p3/9/9 b 2p 1", true, 7),
];
