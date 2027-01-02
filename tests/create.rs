//! The composer against brute force. Only the board and the legal moves are
//! shared with what is tested.
use ayazume::create::{
    diagram::{code, kind, promoted, theirs, Diagram, KING},
    dice::Dice,
    draft::{Draft, Drafts},
    inspect::{inspect, Rival},
    judge::{follow, Answer, Fault, Judge, Keeps, Work},
    level::{
        counted, gauge, level, played, raw, tempting, values, Turn, LONGEST, MEASURES, SCORED,
        SHORTEST, TEMPTING,
    },
    mend::mend,
    motif::{charm, Kind},
    norm::{BIAS, HABITS, NORMS, ORDINARY, PRIZE},
    notation::japanese,
    role::{loose, roles, Role},
    score::{features, measure, score},
    sheet::Sheet,
    tesuji::{mask, tesuji, Tesuji},
    trap::{before, trap},
    undo::{earlier, taking, Step},
    weave::{attach, Attached, Spoilers},
};
use rust_tsume::{
    board::{Board, Move},
    kif::sakui_line_from_kif,
    movegen::{checking_moves, in_check, is_attacked, legal_moves},
    piece::Color,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    process::Command,
};

/// Mates within a few plies, every legal reply counted.
#[derive(Default)]
struct Force(HashMap<(u64, u64, usize), bool>);

impl Force {
    /// Is the king mated within so many plies, whoever is to move?
    fn mates(&mut self, b: &Board, plies: usize) -> bool {
        let key = (b.hash, b.board_hash2, plies);
        if let Some(&known) = self.0.get(&key) {
            return known;
        }
        let attack = b.turn == Color::Black;
        let mut after = legal_moves(b).into_iter().map(|m| b.apply(m));
        let mates = if attack {
            plies > 0 && after.any(|c| in_check(&c, Color::White) && self.mates(&c, plies - 1))
        } else {
            after.all(|c| plies > 0 && self.mates(&c, plies - 1))
        };
        self.0.insert(key, mates);
        mates
    }

    fn length(&mut self, b: &Board, most: usize) -> Option<usize> {
        let odd = (b.turn == Color::Black) as usize;
        (odd..=most).step_by(2).find(|&n| self.mates(b, n))
    }

    /// Is there a line of best moves that leaves the attacker nothing?
    fn is_clean(&mut self, b: &Board, plies: usize) -> bool {
        if plies == 0 {
            return b.hand_black == [0; 7];
        }
        let best = |m: Move| {
            let c = b.apply(m);
            let checks = b.turn == Color::White || in_check(&c, Color::White);
            checks && self.length(&c, plies) == Some(plies - 1) && self.is_clean(&c, plies - 1)
        };
        legal_moves(b).into_iter().any(best)
    }
}

/// Diagrams one or two changes away from a given one.
fn near(d: &Diagram, dice: &mut Dice) -> Diagram {
    let mut d = d.clone();
    for _ in 0..1 + dice.below(2) {
        d = dice.pick(&mut d.changes(2)).unwrap();
    }
    d
}

/// Judge diagrams near small works until every outcome has come up often
/// enough, and hold each against plain search.
fn against_force(starts: &[&str], use_it: fn(&Diagram) -> bool, blocks: bool) {
    const MOST: usize = 5;
    const ENOUGH: usize = 15;
    let mut judge = Judge::new(1_000_000, 10_000_000, 4);
    let mut dice = Dice::new(1);
    let starts: Vec<Diagram> = starts.iter().map(|s| Diagram::parse(s).unwrap()).collect();
    let (mut complete, mut none, mut cooked, mut left) = (0, 0, 0, 0);
    while complete.min(none).min(cooked).min(left) < ENOUGH {
        let d = near(&starts[dice.below(starts.len())], &mut dice);
        let Some(b) = d.board().filter(|_| use_it(&d)) else {
            continue;
        };
        let name = d.sfen();
        let mut force = Force::default();
        // By the rule for blocks a mate may count as shorter.
        let fits = |n: usize, by_force: Option<usize>| match by_force {
            Some(all) => n == all || blocks && n < all,
            None => blocks,
        };
        match judge.judge(&d, 1, MOST as u16, 3) {
            Err(Fault::NoMate) => {
                assert_eq!(force.length(&b, MOST), None, "{name}");
                none += 1;
            }
            Err(Fault::Length) => assert_eq!(force.length(&b, MOST), None, "{name}"),
            Err(Fault::Surplus) => {
                let n = force.length(&b, MOST);
                assert!(n.is_some() || blocks, "{name}");
                if !blocks {
                    assert!(!force.is_clean(&b, n.unwrap()), "{name}");
                }
                left += 1;
            }
            Err(Fault::Cook { ply, check, line }) => {
                assert!(fits(line.len(), force.length(&b, MOST)), "{name}");
                assert_ne!(check, line[ply]);
                let at = line[..ply].iter().fold(b, |b, &m| b.apply(m));
                // Long ones are left to the certificates.
                cooked += force.mates(&at.apply(check), MOST - 1) as usize;
            }
            Ok(w) => {
                let n = w.plies();
                assert!(fits(n, force.length(&b, MOST)), "{name}");
                // At the end nothing helps, or only a block that is taken.
                let replies = legal_moves(&w.at[n]);
                let king = w.at[n].king_sq(Color::White);
                assert!(replies.iter().all(|m| blocks && m.from != king), "{name}");
                assert_eq!(w.at[n].hand_black, [0; 7]);
                let mut beside = vec![];
                for t in &w.tries {
                    let c = w.at[t.ply].apply(t.check).apply(t.reply);
                    assert!(!force.mates(&c, MOST), "{name}");
                    beside.push((t.ply, t.check.to_usi()));
                }
                for m in &w.last {
                    cooked += force.mates(&w.at[n - 1].apply(*m), MOST - 1) as usize;
                    beside.push((n - 1, m.to_usi()));
                }
                // Every check beside the line is accounted for.
                beside.sort();
                let mut all = vec![];
                for ply in (0..n).step_by(2) {
                    let checks = checking_moves(&w.at[ply]);
                    let others = checks.into_iter().filter(|&m| m != w.line[ply]);
                    all.extend(others.map(|m| (ply, m.to_usi())));
                }
                all.sort();
                assert_eq!(beside, all, "{name}");
                complete += (n > 1) as usize;
            }
            // The budget may run out where blocks go on and on.
            Err(Fault::Open) if blocks => {}
            Err(e) => panic!("{name}: {e:?}"),
        }
    }
}

