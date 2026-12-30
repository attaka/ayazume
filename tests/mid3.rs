//! MidV3: a block that really prolongs the mate also sets the allowance, so
//! another block that only delays the same mate is futile.
use ayazume::{
    mid::{classify_profile, Verdict},
    parse, Generator, Outcome, Profile, Search,
};
use rust_tsume::{
    board::Board,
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
fn reference(b: &Board, attacker: Color, h: u16, path: &mut Vec<Board>) -> Option<u16> {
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
            if let Some(n) = reference(&child, attacker, limit - 2, path) {
                best = Some(n + 1);
            }
        }
        best
    } else {
        defender(b, attacker, h, path)
    };
    path.pop();
    result
}

fn defender(b: &Board, attacker: Color, h: u16, path: &mut Vec<Board>) -> Option<u16> {
    let (blocks, real): (Vec<_>, Vec<_>) = legal_moves(b)
        .into_iter()
        .partition(|m| b.squares[m.to as usize].is_none() && m.from != b.king_sq(b.turn));
    if real.is_empty() && tail(b, path) {
        return Some(0);
    }
    if h < 2 {
        return None;
    }
    let mut d = 0;
    for m in real {
        d = d.max(reference(&b.apply(m), attacker, h - 1, path)? + 1);
    }
    let mut open: Vec<_> = blocks
        .into_iter()
        .map(|m| (m, reference(&b.apply(m), attacker, h - 1, path)))
        .collect();
    loop {
        open.retain(|&(m, n)| n.is_none_or(|n| n + 1 > d) && !futile(b, m, attacker, d, path));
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
    m: rust_tsume::board::Move,
    attacker: Color,
    d: u16,
    path: &mut Vec<Board>,
) -> bool {
    let after = b.apply(m);
    if path.contains(&after) {
        return false;
    }
    path.push(after.clone());
    let found = captures_on(&after, m.to).into_iter().any(|take| {
        let mut next = after.apply(take);
        let k = (0..7)
            .find(|&k| next.hand(attacker)[k] > after.hand(attacker)[k])
            .unwrap();
        next.hand_mut(attacker)[k] -= 1;
        next.hand_mut(attacker.opp())[k] += 1;
        next.hash = next.compute_hash();
        in_check(&next, next.turn) && reference(&next, attacker, d, path).is_some()
    });
    path.pop();
    found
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

#[test]
fn small_positions_tell_the_rules_apart() {
    for (&(sfen, explicit, max), old) in SMALL[5..].iter().zip([Some(5), Some(5), None]) {
        let b = parse(sfen, explicit).unwrap();
        for (policy, want) in [(Profile::MidV2, old), (Profile::MidV3, Some(3))] {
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

#[test]
fn search_agrees_with_the_rule() {
    for (sfen, explicit, max) in SMALL {
        let b = parse(sfen, explicit).unwrap();
        let want = reference(&b, b.turn, max, &mut vec![]);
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

const SMALL: [(&str, bool, u16); 8] = [
    ("8k/9/7G1/6R2/6L2/9/9/9/9 b p 1", true, 5),
    ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", false, 3),
    ("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false, 3),
    ("8k/9/9/7SB/9/9/9/9/9 b 2S 1", false, 3),
    (
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        false,
        3,
    ),
    // MidV3 gives 3 plies here. MidV2 gives 5, 5 and none within 5.
    ("4+P1s2/6S1k/6B2/5g3/5G3/4+R4/9/9/9 b NPslp 1", true, 5),
    ("6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b lp 1", true, 5),
    ("8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Nbsnl 1", true, 5),
];
