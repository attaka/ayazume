//! The exact search against the enumerating search, which shares only the
//! move generator with it.
use ayazume::{
    compose,
    exact::{Exact, Reply, Target},
    parse,
    pvs::{judge, review_exact, Pvs},
    Generator, Outcome, Profile, Search,
};
use rust_tsume::{
    board::{Board, Move},
    movegen::legal_moves,
};
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

mod common;

const RULES: [Profile; 5] = [
    Profile::Strict,
    Profile::TailV1,
    Profile::MidV1,
    Profile::MidV2,
    Profile::MidV3,
];
const Z201: &str = "3p5/3n1s3/5p+ppS/2p1PkP+p1/3K2LP1/4RP1L1/4prS2/9/9 b 2B4gs3n2l7p 1";
const Z205: &str = "7+B1/3p2+r2/3l5/9/9/6+B2/9/1SkN2R2/G3G4 b P2g3s3n3l16p 1";
const Z217: &str = "4+R1l2/9/4lk1p+B/6N2/8+P/3+B5/4N4/9/9 b r4g4s2n2l16p 1";

const Z177: &str = "2l6/3RS4/B1nSp4/3k1+p3/9/1s2P4/9/9/9 b RSb4g3n3l15p 1";

/// Lines in which a reply had to be replaced.
static DEFENDED: AtomicU32 = AtomicU32::new(0);
/// Positions where every longest line leaves a piece but a shorter one does not.
static CONCEDED: AtomicU32 = AtomicU32::new(0);
/// Lines with an equal check on the way.
static OTHERS: AtomicU32 = AtomicU32::new(0);
/// How often a search that was cut off left something open.
static CUT: AtomicU32 = AtomicU32::new(0);
/// Positions where the known lengths of the replies are not the least ones.
static ASSUMED: AtomicU32 = AtomicU32::new(0);
/// Positions whose proof used no such length.
static SURE: AtomicU32 = AtomicU32::new(0);

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