/// A free choice of the piece that blocks is not another defence.
#[test]
fn any_block_on_a_square_is_one_defence() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut dice = Dice::new(1);
    let start = Diagram::parse("7lk/9/7G1/6R2/9/9/9/9/9 b - 1").unwrap();
    let mut found = 0;
    while found < 5 {
        let Ok(w) = judge.judge(&near(&start, &mut dice), 3, 3, 3) else {
            continue;
        };
        let block = w.line[1];
        if block.drop_kind.is_none() {
            continue;
        }
        // All that last as long, by their squares.
        let mut force = Force::default();
        let replies = legal_moves(&w.at[1]).into_iter();
        let long = replies.filter(|&m| force.length(&w.at[1].apply(m), 3) == Some(1));
        let long: Vec<Move> = long.collect();
        let same = long
            .iter()
            .filter(|m| m.drop_kind.is_some() && m.to == block.to);
        if same.clone().count() < 2 || same.count() < long.len() {
            continue;
        }
        assert_eq!(judge.equals(&w), Some(0), "{}", w.diagram.sfen());
        found += 1;
    }
}

/// A block is the only one if with every other piece the attacker mates sooner
/// or has one left over.
#[test]
fn a_block_is_the_only_one_if_no_other_piece_lasts() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut force = Force::default();
    let mut dice = Dice::new(1);
    let (mut alone, mut others) = (0, 0);
    while alone < 10 || others < 10 {
        let Some(b) = Diagram::random(&mut dice).board() else {
            continue;
        };
        for check in checking_moves(&b) {
            let b = b.apply(check);
            let mut drops = legal_moves(&b);
            drops.retain(|m| m.drop_kind.is_some());
            let mut mates = |m: &&Move| force.length(&b.apply(**m), 1) == Some(1);
            let Some(block) = drops.iter().find(&mut mates) else {
                continue;
            };
            let same = |m: &&Move| m.to == block.to && *m != block;
            let rest: Vec<&Move> = drops.iter().filter(same).collect();
            if !rest.iter().all(&mut mates) {
                continue;
            }
            // The attacker mates at once in every case, but with what left?
            let empty = |m: &&&Move| {
                let c = b.apply(***m);
                let ends = legal_moves(&c).into_iter().map(|m| c.apply(m));
                let mut ends = ends.filter(|d| force.length(d, 0) == Some(0));
                ends.all(|d| d.hand_black == [0; 7])
            };
            let equal = rest.iter().filter(empty).count();
            let found = judge.other_drops(&b, block, 1);
            assert_eq!(
                found,
                Some((rest.len(), equal)),
                "{} {block:?}",
                b.to_sfen()
            );
            if equal == 0 && !rest.is_empty() {
                alone += 1;
            } else {
                others += 1;
            }
        }
    }
}

/// What a piece is there for shows when it is out of the game altogether.
#[test]
fn a_piece_has_the_role_that_shows_without_it() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut force = Force::default();
    let mut dice = Dice::new(3);
    let starts = [
        "6nk1/9/6+sS1/9/9/9/9/9/9 b R 1",
        "6b1k/7n1/7G1/9/9/9/9/9/9 b R 1",
        "6rlk/6+P2/7+s+B/6R2/9/9/9/9/9 b - 1",
    ];
    let starts = starts.map(|s| Diagram::parse(s).unwrap());
    let mut count: HashMap<Role, usize> = HashMap::new();
    while Role::ALL
        .iter()
        .any(|r| count.get(r).is_none_or(|&n| n < 5))
    {
        let d = near(&starts[dice.below(3)], &mut dice);
        let Ok(w) = judge.judge(&d, 3, 3, 3) else {
            continue;
        };
        let (n, start) = (w.plies(), &w.at[0]);
        let free = loose(&mut judge, start, &w.line);
        let all = roles(&mut judge, &w);
        assert_eq!(all.len() + 1, w.diagram.pieces());
        let still = |r: Role| all.iter().filter(|x| x.1 == r).count();
        let few = still(Role::Once) + still(Role::Guards) + still(Role::Idle);
        assert_eq!(free, few, "{}", w.diagram.sfen());
        for (s, role) in all {
            *count.entry(role).or_default() += 1;
            // Followed from its square until it moves or is taken.
            let touched = |m: &Move| m.from == Some(s as u8) || m.to as usize == s;
            assert_eq!(role == Role::Acts, w.line.iter().any(touched));
            if role == Role::Acts {
                continue;
            }
            let mut d = w.diagram.clone();
            d.squares[s] = 0;
            let (pieces, rest) = (d.sfen(), start.to_sfen());
            let (pieces, rest) = (
                pieces.split(' ').next().unwrap(),
                rest.split_once(' ').unwrap().1,
            );
            let b = Board::from_sfen_unchecked(&format!("{pieces} {rest}")).unwrap();
            assert_eq!(b.hand_white, start.hand_white);
            let at = Some(&b).filter(|b| !in_check(b, Color::White));
            let at = at.and_then(|b| follow(b, &w.line));
            let Some(at) = at.filter(|at| force.mates(&at[n], 0)) else {
                assert_eq!(role, Role::Holds, "{} {s}", w.diagram.sfen());
                continue;
            };
            let mut missed = HashSet::new();
            for ply in (1..n).step_by(2) {
                let mut others = legal_moves(&at[ply]);
                others.retain(|m| *m != w.line[ply]);
                others.retain(|m| !force.mates(&at[ply].apply(*m), n - ply - 1));
                // Blocks that are taken at once to no avail are none.
                others.retain(|m| {
                    let after = at[ply].apply(*m);
                    let mut takes = checking_moves(&after).into_iter();
                    let mut vain = |t: Move| t.to == m.to && force.mates(&after.apply(t), n - ply);
                    m.drop_kind.is_none() || !takes.any(&mut vain)
                });
                missed.extend(others.iter().map(|m| (ply, m.from, m.to)));
            }
            assert_eq!(
                missed.len() > 1,
                role == Role::Holds,
                "{} {s}",
                w.diagram.sfen()
            );
            assert_eq!(
                missed.len() == 1,
                role == Role::Once,
                "{} {s}",
                w.diagram.sfen()
            );
            if !missed.is_empty() {
                continue;
            }
            let mut cooked = false;
            for ply in (0..n - 1).step_by(2) {
                let mut others = checking_moves(&at[ply]);
                others.retain(|m| *m != w.line[ply]);
                cooked |= others.iter().any(|m| force.mates(&at[ply].apply(*m), 2));
            }
            assert!(!cooked || role == Role::Guards, "{} {s}", w.diagram.sfen());
        }
    }
}

