//! MidV1 and MidV2 against a direct transcription of their rule, up to 5 plies.
use ayazume::{parse, Generator, Outcome, Profile, Search};
use rust_tsume::{
    board::{Board, Move},
    movegen::{captures_on, in_check, legal_moves},
    piece::Color,
};
use std::collections::BTreeSet;

type Lines = BTreeSet<(Vec<String>, u16)>;
type Expected = Option<(u16, Lines)>;

fn is_block(b: &Board, m: Move) -> bool {
    b.squares[m.to as usize].is_none() && m.from != b.king_sq(b.turn)
}

// Length zero: no legal reply, or every reply is a block that can be
// captured with check on its square leading to another length-zero position.
fn zero(b: &Board, path: &mut Vec<Board>) -> bool {
    if path.contains(b) {
        return false;
    }
    let moves = legal_moves(b);
    if moves.is_empty() {
        return true;
    }
    if moves.iter().any(|&m| !is_block(b, m)) {
        return false;
    }
    path.push(b.clone());
    let ok = moves.into_iter().all(|m| {
        let after = b.apply(m);
        if path.contains(&after) {
            return false;
        }
        path.push(after.clone());
        let found = captures_on(&after, m.to).into_iter().any(|take| {
            let next = after.apply(take);
            in_check(&next, next.turn) && zero(&next, path)
        });
        path.pop();
        found
    });
    path.pop();
    ok
}

// A checking capture of the block mates within the allowance. MidV2 first
// returns the captured piece, unpromoted, to the defender's hand.
fn futile(b: &Board, m: Move, attacker: Color, d: u16, mid2: bool, path: &mut Vec<Board>) -> bool {
    let after = b.apply(m);
    if path.contains(&after) {
        return false;
    }
    path.push(after.clone());
    let found = captures_on(&after, m.to).into_iter().any(|take| {
        let mut next = after.apply(take);
        if !in_check(&next, next.turn) {
            return false;
        }
        if mid2 {
            let k = (0..7)
                .find(|&k| next.hand(attacker)[k] > after.hand(attacker)[k])
                .unwrap();
            next.hand_mut(attacker)[k] -= 1;
            next.hand_mut(attacker.opp())[k] += 1;
            next.hash = next.compute_hash();
        }
        eval(&next, attacker, d, mid2, path).is_some()
    });
    path.pop();
    found
}

fn merge(best: &mut Option<(u16, Lines)>, total: u16, usi: String, lines: Lines, attack: bool) {
    let take = match best {
        None => true,
        Some((old, _)) => {
            if total == *old {
                let all = &mut best.as_mut().unwrap().1;
                for (line, extra) in lines {
                    let mut seq = vec![usi.clone()];
                    seq.extend(line);
                    all.insert((seq, extra));
                }
                return;
            }
            if attack {
                total < *old
            } else {
                total > *old
            }
        }
    };
    if take {
        let mut all = Lines::new();
        for (line, extra) in lines {
            let mut seq = vec![usi.clone()];
            seq.extend(line);
            all.insert((seq, extra));
        }
        *best = Some((total, all));
    }
}

// Exact length and all optimal lines within h. Only the board, legal_moves,
// in_check and captures_on are shared with the program.
fn eval(b: &Board, attacker: Color, h: u16, mid2: bool, path: &mut Vec<Board>) -> Expected {
    if path.contains(b) {
        return None;
    }
    if b.turn == attacker {
        if h == 0 {
            return None;
        }
        path.push(b.clone());
        let mut best = None;
        for m in legal_moves(b) {
            let child = b.apply(m);
            if !in_check(&child, child.turn) {
                continue;
            }
            let Some((len, lines)) = eval(&child, attacker, h - 1, mid2, path) else {
                continue;
            };
            merge(&mut best, len + 1, m.to_usi(), lines, true);
        }
        path.pop();
        return best;
    }
    let moves = legal_moves(b);
    if moves.is_empty() {
        let extra = b.hand(attacker).iter().map(|&n| u16::from(n)).sum();
        return Some((0, BTreeSet::from([(Vec::new(), extra)])));
    }
    let mut real = Vec::new();
    let mut blocks = Vec::new();
    for m in moves {
        if is_block(b, m) {
            blocks.push(m);
        } else {
            real.push(m);
        }
    }
    if real.is_empty() && zero(b, path) {
        let extra = b.hand(attacker).iter().map(|&n| u16::from(n)).sum();
        return Some((0, BTreeSet::from([(Vec::new(), extra)])));
    }
    if h == 0 {
        return None;
    }
    path.push(b.clone());
    let mut best = None;
    if real.is_empty() {
        for m in blocks {
            let child = b.apply(m);
            let Some((len, lines)) = eval(&child, attacker, h - 1, mid2, path) else {
                path.pop();
                return None;
            };
            merge(&mut best, len + 1, m.to_usi(), lines, false);
        }
        path.pop();
        return best;
    }
    let mut d = 0u16;
    for &m in &real {
        let child = b.apply(m);
        let Some((len, lines)) = eval(&child, attacker, h - 1, mid2, path) else {
            path.pop();
            return None;
        };
        let total = len + 1;
        d = d.max(total);
        merge(&mut best, total, m.to_usi(), lines, false);
    }
    for &m in &blocks {
        let child = b.apply(m);
        let normal = eval(&child, attacker, h - 1, mid2, path);
        let within = normal.as_ref().is_some_and(|(len, _)| *len < d);
        if !within && futile(b, m, attacker, d, mid2, path) {
            continue;
        }
        let Some((len, lines)) = normal else {
            path.pop();
            return None;
        };
        merge(&mut best, len + 1, m.to_usi(), lines, false);
    }
    path.pop();
    best
}