// A bare king with distant sliders and a few other pieces around it: most
// checks allow blocks. The defender holds the rest of the set.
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
        place(rng, &sliders, 5);
    }
    for _ in 0..2 + rng.below(3) {
        place(rng, &[("G", 4), ("S", 3), ("N", 2), ("+P", 0), ("P", 0)], 2);
    }
    for _ in 0..rng.below(4) {
        place(
            rng,
            &[("g", 4), ("s", 3), ("n", 2), ("p", 0), ("l", 1), ("+r", 6)],
            2,
        );
    }
    let mut hand = String::new();
    for _ in 0..rng.below(3) {
        let kind = rng.below(7);
        if left[kind] > 0 && !hand.contains(b"PLNSGBR"[kind] as char) {
            left[kind] -= 1;
            hand.push(b"PLNSGBR"[kind] as char);
        }
    }
    for (kind, &n) in left.iter().enumerate() {
        if n > 0 {
            hand += &format!("{n}{}", b"plnsgbr"[kind] as char);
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

/// The counted lines keep one attack and every reply, and no other choice of
/// attacks would leave fewer.
fn one_line_for_each_defence(lines: BTreeSet<Vec<String>>) {
    let all: common::Lines = lines.iter().map(|l| (l.clone(), 0)).collect();
    let set = Pvs {
        others: BTreeSet::new(),
        plies: 0,
        lines,
        complete: true,
        visits: 0,
    };
    let counted: common::Lines = set
        .variations()
        .into_iter()
        .map(|l| (l.clone(), 0))
        .collect();
    assert!(counted.is_subset(&all));
    if !all.is_empty() {
        assert_eq!(counted.len(), common::ways(&all, &[]));
    }
    for (line, _) in &counted {
        for i in 0..line.len() {
            let kept = common::next(&counted, &line[..i]);
            if i % 2 == 0 {
                assert_eq!(kept.len(), 1);
            } else {
                assert_eq!(kept, common::next(&all, &line[..i]));
            }
        }
    }
}

// Returns whether a mate was found.
fn compare(b: &Board, policy: Profile, max: u16) -> bool {
    let sfen = b.to_sfen();
    let outcome = Search::new(b, policy, Generator::Staged, 3_000_000)
        .with_memo(true)
        .solve(b, max)
        .0;
    let mut e = Exact::new(b, policy, 1);
    e.allow(3_000_000, None);
    let (length, exact) = e.minimize(b, max, 0);
    let solution = match outcome {
        Outcome::Beyond(_) => {
            assert_eq!((length, exact), (None, true), "{policy:?} {sfen}");
            return false;
        }
        Outcome::Found(s) => s,
        Outcome::Interrupted { .. } => panic!("{policy:?} {sfen}"),
    };
    let n = solution.length;
    assert_eq!((length, exact), (Some(n), true), "{policy:?} {sfen}");
    // Assumed lengths are never too long, and wrong ones are not confirmed.
    let mut quick = Exact::new(b, policy, 1);
    quick.allow(3_000_000, None);
    quick.assume(true);
    let (length, exact) = quick.minimize(b, max, 0);
    let short = length.unwrap();
    assert!(exact && short <= n, "{policy:?} {sfen} {short}");
    // Nor does a proof pass for one without assumptions if it is not.
    let mut near = vec![b.clone()];
    for at in 0..usize::from(max) {
        let next: Vec<_> = (near.iter())
            .flat_map(|b| legal_moves(b).into_iter().map(|m| b.apply(m)))
            .filter(|c| quick.is_sure(c, max))
            .collect();
        for c in next.iter().step_by(1 + next.len() / 200) {
            let h = (0..=max).find(|&h| quick.is_sure(c, h)).unwrap();
            assert_eq!(e.within(c, h).ok(), Some(true), "{policy:?} {sfen} {at}");
            SURE.fetch_add(1, Relaxed);
        }
        near = next;
        near.truncate(100);
    }
    let holds = quick.confirm(b, short);
    assert_eq!(holds, Some(short == n), "{policy:?} {sfen} {short}");
    if short < n {
        ASSUMED.fetch_add(1, Relaxed);
        assert_eq!(quick.minimize(b, max, 0), (Some(n), true), "{sfen}");
    }
    let clean: BTreeSet<_> = solution
        .lines
        .iter()
        .filter(|l| l.surplus == 0)
        .map(|l| l.moves.clone())
        .collect();
    let all: common::Lines = solution
        .lines
        .iter()
        .map(|l| (l.moves.clone(), l.surplus))
        .collect();
    let keeps = |line: &[String]| common::keeps(&all, line);
    let proper = |l: &Vec<String>| (1..l.len()).step_by(2).all(|i| !keeps(&l[..=i]));
    e.allow(3_000_000, None);
    let want: BTreeSet<_> = clean.iter().filter(|l| proper(l)).cloned().collect();
    assert_eq!(e.all(b, n), Some(want), "{policy:?} {sfen}");
    let line = e.line(b, n, &[], 1_000_000);
    assert_eq!(line.is_some(), !clean.is_empty(), "{policy:?} {sfen}");
    let Some(line) = line else {
        // The convention asks for a line two plies shorter, if there is one.
        if let Some(line) = e.conceded(b, n, &[], 1_000_000) {
            assert_eq!(line.len() + 2, usize::from(n), "{policy:?} {sfen}");
            let mut end = b.clone();
            for (i, &m) in line.iter().enumerate() {
                end = end.try_apply(m).unwrap();
                let left = n - 1 - i as u16;
                assert_eq!(e.within(&end, left).ok(), Some(true), "{policy:?} {sfen}");
            }
            assert_eq!(end.hand(b.turn), &[0; 7], "{policy:?} {sfen}");
            assert_eq!(e.within(&end, 0).ok(), Some(true), "{policy:?} {sfen}");
            CONCEDED.fetch_add(1, Relaxed);
            // The replies that outlast it, by either search.
            let found = e.variations(b, &line, 3_000_000);
            assert!(found.open.is_empty() && found.target == Target::Longer);
            let long = found.replies.iter().filter(|r| r.2 == Reply::Longer);
            let long: Vec<_> = long.map(|r| (r.0, r.1)).collect();
            assert!(!long.is_empty(), "{policy:?} {sfen}");
            let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
            let want = judge(b, &seed.join(" "), &long, 10_000_000, policy).unwrap();
            for (x, want) in e.excess(b, &line, &long, 3_000_000).iter().zip(&want) {
                assert!(x.0.is_some());
                assert_eq!(x.0, want.longer, "{policy:?} {sfen} {:?}", want.fork);
            }
        }
        return true;
    };
    let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
    assert!(clean.contains(&seed), "{policy:?} {sfen}");
    // The usual choice among equal checks is one of the enumerated lines.
    let usual: Vec<_> = e
        .usual(b, &line, 1_000_000)
        .iter()
        .map(Move::to_usi)
        .collect();
    assert!(clean.contains(&usual), "{policy:?} {sfen} {usual:?}");
    // A reply that lets the attacker keep a piece stays only if all do.
    let defended = e.defended(b, &line, 1_000_000);
    let moves: Vec<_> = defended.iter().map(Move::to_usi).collect();
    assert!(clean.contains(&moves), "{policy:?} {sfen} {moves:?}");
    for i in (1..moves.len()).step_by(2) {
        let replies = common::next(&all, &moves[..i]);
        assert!(
            !keeps(&moves[..=i]) || replies.iter().all(|l| keeps(l)),
            "{policy:?} {sfen} {moves:?}"
        );
    }
    DEFENDED.fetch_add(u32::from(defended != line), Relaxed);
    for line in [&line, &defended] {
        let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
        // With an empty table, so that replies take more than one round.
        let found = Exact::new(b, policy, 1).variations(b, line, 3_000_000);
        assert!(found.open.is_empty() && found.pending.is_empty());
        assert_eq!((found.open_checks, found.target), (0, Target::Least));
        let want = common::variations(&all, &seed);
        assert_eq!(found.lines, want, "{policy:?} {sfen}");
        let others = common::others(&all, &seed);
        assert_eq!(found.others, others, "{policy:?} {sfen}");
        OTHERS.fetch_add(u32::from(!others.is_empty()), Relaxed);
        cut_off(b, policy, line, &want, &others);
        out_of_time(b, policy, line, &want, &others);
        assert!(found.replies.iter().all(|r| r.2 != Reply::Longer));
        one_line_for_each_defence(found.lines);
    }
    // Without nodes only the replay decides whether a move may promote.
    if policy == Profile::Strict {
        let mut plain = line.clone();
        for (i, m) in plain.iter_mut().enumerate() {
            m.promote &= i > 0;
        }
        for line in [line, plain] {
            let mut e = Exact::new(b, policy, 1);
            let end = |line: &[Move]| line.iter().try_fold(b.clone(), |b, &m| b.try_apply(m));
            let mated = |b: &Board| legal_moves(b).is_empty() && b.hand(b.turn.opp()) == &[0; 7];
            let Some(true) = end(&line).as_ref().map(mated) else {
                continue;
            };
            let after = e.usual(b, &line, 0);
            assert_eq!(after.len(), line.len());
            assert!(end(&after).as_ref().is_some_and(mated), "{sfen}");
        }
    }
    true
}

// However early the search stops, it claims nothing that is not so.
fn cut_off(
    b: &Board,
    policy: Profile,
    line: &[Move],
    want: &BTreeSet<Vec<String>>,
    others: &BTreeSet<Vec<String>>,
) {
    let sfen = b.to_sfen();
    for nodes in [0, 30, 100, 300, 1_000, 3_000, 10_000] {
        let found = Exact::new(b, policy, 1).variations(b, line, nodes);
        assert!(found.nodes <= nodes, "{policy:?} {sfen} {nodes}");
        assert!(found.lines.is_subset(want), "{policy:?} {sfen} {nodes}");
        assert!(found.others.is_subset(others), "{policy:?} {sfen} {nodes}");
        assert!(found.pending.is_disjoint(&found.lines));
        assert!(found.pending.is_disjoint(&found.others));
        assert_eq!(found.open.len(), found.stages.len());
        assert!(matches!(found.target, Target::Least | Target::Open));
        if found.open.is_empty() {
            assert_eq!(&found.lines, want, "{policy:?} {sfen} {nodes}");
            assert!(found.pending.is_empty());
            if found.open_checks == 0 {
                assert_eq!(&found.others, others, "{policy:?} {sfen} {nodes}");
            }
        } else {
            CUT.fetch_add(1, Relaxed);
        }
    }
}

// A search that is out of time stops, whatever nodes are left.
fn out_of_time(
    b: &Board,
    policy: Profile,
    line: &[Move],
    want: &BTreeSet<Vec<String>>,
    others: &BTreeSet<Vec<String>>,
) {
    for time in [0, 20, 200] {
        let started = Instant::now();
        let mut e = Exact::new(b, policy, 1);
        e.allow(u64::MAX, Some(started + Duration::from_micros(time)));
        let found = e.variations(b, line, u64::MAX);
        assert!(found.lines.is_subset(want) && found.others.is_subset(others));
        if time == 0 && line.len() > 1 {
            assert!(!found.open.is_empty() && found.lines.is_empty());
        }
        let n = line.len() as u16;
        e.outlasted(b, line, u64::MAX);
        e.excess(b, line, &found.open, u64::MAX);
        e.line(b, n, line, u64::MAX);
        e.conceded(b, n + 2, line, u64::MAX);
        e.defended(b, line, u64::MAX);
        e.usual(b, line, u64::MAX);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

#[test]
fn small_positions_agree_with_the_enumeration() {
    let mut rng = Rng(0x5EED);
    let (mut seen, mut mates) = (0, 0);
    let (count, max) = if cfg!(debug_assertions) {
        (40, 3)
    } else {
        (400, 5)
    };
    while seen < count {
        let Some(b) = position(&mut rng) else {
            continue;
        };
        seen += 1;
        mates += RULES.iter().filter(|&&p| compare(&b, p, max)).count();
    }
    assert!(2 * mates > count, "{mates}");
    if !cfg!(debug_assertions) {
        assert!(CONCEDED.load(Relaxed) > 0);
        assert!(DEFENDED.load(Relaxed) > 0);
        assert!(CUT.load(Relaxed) > 0);
        assert!(OTHERS.load(Relaxed) > 0);
        let count = |x: &AtomicU32| x.load(Relaxed);
        println!("assumed {} sure {}", count(&ASSUMED), count(&SURE));
    }
}

// z028 and z041, where searches with assumed lengths find mates that are too
// short. The rule needs 25 and 23 plies.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn an_assumed_length_never_passes_for_a_proof() {
    let z028 = "3pn4/p2k5/1p7/gN2P4/3S5/n1P6/1P7/9/9 b 2BN2r3g3s4l12p 1";
    let z041 = "9/9/5R3/9/8+B/9/4R4/8L/8k b b4g4s4n3l18p 1";
    for (sfen, least) in [(z028, 25), (z041, 23)] {
        let b = parse(sfen, true).unwrap();
        let mut quick = Exact::new(&b, Profile::MidV3, 64);
        quick.assume(true);
        quick.allow(2_000_000, None);
        quick.minimize(&b, 35, 0);
        assert!(!quick.is_sure(&b, least - 2));
        let mut e = Exact::new(&b, Profile::MidV3, 64);
        let (mut near, mut seen) = (vec![b.clone()], 0);
        for _ in 0..12 {
            let next: Vec<_> = (near.iter())
                .flat_map(|b| legal_moves(b).into_iter().map(|m| b.apply(m)))
                .collect();
            let known = |c: &Board| (0..=15).find(|&h| quick.is_sure(c, h));
            let sure: Vec<_> = next.iter().filter_map(|c| Some((c, known(c)?))).collect();
            for &(c, h) in sure.iter().step_by(1 + sure.len() / 40) {
                e.allow(300_000, None);
                assert_ne!(e.within(c, h).ok(), Some(false), "{} {h}", c.to_sfen());
                seen += 1;
            }
            // Go on through the mates the search knows, assumed or not.
            quick.allow(0, None);
            near = next;
            near.retain(|c| quick.within(c, 34).ok() == Some(true));
            near.truncate(300);
        }

        assert!(seen > 100, "{seen}");
        quick.allow(4_000_000, None);
        assert_ne!(quick.confirm(&b, least - 2), Some(true));
    }
}

#[test]
fn equal_checks_on_the_line_are_reported_apart() {
    let b = parse("8k/6G2/9/9/9/9/9/9/9 b R 1", true).unwrap();
    let mut e = Exact::new(&b, Profile::MidV3, 1);
    let (review, _) = review_exact(&b, "R*1c", &mut e, 100_000).unwrap();
    assert!(review.pvs.complete);
    assert_eq!(review.pvs.lines.len(), 1);
    let others: Vec<_> = review.pvs.others.iter().map(|l| l.join(" ")).collect();
    assert_eq!(others, ["R*1d", "R*1e", "R*1f", "R*1g", "R*1h", "R*1i"]);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn a_strict_mate_lends_its_lengths() {
    let b = parse(Z217, false).unwrap();
    let (mate, _) = compose::derive_proof_first(&b, 2_000_000, true, (60_000, 0), 0, true, 1);
    let mate = mate.unwrap();
    let mut e = Exact::new(&b, Profile::MidV3, 32);
    let upper = e.learn(&b, &mate.strategy);
    assert_eq!(usize::from(upper), mate.upper);
    // The strict mate counts futile blocks and is known without a search.
    assert!(upper > 13);
    e.allow(1, None);
    assert_eq!(e.within(&b, upper).ok(), Some(true));
    e.allow(u64::MAX, None);
    assert_eq!(e.minimize(&b, upper, 0), (Some(13), true));
}

/// Many hands share a board here, so the table keeps losing mates that were
/// already shortened. The search has to end all the same.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn shortening_ends_when_the_table_forgets() {
    let (done, result) = mpsc::channel();
    // A thread of its own, so that an endless search fails the test.
    thread::spawn(move || {
        let b = parse(Z201, false).unwrap();
        let (mate, _) = compose::derive_proof_first(&b, 2_000_000, true, (60_000, 0), 0, true, 1);
        let mut e = Exact::new(&b, Profile::MidV3, 64);
        let upper = e.learn(&b, &mate.unwrap().strategy);
        e.allow(10_000_000, None);
        done.send(e.minimize(&b, upper, 0)).unwrap();
    });
    let result = result.recv_timeout(Duration::from_secs(120));
    assert_eq!(result, Ok((Some(33), true)));
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn lines_of_an_interrupted_round_do_not_hide_others() {
    for (sfen, seed, count) in [
        (
            "9/9/4N1k2/8n/5+BS2/9/9/9/9 b BR18p4l2n3s4gr 1",
            "4e3d 3c4b R*5b 4b3a B*1c 3a2a 5b2b+",
            975,
        ),
        (
            "9/9/2k6/5+R3/2G6/9/+R8/9/9 b L18p3l4n4s3g2b 1",
            "L*7d 7c6b 9g9b 6b6a 9b7b 6a5a 4d4b",
            349,
        ),
    ] {
        let b = parse(sfen, true).unwrap();
        let seed: Vec<_> = seed.split(' ').map(str::to_string).collect();
        let line: Vec<_> = seed.iter().map(|m| Move::from_usi(m).unwrap()).collect();
        let outcome = Search::new(&b, Profile::MidV3, Generator::Staged, 30_000_000)
            .with_memo(true)
            .solve(&b, 7)
            .0;
        let Outcome::Found(solution) = outcome else {
            panic!("{sfen}");
        };
        let all = solution
            .lines
            .into_iter()
            .map(|l| (l.moves, l.surplus))
            .collect();
        let want = common::variations(&all, &seed);
        assert_eq!(want.len(), count);
        let found = Exact::new(&b, Profile::MidV3, 16).variations(&b, &line, 4_000_000);
        assert!(found.rounds > 1);
        assert!(found.open.is_empty() && found.lines == want, "{sfen}");
    }
}

#[test]
fn equal_drops_are_made_next_to_the_king() {
    let b = parse("8k/6G2/9/9/9/9/9/9/9 b R 1", true).unwrap();
    let mut e = Exact::new(&b, Profile::MidV3, 1);
    let far = [Move::from_usi("R*1i").unwrap()];
    // On 1b the king takes the rook.
    let near = e.usual(&b, &far, 100_000);
    assert_eq!(near, [Move::from_usi("R*1c").unwrap()]);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn published_lengths_follow_from_the_third_rule() {
    for (sfen, n, reference) in [
        (Z205, 9, "2a1b L*3d 3f4e N*6g 6h5f 3d3h+ P*7i 6g7i+ 5f6d"),
        (
            Z217,
            13,
            "6f7f R*5d 5a4a 4c3d 7f6g N*5f 6g5f 5d5f N*2f 5f2f 1c3e 3d3e 4a4e",
        ),
    ] {
        let b = parse(sfen, false).unwrap();
        let mut e = Exact::new(&b, Profile::MidV3, 32);
        let mut found = None;
        let s = compose::settle(&b, &mut e, &mut found, None, (60_000, 60_000), 0);
        assert_eq!((s.length, s.exact, s.replaced), (Some(n), true, true));
        let line = found.unwrap().line;
        let seed: Vec<_> = line.iter().map(Move::to_usi).collect();
        let (r, judged) = review_exact(&b, &seed.join(" "), &mut e, 2_000_000).unwrap();
        assert!(r.pvs.complete);
        assert!(judged.iter().all(|j| j.outlasts != Some(true)));
        let reference: Vec<_> = reference.split(' ').map(String::from).collect();
        assert!(r.pvs.lines.contains(&reference));
    }
}

/// After B*7d the attacker can take with 6c7d and is sure to keep a piece in
/// the same seven plies. Taking with 6c7d+ leaves nothing, but the reply is no
/// variation of the published solution all the same.
#[test]
fn a_reply_that_can_leave_a_piece_is_no_variation() {
    let b = parse(Z177, false).unwrap();
    let usi = |line: &str| -> Vec<Move> {
        line.split(' ')
            .map(|m| Move::from_usi(m).unwrap())
            .collect()
    };
    let reference = usi("S*6e 7c6e R*9d B*8d 6c7d 8d6b 7d6c+");
    let other = usi("S*6e 7c6e R*9d B*7d 6c7d+ 6d5d B*6c");
    let mut e = Exact::new(&b, Profile::MidV3, 16);
    let found = e.variations(&b, &reference, 2_000_000);
    assert!(found.open.is_empty());
    assert_eq!(found.lines.len(), 1);
    let reversed = e.variations(&b, &other, 2_000_000);
    assert!(reversed.open.is_empty());
    assert_eq!(found.lines, reversed.lines);
    let seed = "S*6e 7c6e R*9d B*7d 6c7d+ 6d5d B*6c";
    for level in [0, 3] {
        let set = if level == 0 {
            ayazume::pvs::enumerate_profile(&b, seed, 2_000_000, Profile::MidV3).unwrap()
        } else {
            ayazume::pvs::review(&b, seed, None, 2_000_000, Profile::MidV3, level)
                .unwrap()
                .pvs
        };
        assert!(set.complete);
        assert_eq!(set.lines, found.lines);
    }
    let (partial, _) = ayazume::pvs::review_exact(&b, seed, &mut e, 0).unwrap();
    assert!(!partial.pvs.complete && partial.pvs.lines.is_empty());
    assert!(partial
        .unfinished
        .iter()
        .any(|f| f.stage == "Shorten" && f.total_limit == 5));
    let defended = e.defended(&b, &other, 1_000_000);
    assert_eq!(defended[..4], reference[..4]);
}

// Cold table, without a line or a prior proof to guide the checks.
#[test]
fn refute_seven_plies_on_z205_within_ten_thousand_nodes() {
    let b = parse(Z205, false).unwrap();
    let mut e = Exact::new(&b, Profile::MidV3, 16);
    e.allow(10_000, None);
    assert!(!e.within(&b, 7).unwrap());
}

#[test]
fn a_small_budget_leaves_the_answer_open() {
    let b = parse(Z217, false).unwrap();
    let mut e = Exact::new(&b, Profile::MidV3, 1);
    e.allow(500, None);
    assert_eq!(e.minimize(&b, 31, 0), (None, false));
    e.allow(0, None);
    assert!(e.within(&b, 13).is_err());
    // The enumeration gives back the limits it was called with.
    e.allow(u64::MAX, None);
    let line = e
        .within(&b, 13)
        .ok()
        .and_then(|_| e.line(&b, 13, &[], 1_000_000));
    let line = line.unwrap();
    assert!(!e.variations(&b, &line[..11], 1).open.is_empty());
    assert_eq!(e.line(&b, 13, &line, 1_000_000), Some(line));
}

/// Two blocks can lead to the same board: a gold dropped on 2f with one on 4e
/// already, or the other way round. Only the second of them can be taken.
#[test]
fn a_block_is_judged_by_its_own_square() {
    let boards = [
        (
            "9/9/9/4+B4/4Sg2+R/9/5+pNkp/5P2+p/6S2 b NBR14p4l2n2s3g 1",
            "1e2e",
        ),
        (
            "9/9/3+B5/4n4/4S2+R1/7g1/5+pNkp/5P2+p/6S2 b BR14p4l2n2s3g 1",
            "6c5d",
        ),
    ]
    .map(|(sfen, m)| {
        let b = parse(sfen, true).unwrap();
        b.apply(Move::from_usi(m).unwrap())
    });
    let root = parse(Z205, true).unwrap();
    for policy in RULES {
        let answer = |e: &mut Exact, b: &Board| [2, 4].map(|h| e.within(b, h).unwrap());
        let mut shared = Exact::new(&root, policy, 16);
        for b in &boards {
            let fresh = answer(&mut Exact::new(&root, policy, 16), b);
            assert_eq!(answer(&mut shared, b), fresh, "{policy:?}");
        }
    }
}

#[test]
fn running_out_of_checks_refutes_every_length() {
    // The king can only take the gold, and nothing is left to check with.
    let b = parse("8k/7pp/9/9/9/9/9/9/9 b G 1", true).unwrap();
    for policy in RULES {
        let mut e = Exact::new(&b, policy, 1);
        assert!(!e.within(&b, 1).unwrap());
        assert!(!e.within(&b, 3).unwrap());
        let nodes = e.nodes;
        assert!(!e.within(&b, 99).unwrap());
        assert_eq!(e.nodes, nodes, "{policy:?}");
    }
}