/// A gold that stands idle is found by what it keeps from the defender.
#[test]
fn a_piece_out_of_play_is_idle() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let d = Diagram::parse("6g2/7k1/6Nn1/5R1p1/8+R/9/9/1+B7/G8 b - 1").unwrap();
    let w = judge.judge(&d, 13, 13, 13).unwrap();
    let all = roles(&mut judge, &w);
    let idle: Vec<_> = all.iter().filter(|x| x.1 == Role::Idle).collect();
    assert_eq!(idle, [&(72, Role::Idle)]);
}

/// The best drafts of each kind are kept, and few that end alike.
#[test]
fn a_shelf_of_drafts_keeps_the_best() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut dice = Dice::new(1);
    let start = Diagram::parse("7lk/9/7G1/6R2/9/9/9/9/9 b - 1").unwrap();
    let (mut drafts, mut all) = (Drafts::default(), vec![]);
    assert!(drafts.choose(&mut dice).is_none());
    while all.len() < 30 {
        let d = near(&start, &mut dice);
        let Ok((line, at)) = judge.solve(&d, 3, 5, 3) else {
            continue;
        };
        let Some(x) = Draft::new(&mut judge, &Drafts::default(), &d, line, at) else {
            continue;
        };
        let end = x.line[x.line.len() - 3..].to_vec();
        let kind = (x.only, x.cooked, x.last > 0);
        drafts.place(x.clone());
        assert!(!drafts.place(x), "twice");
        all.push((kind, end));
    }
    let kept: Vec<_> = drafts
        .into_all()
        .map(|x| ((x.only, x.cooked, x.last > 0), x.line))
        .collect();
    for (kind, end) in &all {
        let alike = kept.iter().filter(|(k, l)| k == kind && l.ends_with(end));
        assert!((1..=3).contains(&alike.count()));
    }
}

fn reaches_far(k: usize) -> bool {
    matches!(k, 1 | 5 | 6 | 9 | 12 | 13)
}

/// Without pieces that reach far no block is possible, and all rules for
/// counting plies agree.
#[test]
fn judge_agrees_with_plain_search() {
    let near_only = |d: &Diagram| {
        let far = |&c: &u8| c != 0 && reaches_far(kind(c));
        !d.squares.iter().any(far) && d.hand[1] + d.hand[5] + d.hand[6] == 0
    };
    against_force(&["7g1/6Sk1/8n/9/9/9/9/9/9 b G 1"], near_only, false);
}

#[test]
fn judge_agrees_with_plain_search_past_blocks() {
    let starts = [
        "6+R2/8k/7n1/7p1/9/9/9/9/9 b G 1",
        "7lk/9/7G1/6R2/9/9/9/9/9 b - 1",
    ];
    against_force(&starts, |_| true, true);
}

/// The works shown in docs/create-design.md, with their scores.
const SAMPLES: [(&str, &str, f32); 3] = [
    (
        "6g2/7k1/6Nn1/5R1p1/8+R/9/9/1+B7/9 b - 1",
        "3c2a+ 2b2a 1e1a 2a1a 4d4b+ 1a2a 8h1a 2a1a 4b3a 1a1b G*2b 1b1c 3a1a",
        4.57,
    ),
    (
        "8n/8k/5P2B/5S+P2/3+B5/9/9/9/9 b S 1",
        "1c2b+ 1b2b 4d3c 2b1b S*2a 1b2a 4c4b+ 2a1b 6e2a 1b2a 4b3b 2a1b 3b2b 1b1c 3d2d",
        3.43,
    ),
    (
        "7R1/9/8k/7N1/9/9/9/9/9 b G 1",
        "2d1b+ 1c1b G*2b 1b1c 2b2c 1c1d 2c2d 1d1e 2d2e 1e1f 2e2f 1f1g 2f2g 1g1h 2g2h 1h1i 2h2i",
        2.25,
    ),
];

#[test]
fn samples_are_flawless_and_score_as_measured() {
    for (sfen, line, goal) in SAMPLES {
        let mut judge = Judge::new(50_000, 1_000_000, 8);
        let d = Diagram::parse(sfen).unwrap();
        assert_eq!(d.sfen(), sfen);
        let w = judge.judge(&d, 1, 41, 9).unwrap();
        assert_eq!(w.usi(), line);
        assert!(judge.flaws(&w).unwrap().none());
        // Every other check is refuted, each by a certificate.
        let checks: usize = (0..w.plies())
            .step_by(2)
            .map(|i| checking_moves(&w.at[i]).len() - 1)
            .sum();
        assert_eq!(w.tries.len(), checks);
        let mut f = features(&w);
        measure(&mut judge, &w, &mut f);
        let got = score(&f, w.plies(), 0, 0);
        assert!((got - goal).abs() < 0.05, "{got} for {goal}");
    }
}

#[test]
fn a_shape_ignores_shifts_and_reflection() {
    let d = Diagram::parse(SAMPLES[1].0).unwrap();
    let moved = d.mirrored().shifted(-3, 2);
    assert!(moved.is_none());
    let moved = d.mirrored().shifted(2, 1).unwrap();
    assert_ne!(moved, d);
    assert_eq!(moved.shape(), d.shape());
    assert_ne!(Diagram::parse(SAMPLES[0].0).unwrap().shape(), d.shape());
}