fn expected(b: &Board, profile: Profile) -> Expected {
    assert!(matches!(profile, Profile::MidV1 | Profile::MidV2));
    let mut path = Vec::new();
    eval(b, b.turn, 5, profile == Profile::MidV2, &mut path)
}

// Compare one position under both mid profiles, all horizons and both cache
// settings. Returns whether a mate was found for either profile.
fn check_position(b: &Board) -> bool {
    let mut mate = false;
    for profile in [Profile::MidV1, Profile::MidV2] {
        let want = expected(b, profile);
        if want.is_some() {
            mate = true;
        }
        for max in [1u16, 3, 5] {
            for cache in [false, true] {
                let got = Search::new(b, profile, Generator::Staged, 5_000_000)
                    .with_cache(cache)
                    .solve(b, max)
                    .0;
                match (&want, got) {
                    (Some((len, lines)), Outcome::Found(s)) if *len <= max => {
                        assert_eq!(
                            s.length,
                            *len,
                            "{profile:?} max={max} cache={cache} {}",
                            b.to_sfen()
                        );
                        let got_lines: Lines = s
                            .lines
                            .iter()
                            .map(|l| (l.moves.clone(), l.surplus))
                            .collect();
                        assert_eq!(
                            &got_lines,
                            lines,
                            "{profile:?} max={max} cache={cache} {}",
                            b.to_sfen()
                        );
                    }
                    (Some((len, _)), Outcome::Beyond(h)) if *len > max => {
                        assert_eq!(h, max, "{}", b.to_sfen());
                    }
                    (None, Outcome::Beyond(h)) => {
                        assert_eq!(h, max, "{}", b.to_sfen());
                    }
                    (_, other) => panic!(
                        "{} {profile:?} max={max} cache={cache} expected {want:?}, got {other:?}",
                        b.to_sfen()
                    ),
                }
            }
        }
    }
    mate
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

// Adapted from tests/exact.rs with smaller hands so that blocks stay cheap.
fn position(rng: &mut Rng) -> Option<Board> {
    let mut squares = [None::<&str>; 81];
    let king = (rng.below(5), 2 + rng.below(6));
    squares[king.0 * 9 + king.1] = Some("k");
    let mut left = [18usize, 4, 4, 4, 4, 2, 2];
    let mut place = |rng: &mut Rng, names: &[(&'static str, usize)], near: usize| {
        let (name, kind) = names[rng.below(names.len())];
        let at =
            |c: usize, rng: &mut Rng| (c + rng.below(2 * near + 1)).saturating_sub(near).min(8);
        let sq = at(king.0, rng) * 9 + at(king.1, rng);
        if squares[sq].is_none() && left[kind] > 0 {
            squares[sq] = Some(name);
            left[kind] -= 1;
        }
    };
    let sliders = [("R", 6), ("+R", 6), ("B", 5), ("+B", 5), ("L", 1)];
    for _ in 0..1 + rng.below(2) {
        place(rng, &sliders, 2);
    }
    for _ in 0..rng.below(3) {
        place(rng, &[("G", 4), ("S", 3), ("N", 2), ("+P", 0), ("P", 0)], 2);
    }
    for _ in 0..rng.below(2) {
        place(
            rng,
            &[("g", 4), ("s", 3), ("n", 2), ("p", 0), ("l", 1), ("+r", 6)],
            2,
        );
    }
    let mut hand = String::new();
    for _ in 0..rng.below(2) {
        let kind = rng.below(7);
        if left[kind] > 0 && !hand.contains(b"PLNSGBR"[kind] as char) {
            left[kind] -= 1;
            hand.push(b"PLNSGBR"[kind] as char);
        }
    }
    let mut given = [0usize; 7];
    for _ in 0..rng.below(2) {
        let kind = rng.below(7);
        if left[kind] > 0 {
            left[kind] -= 1;
            given[kind] += 1;
        }
    }
    for (kind, &n) in given.iter().enumerate() {
        if n > 0 {
            if n > 1 {
                hand += &n.to_string();
            }
            hand.push(b"plnsgbr"[kind] as char);
        }
    }
    let rows: Vec<String> = squares
        .chunks(9)
        .map(|row| {
            let (mut out, mut gap) = (String::new(), 0);
            for s in row {
                match s {
                    Some(s) => {
                        if gap > 0 {
                            out += &gap.to_string();
                        }
                        gap = 0;
                        out += s;
                    }
                    None => gap += 1,
                }
            }
            if gap > 0 {
                out += &gap.to_string();
            }
            out
        })
        .collect();
    parse(&format!("{} b {hand} 1", rows.join("/")), true).ok()
}

const CHOSEN: [&str; 14] = [
    // Mate in five with a block in the lines.
    "5B2+P/5gSk+r/9/9/8+R/9/9/9/9 b Lpg 1",
    // After 3a3e+ the allowance is 4, and P*4e and G*4e are tested at 4.
    "6R2/9/3R5/p8/2k6/+P8/4G4/9/9 b Ppg 1",
    "6k2/2B3s1G/6G2/6GP1/9/3+R5/9/9/9 b Pr 1",
    "8k/9/6n1G/9/6S2/2R6/2R6/9/9 b Pg 1",
    // Mate in five where a block is futile and omitted from the lines.
    "9/9/4+B3B/5S3/7k1/9/9/9/9 b LRpn 1",
    "6+B2/5s3/9/6k2/8G/8S/5R3/9/9 b Spb 1",
    "9/4BS3/9/5k3/9/9/6R2/9/9 b GRs 1",
    // After B*1g or B*2f the allowance is 4; L*3e and L*2f are tested at 4.
    "6R2/9/9/4gk3/2R6/9/9/9/9 b GBl 1",
    // After 5e4e the allowance is 4; P*4d and N*4d are tested at 4.
    "3G5/9/4Sk3/9/4R1+B2/9/9/9/9 b LRpn 1",
    // After B*3a the allowance is 4; G/B drops on 4b, 5c and 6d are tested at 4.
    "9/9/+R8/9/2k6/4S4/9/5R3/9 b GBgb 1",
    // MidV1 and MidV2 have different lines.
    "9/6k2/9/9/4+B3+B/9/9/9/9 b Rg 1",
    "2+R4+R1/5k3/4g4/9/9/9/9/9/9 b Bg 1",
    // Some blocks are in the lines and others are omitted, equally in both.
    "8p/6k2/4N4/9/5R2+B/9/9/9/9 b Lgb 1",
    "9/9/8+P/7k1/8R/9/9/9/9 b BRsb 1",
];

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn chosen_positions_match_rule() {
    let mut mate5 = 0;
    let mut differ = 0;
    for sfen in CHOSEN {
        let b = parse(sfen, true).unwrap();
        let w1 = expected(&b, Profile::MidV1);
        let w2 = expected(&b, Profile::MidV2);
        differ += usize::from(w1 != w2);
        if w1.as_ref().is_some_and(|(len, _)| *len == 5)
            || w2.as_ref().is_some_and(|(len, _)| *len == 5)
        {
            mate5 += 1;
        }
        assert!(check_position(&b), "{sfen}");
    }
    assert_eq!((mate5, differ), (CHOSEN.len(), 2));
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn random_positions_match_rule() {
    let mut rng = Rng(0xC0FFEE);
    let mut seen = 0;
    let mut mates = 0;
    // About one in fifteen has a mate, and one in a hundred a mate in five.
    while seen < 1000 {
        let Some(b) = position(&mut rng) else {
            continue;
        };
        seen += 1;
        if check_position(&b) {
            mates += 1;
        }
    }
    assert!(mates >= 50, "{mates}");
}