/// All diagrams from which a check and a reply lead to `d`, found by putting
/// two pieces back anywhere and playing on.
fn earlier_by_force(d: &Diagram, capture: bool) -> BTreeSet<Diagram> {
    let mut out = BTreeSet::new();
    let forms = |c: u8| {
        let plain = (0..7).find(|&k| promoted(k) == Some(kind(c)));
        std::iter::once(c).chain(plain.map(move |k| code(k, theirs(c))))
    };
    // The reply undone: a piece put back or in hand, and perhaps a sacrifice.
    let mut middle = vec![];
    for t in (0..81).filter(|&t| theirs(d.squares[t])) {
        let mut lifted = d.clone();
        lifted.squares[t] = 0;
        if d.squares[t] != KING {
            middle.push((lifted.clone(), None));
        }
        for c in forms(d.squares[t]) {
            for s in (0..81).filter(|&s| lifted.squares[s] == 0 && s != t) {
                let mut back = lifted.clone();
                back.squares[s] = c;
                middle.push((back.clone(), None));
                for k in (0..14).filter(|&k| k != 7) {
                    back.squares[t] = code(k, false);
                    middle.push((back.clone(), Some(t)));
                }
            }
        }
    }
    for (m, taken) in middle {
        // Without this most of the time goes into hopeless cases.
        let Some(king) = m.king() else { continue };
        if !m
            .raw()
            .is_some_and(|b| is_attacked(&b, king as u8, Color::Black))
        {
            continue;
        }
        for u in (0..81).filter(|&u| m.squares[u] != 0 && !theirs(m.squares[u])) {
            if taken.is_some_and(|t| t != u) {
                continue;
            }
            let mut lifted = m.clone();
            lifted.squares[u] = 0;
            let mut tries = vec![];
            if kind(m.squares[u]) < 7 {
                let mut back = lifted.clone();
                back.hand[kind(m.squares[u])] += 1;
                tries.push(back);
            }
            for c in forms(m.squares[u]) {
                for s in (0..81).filter(|&s| lifted.squares[s] == 0 && s != u) {
                    let mut back = lifted.clone();
                    back.squares[s] = c;
                    tries.push(back);
                }
            }
            if capture {
                // What the check took is in hand now.
                let held = (0..7).filter(|&k| d.hand[k] > 0);
                let prey: Vec<(usize, u8)> = held
                    .flat_map(|k| [Some(k), promoted(k)].map(|q| (k, q)))
                    .filter_map(|(k, q)| Some((k, code(q?, true))))
                    .collect();
                let on = |x: &Diagram, &(k, c): &(usize, u8)| {
                    let mut x = x.clone();
                    x.squares[u] = c;
                    x.hand[k] = x.hand[k].checked_sub(1)?;
                    Some(x)
                };
                let with = |x: &Diagram| prey.iter().filter_map(|p| on(x, p)).collect::<Vec<_>>();
                tries = tries.iter().flat_map(with).collect();
            }
            for x in tries {
                let Some(b) = x.board() else { continue };
                let leads = checking_moves(&b).into_iter().any(|check| {
                    let after = b.apply(check);
                    b.squares[check.to as usize].is_some() == capture
                        && legal_moves(&after).into_iter().any(|reply| {
                            let took = after.squares[reply.to as usize].is_some();
                            (!took || reply.to == check.to)
                                && Diagram::of(&after.apply(reply)) == *d
                        })
                });
                if leads {
                    out.insert(x);
                }
            }
        }
    }
    out
}

fn undoing_agrees(sfen: &str, capture: bool) {
    let d = Diagram::parse(sfen).unwrap();
    let mut got = BTreeSet::new();
    let steps = if capture { taking(&d) } else { earlier(&d) };
    for s in steps {
        let Some(b) = s.diagram.board() else { continue };
        // The plies lead back, where the rules allow them.
        let allowed = checking_moves(&b).contains(&s.check)
            && legal_moves(&b.apply(s.check)).contains(&s.reply);
        if allowed {
            let end = b.apply(s.check).apply(s.reply);
            assert_eq!(Diagram::of(&end), d);
            got.insert(s.diagram);
        }
    }
    let want = earlier_by_force(&d, capture);
    assert!(!want.is_empty());
    assert_eq!(got, want);
}

#[test]
fn undoing_finds_every_position_two_plies_back() {
    undoing_agrees("8k/9/7G1/9/9/9/9/9/9 b - 1", false);
}

#[test]
fn undoing_finds_promotions() {
    undoing_agrees("6k2/9/5+P3/9/9/9/9/9/9 b - 1", false);
}

#[test]
fn undoing_finds_captures() {
    undoing_agrees("8k/9/7G1/9/9/9/9/9/9 b P 1", true);
    assert!(taking(&Diagram::parse("8k/9/7G1/9/9/9/9/9/9 b - 1").unwrap()).is_empty());
}

/// Small complete works, the tesuji they have to show, and where.
const TESUJI: [(&str, &[(Tesuji, usize)]); 8] = [
    ("7+nk/4R4/6G2/6R2/9/9/9/9/9 b - 1", &[(Tesuji::Spared, 2)]),
    ("7nk/9/9/6P2/5B3/9/9/9/9 b RL 1", &[(Tesuji::Dearer, 0)]),
    (
        "8k/5b+RLs/9/9/9/9/9/9/9 b SP 1",
        &[
            (Tesuji::Cleared, 0),
            (Tesuji::Hold, 2),
            (Tesuji::Stopped, 2),
        ],
    ),
    (
        "7p1/7k1/6R1R/9/9/9/9/9/9 b P 1",
        &[(Tesuji::Declined, 0), (Tesuji::Back, 4)],
    ),
    (
        "5pk2/6nL1/6S2/7S1/9/9/9/9/9 b L 1",
        &[(Tesuji::Replaced, 2), (Tesuji::Afar, 2)],
    ),
    (
        "7k1/5n3/6S2/+R8/3g5/9/9/9/9 b - 1",
        &[(Tesuji::Generous, 1), (Tesuji::Bare, 1)],
    ),
    (
        "4rk1s1/4p2s1/4Br1S1/9/9/9/9/9/9 b GN 1",
        &[(Tesuji::Crossing, 0)],
    ),
    (
        "4k4/4nP1P1/6+B2/3L5/9/9/9/9/9 b L 1",
        &[(Tesuji::Double, 0)],
    ),
];

#[test]
fn tesuji_are_told_from_what_would_change() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    for (sfen, want) in TESUJI {
        let d = Diagram::parse(sfen).unwrap();
        let w = judge.judge(&d, 1, 9, 5).unwrap();
        let got = tesuji(&mut judge, &w.line, &w.at);
        for (t, ply) in want {
            let here = got.iter().any(|x| x.tesuji == *t && x.ply == *ply);
            assert!(here, "{} at {ply}: {got:?}", t.name());
        }
    }
    // A knight that steps in the way next to its king is nothing special.
    let d = Diagram::parse("7nn/7pk/9/9/7+R1/9/9/9/9 b GN 1").unwrap();
    let w = judge.judge(&d, 1, 9, 5).unwrap();
    assert_eq!(mask(&tesuji(&mut judge, &w.line, &w.at)), 0, "{}", w.usi());
}

/// What holds if the defender had nothing in hand must not be taken for what
/// holds.
#[test]
fn imagined_positions_leave_no_trace() {
    let bare = |b: &Board| {
        let mut b = b.clone();
        b.hand_white = [0; 7];
        Board::from_sfen_unchecked(&b.to_sfen()).unwrap()
    };
    let mut plain = Judge::new(5_000, 100_000, 1);
    let mut mixed = Judge::new(5_000, 100_000, 1);
    let mut differ = [0; 2];
    for (sfen, _) in TESUJI {
        let b = Diagram::parse(sfen).unwrap().board().unwrap();
        for check in checking_moves(&b) {
            let b = b.apply(check);
            let (without, with) = (mixed.within(&bare(&b), 4), mixed.within(&b, 4));
            assert_eq!(with, plain.within(&b, 4), "{} {sfen}", check.to_usi());
            differ[0] += (without != with) as usize;
            for reply in legal_moves(&b) {
                let b = b.apply(reply);
                let won = |j: &mut Judge, b: &Board| j.wins(b).map(|x| x.0);
                let (without, with) = (won(&mut mixed, &bare(&b)), won(&mut mixed, &b));
                assert_eq!(with, won(&mut plain, &b), "{}", b.to_sfen());
                differ[1] += (without != with) as usize;
            }
        }
    }
    assert!(differ.iter().all(|&n| n > 0), "{differ:?}");
}

/// A step put before a work against all of it judged anew.
#[test]
fn a_step_holds_if_the_whole_does() {
    let mut judge = Judge::new(20_000, 400_000, 4);
    let (mut whole, mut cooked, mut broken) = (0, 0, 0);
    for (sfen, _) in &TESUJI[2..7] {
        let w = judge
            .judge(&Diagram::parse(sfen).unwrap(), 1, 9, 5)
            .unwrap();
        let mut spoilers = Spoilers::new();
        let steps: Vec<Step> = earlier(&w.diagram);
        for s in steps.iter().chain(&taking(&w.diagram)) {
            let mut line = vec![s.check, s.reply];
            line.extend(&w.line);
            let got = attach(&mut judge, &mut spoilers, 20_000, s, &w);
            let want = judge.keeps(&s.diagram, &line, &[]);
            match (got, want) {
                (Attached::Whole(x, more), Keeps::Yes(y)) => {
                    whole += 1;
                    assert_eq!((&x.line, &x.diagram), (&line, &s.diagram));
                    assert_eq!(x.at.len(), y.at.len());
                    // One other defence may go on in more ways than one.
                    let old = judge.equals(&w).unwrap();
                    let all = judge.equals(&y).unwrap();
                    assert!(all >= old + more && (more > 0 || all == old), "{all} {old}");
                }
                (Attached::Cooked(check), Keeps::Cook(0, _)) => {
                    cooked += 1;
                    let b = s.diagram.board().unwrap();
                    let answer = judge.answer(&b.apply(check), &mut vec![]);
                    assert!(matches!(answer, Answer::Mates), "{}", s.diagram.sfen());
                }
                (Attached::Broken, Keeps::Broken) => broken += 1,
                // A reply that lasts longer is looked for last, and what one
                // way leaves open the other need not.
                (Attached::Cooked(_), Keeps::Broken) | (_, Keeps::Open) => {}
                (got, want) => {
                    let got = match got {
                        Attached::Whole(..) => "whole",
                        Attached::Cooked(_) => "cooked",
                        Attached::Broken => "broken",
                    };
                    let want = match want {
                        Keeps::Yes(_) => "whole",
                        Keeps::Cook(..) => "cooked",
                        _ => "broken",
                    };
                    panic!("{} {got} {want}", s.diagram.sfen());
                }
            }
        }
    }
    assert!(
        whole > 3 && cooked > 3 && broken > 3,
        "{whole} {cooked} {broken}"
    );
}

#[test]
fn a_check_tempts_if_it_is_not_seen_through_at_once() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    // Two gold drops, and both mate.
    let b = Diagram::parse("8k/9/7P1/9/9/9/9/9/9 b G 1").unwrap();
    let b = b.board().unwrap();
    for m in checking_moves(&b) {
        assert_eq!(tempting(&mut judge, &b, &m), 0);
    }
    // To have many of them makes up for nothing, to have none costs.
    assert_eq!(counted(TEMPTING, 3.0), 0.0);
    assert!(counted(TEMPTING, -1.0) < 0.0);
    assert!(counted(0, 1.0) > 0.0);
}

#[test]
fn motifs_of_the_samples() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut kinds = |i: usize| {
        let d = Diagram::parse(SAMPLES[i].0).unwrap();
        let w = judge.judge(&d, 1, 41, 9).unwrap();
        let c = charm(&mut judge, &w);
        let found: Vec<(Kind, usize)> = c.motifs.iter().map(|m| (m.kind, m.ply)).collect();
        found
    };
    let first = kinds(0);
    // The knight, the dragon and the horse are given up.
    assert!(first.contains(&(Kind::Minor, 0)));
    assert!(first.contains(&(Kind::Major, 2)));
    assert!(first.contains(&(Kind::Major, 6)));
    // The rook comes back to the first rank by another piece, so no return.
    assert!(!first.iter().any(|m| m.0 == Kind::Switchback));
    let last = kinds(2);
    assert!(last.contains(&(Kind::Minor, 0)));
    assert!(last.iter().any(|m| m.0 == Kind::Series));
    assert!(last.iter().any(|m| m.0 == Kind::Clean));
}

/// A lance that would not give check as a gold does not decline anything.
#[test]
fn a_lance_that_has_to_stay_one_declines_nothing() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let d = Diagram::parse("8k/9/7Gg/8L/9/9/9/9/9 b - 1").unwrap();
    let w = judge.judge(&d, 3, 3, 3).unwrap();
    assert_eq!(w.usi(), "1d1c 1a2a G*2b");
    let c = charm(&mut judge, &w);
    assert!(c.motifs.iter().all(|m| m.kind != Kind::Unpromoted));
}

fn sample(judge: &mut Judge, i: usize) -> Work {
    let d = Diagram::parse(SAMPLES[i].0).unwrap();
    judge.judge(&d, 1, 41, 9).unwrap()
}

#[test]
fn dealing_keeps_everything() {
    let mut dice = Dice::new(1);
    let (mut first, all) = (0, 200);
    for _ in 0..all {
        let mut dealt = dice.deal(vec![(1, 1.0), (2, 3.0)]);
        first += (dealt[0] == 2) as usize;
        dealt.sort();
        assert_eq!(dealt, [1, 2]);
    }
    // Three times out of four.
    assert!((130..=170).contains(&first), "{first}");
}

#[test]
fn moves_read_as_in_print() {
    for (sfen, usi, want) in [
        ("8k/9/9/9/9/9/9/4G1G2/9 b - 1", "3h4h", "４八金右"),
        ("8k/9/9/9/9/9/9/4G1G2/9 b - 1", "5h4h", "４八金左"),
        ("8k/9/9/9/9/9/9/6G2/5G3 b - 1", "3h4h", "４八金寄"),
        ("8k/9/9/9/9/9/9/6G2/5G3 b - 1", "4i4h", "４八金上"),
        ("8k/9/9/9/9/9/9/9/4GG3 b - 1", "4i4h", "４八金直"),
        ("8k/9/9/9/9/9/9/9/4GG3 b - 1", "5i4h", "４八金左"),
        ("8k/9/9/6S2/9/9/9/9/9 b S 1", "S*2c", "２三銀打"),
        ("8k/9/9/6S2/9/9/9/9/9 b S 1", "3d2c", "２三銀不成"),
        ("8k/9/9/6S2/9/9/9/9/9 b S 1", "3d2c+", "２三銀成"),
        ("8k/9/9/6S2/9/9/9/9/9 b S 1", "S*9i", "９九銀"),
        ("8k/9/9/6S2/9/9/9/9/9 b S 1", "3d4e", "４五銀"),
    ] {
        let b = Diagram::parse(sfen).unwrap().board().unwrap();
        let m = Move::from_usi(usi).unwrap();
        assert_eq!(japanese(&b, &m, None), want);
        let same = japanese(&b, &m, Some(m.to));
        assert_eq!(
            same,
            format!("同{}", want.chars().skip(2).collect::<String>())
        );
    }
}

/// The diagram drawn in a KIF file.
fn drawn(kif: &str) -> Diagram {
    let names = "歩香桂銀金角飛玉と杏圭全馬龍";
    let mut d = Diagram::empty();
    let rows = kif.lines().filter(|l| l.starts_with('|'));
    for (rank, row) in rows.enumerate() {
        let row: Vec<char> = row.chars().skip(1).take(18).collect();
        for (file, cell) in row.chunks(2).enumerate() {
            if let Some(k) = names.chars().position(|c| c == cell[1]) {
                d.squares[rank * 9 + file] = code(k, cell[0] == 'v');
            }
        }
    }
    let held = kif.lines().find_map(|l| l.strip_prefix("先手の持駒："));
    for part in held.unwrap().split('　').filter(|p| *p != "なし") {
        let k = names.chars().position(|c| part.starts_with(c)).unwrap();
        d.hand[k] = match part.chars().nth(1) {
            None => 1,
            Some(c) => "一二三四五六七八九".chars().position(|x| x == c).unwrap() as u8 + 1,
        };
    }
    d
}

#[test]
fn a_sheet_holds_the_work_and_its_variations() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    for i in 0..SAMPLES.len() {
        let w = sample(&mut judge, i);
        let sheet = Sheet::new(&mut judge, &w);
        let kif = sheet.kif(&w, &charm(&mut judge, &w));
        assert_eq!(drawn(&kif), w.diagram);
        // Later branches come first, so the order is turned around.
        let mut parts: Vec<&str> = kif.split("変化：").collect();
        assert_eq!(sakui_line_from_kif(parts.remove(0)).unwrap(), w.line);
        parts.reverse();
        assert_eq!(parts.len(), sheet.variations.len());
        assert!(!parts.is_empty());
        for (v, part) in sheet.variations.iter().zip(parts) {
            assert!(part.starts_with(&format!("{}手", v.ply + 1)));
            assert!(v.ply + v.line.len() <= w.plies());
            assert_ne!(v.line[0], w.line[v.ply]);
            // The defender moves first here.
            let b = w.at[v.ply].apply(v.line[0]);
            assert!(legal_moves(&w.at[v.ply]).contains(&v.line[0]));
            let at = follow(&b, &v.line[1..]).unwrap();
            // No more than a block that is taken may be left.
            let end = &at[v.line.len() - 1];
            let king = end.king_sq(Color::White);
            assert!(legal_moves(end).iter().all(|m| m.from != king));
            assert!(part.contains(&format!("{:4} 詰み", v.ply + v.line.len() + 1)));
        }
        for t in &sheet.temptations {
            let b = w.at[t.ply].apply(t.check);
            assert!(!t.replies.is_empty());
            // Three are enough.
            let all = t.replies.len() < 3;
            assert!(all || !t.sure);
            for reply in legal_moves(&b) {
                let saves = judge.wins(&b.apply(reply)).map(|known| !known.0);
                assert!(saves.is_some() || !t.sure);
                if all || t.replies.contains(&reply) {
                    assert_eq!(saves == Some(true), t.replies.contains(&reply));
                }
            }
        }
    }
}

#[test]
fn a_broken_work_is_mended() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let mut dice = Dice::new(1);
    for i in 0..SAMPLES.len() {
        let w = sample(&mut judge, i);
        let mut left = 2;
        let mut all = w.diagram.changes(3);
        while left > 0 {
            let d = dice.pick(&mut all).unwrap();
            if !matches!(judge.keeps(&d, &w.line, &[]), Keeps::Cook(..)) {
                continue;
            }
            left -= 1;
            let (found, _) = mend(&mut judge, &d, &w.line, 3, &mut dice, None);
            assert_eq!(found.len(), 3);
            for x in found {
                let n = w.plies() as u16;
                let again = judge.judge(&x.diagram, n, n, n).unwrap();
                assert_eq!(x.line, w.line);
                assert_eq!(again.tries.len(), x.tries.len());
                // The line is one of the best, and the only one if the
                // defender has no equal reply.
                if judge.equals(&again) == Some(0) {
                    assert_eq!(again.line, w.line);
                }
            }
        }
    }
}

#[test]
fn mended_works_differ() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let w = sample(&mut judge, 0);
    // With the gold moved away one change is not enough.
    let d = Diagram::parse("5g3/7k1/6Nn1/5R1p1/8+R/9/9/1+B7/9 b - 1").unwrap();
    let (found, _) = mend(&mut judge, &d, &w.line, 3, &mut Dice::new(1), None);
    let all: BTreeSet<&Diagram> = found.iter().map(|x| &x.diagram).collect();
    assert!(!found.is_empty());
    assert_eq!(found.len(), all.len());
    assert!(found.iter().all(|x| x.line == w.line));
}

fn ayazume(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_same_seed_gives_the_same_works() {
    let args = "create --steps 4000 --threads 2 --plies 3-9 --flaws --seed";
    let run = |seed| {
        let args: Vec<&str> = args.split(' ').chain([seed]).collect();
        ayazume(&args)
    };
    let first = run("5");
    assert!(first.lines().count() > 3, "{first}");
    assert_eq!(first, run("5"));
    assert_ne!(first, run("6"));
}

#[test]
fn a_trap_opens_only_without_the_promotion() {
    let mut dice = Dice::new(1);
    let (mut traps, mut starts) = (0, 0);
    for (d, at) in (0..100_000).filter_map(|_| trap(&mut dice)) {
        traps += 1;
        let b = d.board().unwrap();
        let mut other = d.clone();
        other.squares[at] = code(promoted(kind(d.squares[at])).unwrap(), false);
        let front = d.king().unwrap() as u8 + 9;
        let drops = |b: &Board| {
            let pawn = |m: &&Move| m.to == front && m.drop_kind.is_some_and(|k| k.index() == 0);
            legal_moves(b).iter().filter(pawn).count()
        };
        assert_eq!((drops(&b), drops(&other.board().unwrap())), (1, 0));
        for x in before(&d, at) {
            starts += 1;
            let x = x.board().unwrap();
            let checks = checking_moves(&x);
            let here = |m: &&Move| m.to as usize == at && m.from.is_some();
            assert!(checks.iter().filter(here).any(|&m| {
                let promoting = Move { promote: true, ..m };
                let after = x.apply(m);
                let mut next = legal_moves(&after).into_iter().map(|r| after.apply(r));
                !m.promote && checks.contains(&promoting) && next.any(|c| c.hash == b.hash)
            }));
        }
    }
    assert!(traps > 50 && starts > 50, "{traps} {starts}");
}

#[test]
fn every_work_shows_the_wanted_motif() {
    let file = concat!(env!("CARGO_TARGET_TMPDIR"), "/motif.txt");
    std::fs::write(file, "7p1/7k1/6R1R/9/9/9/9/9/9 b P 1\n").unwrap();
    let name = Kind::Unpromoted.name();
    let args = "create --steps 4000 --threads 2 --plies 3-9 --seed 1 --flaws --motif";
    let args = args.split(' ').chain([name, "--from", file]);
    let out = ayazume(&args.collect::<Vec<_>>());
    assert!(out.lines().count() > 1, "{out}");
    assert!(out.lines().all(|l| l.contains(name)), "{out}");
}

#[test]
fn other_mates_are_sorted_by_what_they_spoil() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    for (sfen, ply, check, rival) in [
        ("7R1/5+N2k/9/9/9/9/9/9/9 b G 1", 1, "G*2b", Rival::Cook),
        ("7R1/5+N2k/9/9/9/9/9/9/9 b G 1", 5, "2c2b", Rival::Last),
        // The gold goes a step further and comes back.
        (
            "5S1R1/7G1/8k/6n2/9/6p2/9/9/9 b G 1",
            1,
            "2b2c",
            Rival::Detour,
        ),
        // Pawn and rook are given up in the other order.
        ("6gR1/8k/7P1/7G1/9/9/9/9/9 b S 1", 1, "2c2b+", Rival::Detour),
        ("7R1/8k/9/9/9/9/9/9/9 b BG 1", 3, "B*4f", Rival::Loose),
    ] {
        let d = Diagram::parse(sfen).unwrap();
        let report = inspect(&mut judge, &d, 15).unwrap();
        assert!(!report.is_complete());
        let is = |r: &&(usize, Move, Rival)| r.0 + 1 == ply && r.1.to_usi() == check;
        assert_eq!(report.rivals.iter().find(is).unwrap().2, rival, "{sfen}");
    }
    for i in 0..SAMPLES.len() {
        let w = sample(&mut judge, i);
        let report = inspect(&mut judge, &w.diagram, 41).unwrap();
        assert!(report.is_complete() && report.rivals.is_empty());
        assert!(report.flaws.unwrap().none());
        assert_eq!(report.work.line, w.line);
    }
}

#[test]
fn the_scales_of_a_level_rise() {
    let rising = |q: &[f32]| q.windows(2).all(|w| w[0] <= w[1]) && q[0] < q[q.len() - 1];
    assert!(rising(&PRIZE) && rising(&ORDINARY));
    assert!(NORMS.iter().all(|n| rising(&n.deciles) && n.spread > 0.0));
    // Three out of four prize works stand above three out of four others.
    let (low, high) = (PRIZE.get(5), ORDINARY.get(15));
    assert!(low > high);
}

/// The chances of all moves of a turn add up to one.
fn chances_add_up<const N: usize>(turns: &[Turn<N>], surprise: impl Fn(usize, Turn<N>) -> f32) {
    for (i, t) in turns.iter().enumerate() {
        let each = (0..t.signs.len()).map(|own| {
            let signs = t.signs.clone();
            (-surprise(i, Turn { signs, own })).exp2()
        });
        let sum: f32 = each.sum();
        assert!((sum - 1.0).abs() < 1e-3, "{sum}");
    }
}

#[test]
fn a_surprise_is_a_chance_in_bits() {
    let r = raw(
        &mut gauge(),
        &sample(&mut Judge::new(50_000, 1_000_000, 8), 1),
    );
    assert_eq!(r.checks.len(), r.answers.len() + 1);
    chances_add_up(&r.checks, |i, t| {
        let mut r = r.clone();
        r.checks[i] = t;
        values(&r, &HABITS).1[2 * i]
    });
    chances_add_up(&r.answers, |i, t| {
        let mut r = r.clone();
        r.answers[i] = t;
        values(&r, &HABITS).1[2 * i + 1]
    });
}

#[test]
fn a_level_is_the_sum_of_its_points() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let (mut used, mut scores) = (gauge(), vec![]);
    for i in 0..SAMPLES.len() {
        let w = sample(&mut judge, i);
        let x = level(&raw(&mut used, &w));
        // What the gauge has seen before makes no difference.
        assert_eq!(x, level(&raw(&mut gauge(), &w)));
        let points: Vec<f32> = x.measures.iter().filter_map(|m| m.points).collect();
        assert_eq!((points.len(), x.measures.len()), (SCORED, MEASURES));
        assert!((BIAS + points.iter().sum::<f32>() - x.score).abs() < 1e-4);
        assert_eq!(x.surprises.len(), w.plies());
        assert!((0.0..=100.0).contains(&x.prize) && x.prize <= x.ordinary);
        scores.push(x.score);
    }
    // The last one pushes the king along with a gold, and little else.
    assert!(scores[0] > scores[1] && scores[1] > scores[2]);
}

#[test]
fn a_level_ignores_reflection() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let w = sample(&mut judge, 1);
    let flip = |s: u8| s / 9 * 9 + 8 - s % 9;
    let line = w.line.iter().map(|m| {
        let (from, to) = (m.from.map(flip), flip(m.to));
        Move { from, to, ..*m }
    });
    let other = played(&mut judge, &w.diagram.mirrored(), &line.collect::<Vec<_>>()).unwrap();
    let (a, b) = (raw(&mut gauge(), &w), raw(&mut gauge(), &other));
    assert_eq!((a.given, a.dull, a.last), (b.given, b.dull, b.last));
    let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
    assert!(near(&values(&a, &HABITS).1, &values(&b, &HABITS).1));
}

#[test]
fn only_a_mating_line_is_rated() {
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    let w = sample(&mut judge, 1);
    assert!(played(&mut judge, &w.diagram, &w.line).is_some());
    for n in 0..w.plies() {
        assert!(played(&mut judge, &w.diagram, &w.line[..n]).is_none());
    }
    assert!(played(&mut judge, &w.diagram, &w.line[1..]).is_none());
}

#[test]
fn the_command_rates_a_work() {
    let (sfen, line, _) = SAMPLES[0];
    let found = ayazume(&["create", "--level", sfen]);
    assert!(found.contains(r#""complete":true,"verdict":"#), "{found}");
    let given = ayazume(&["create", "--level", sfen, "--line", line]);
    assert_eq!(
        given,
        found.replace(r#""complete":true"#, r#""complete":null"#)
    );
    let fails = |args: &[&str], why: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .output()
            .unwrap();
        let told = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success() && told.contains(why), "{told}");
    };
    fails(
        &["create", "--level", sfen, "--line", "1a1b"],
        "does not end in mate",
    );
    // One move is less than any prize work has.
    fails(
        &["create", "--level", "8k/9/8P/9/9/9/9/9/9 b G 1"],
        &format!("{SHORTEST} to {LONGEST} plies"),
    );
}

#[test]
fn a_search_for_prize_works_rates_the_level() {
    for aim in ["prize", "only"] {
        let file = format!("{}/{aim}.txt", env!("CARGO_TARGET_TMPDIR"));
        std::fs::write(&file, "6g2/7k1/6Nn1/5R1p1/8+R/9/9/1+B7/9 b - 1\n").unwrap();
        let args = format!(
            "create --aim {aim} --steps 600 --visits 2000 --threads 2 --plies 9-15 --seed 1 --from"
        );
        let out = ayazume(&args.split(' ').chain([&*file]).collect::<Vec<_>>());
        let field = |l: &str, name: &str| {
            let from = l.split_once(&format!("\"{name}\":")).unwrap().1;
            let end = from.find([',', '}']).unwrap();
            from[..end].trim_matches('"').to_string()
        };
        let first = out.lines().next().unwrap();
        let sfen = field(first, "sfen");
        // The level is the one that the work gets on its own.
        let alone = ayazume(&["create", "--level", &sfen]);
        assert_eq!(field(first, "prize"), field(&alone, "prize"), "{sfen}");
        assert_eq!(field(first, "verdict"), field(&alone, "verdict"), "{sfen}");

        let long = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(["create", "--aim", aim, "--plies", "9-31"])
            .output()
            .unwrap();
        assert!(!long.status.success());
    }
}

#[test]
fn a_search_for_tesuji_names_them() {
    let file = concat!(env!("CARGO_TARGET_TMPDIR"), "/tesuji.txt");
    std::fs::write(file, "7+nk/4R4/6G2/6R2/9/9/9/9/9 b - 1\n").unwrap();
    let args = "create --aim tesuji --steps 2000 --threads 2 --plies 5-13 --seed 1 --flaws --from";
    let run = || ayazume(&args.split(' ').chain([file]).collect::<Vec<_>>());
    let out = run();
    assert_eq!(out, run());
    assert!(out.contains(Tesuji::Spared.name()), "{out}");
    let mut judge = Judge::new(50_000, 1_000_000, 8);
    for l in out.lines() {
        let sfen = l.split('"').nth(5).unwrap();
        let w = judge
            .judge(&Diagram::parse(sfen).unwrap(), 5, 13, 9)
            .unwrap();
        let all = tesuji(&mut judge, &w.line, &w.at);
        for t in all {
            let (name, ply) = (t.tesuji.name(), t.ply + 1);
            let shown = format!(r#"{{"name":"{name}","ply":{ply}}}"#);
            assert!(l.contains(&shown), "{shown} {l}");
        }
    }
}
