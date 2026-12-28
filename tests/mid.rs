use ayazume::{
    mid::{classify, Verdict},
    parse, Generator, Outcome, Profile, Search,
};

// One king flight, one block mated immediately and one requiring a
// checking recapture before the original allowance can be met.
const MINI: &str = "8k/9/7G1/6R2/6L2/9/9/9/9 b p 1";

#[test]
fn non_block_allowance_and_hidden_pair() {
    let b = parse(MINI, true).unwrap();
    let solve = |policy, gen, cache| {
        Search::new(&b, policy, gen, 50000)
            .with_cache(cache)
            .after(&b, "3d1d", 3)
            .unwrap()
            .0
    };
    assert_eq!(
        solve(Profile::TailV1, Generator::Staged, true),
        Outcome::Beyond(3)
    );
    let result = solve(Profile::MidV1, Generator::Replay, false);
    for gen in [Generator::Staged, Generator::Eager, Generator::Replay] {
        for cache in [false, true] {
            assert_eq!(solve(Profile::MidV1, gen, cache), result);
        }
        let r = classify(&b, "3d1d", 3, 50000, gen).unwrap();
        assert_eq!(r.allowance, Some(2));
        assert_eq!(r.non_blocks[0].to_usi(), "1a2a");
        assert_eq!(r.blocks.len(), 2);
        assert_eq!(r.blocks[0].0.to_usi(), "P*1b");
        assert_eq!(r.blocks[0].1, Verdict::Within);
        assert_eq!(r.blocks[1].0.to_usi(), "P*1c");
        assert!(matches!(r.blocks[1].1, Verdict::Collapsed(m) if m.to_usi() == "1d1c"));
    }
    let Outcome::Found(s) = result else { panic!() };
    assert_eq!(s.length, 3);
    assert_eq!(s.lines.iter().filter(|l| l.surplus == 0).count(), 4);
    assert!(s.lines.iter().all(|l| l.moves[1] != "P*1c"));
}

#[test]
fn unknown_is_not_an_effective_block() {
    let b = parse(MINI, true).unwrap();
    let run = |seq, h, budget| classify(&b, seq, h, budget, Generator::Staged);
    assert!(run("", 3, 100).is_err());
    assert!(run("3d1d 1a2a", 3, 100).is_err());
    for r in [run("3d1d", 3, 0).unwrap(), run("3d1d", 1, 100).unwrap()] {
        assert_eq!(r.allowance, None);
        assert_eq!(r.blocks.len(), 2);
        assert!(r.blocks.iter().all(|(_, v)| *v == Verdict::Unknown));
    }
    let n = run("3d1d", 3, 100).unwrap().visits;
    let r = run("3d1d", 3, n - 1).unwrap();
    assert_eq!(r.blocks[0].1, Verdict::Within);
    assert_eq!(r.blocks[1].1, Verdict::Unknown);
}

#[test]
fn terminal_certificate_agrees_with_exhaustive_replay() {
    let b = parse("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false).unwrap();
    let audit = Search::new(&b, Profile::MidV1, Generator::Replay, 200000)
        .solve(&b, 1)
        .0;
    let fast = Search::new(&b, Profile::MidV1, Generator::Staged, 200000)
        .with_cache(true)
        .solve(&b, 1)
        .0;
    assert_eq!(audit, fast);
    assert!(matches!(fast,Outcome::Found(s) if s.lines[0].hidden_tail));
    let report = classify(&b, "3d1d", 1, 200000, Generator::Staged).unwrap();
    assert_eq!(report.allowance, Some(0));
    assert!(report
        .blocks
        .iter()
        .all(|(_, v)| matches!(v, Verdict::Collapsed(_))));
}

#[test]
fn rook_interference_changes_the_value_of_a_pawn_block() {
    // A reduced two-rook position with only one pawn in the defender's hand.
    for rook in ["8R", "6R2"] {
        let sfen = format!("9/9/np7/p6R1/1k7/{rook}/2L6/9/9 b p 1");
        let b = parse(&sfen, true).unwrap();
        for g in [Generator::Staged, Generator::Replay] {
            let r = classify(&b, "2d2e", 3, 10000, g).unwrap();
            assert_eq!(r.allowance, Some(2));
            assert_eq!(r.blocks.len(), 5);
            for (m, verdict) in r.blocks {
                if rook == "6R2" && m.to_usi() == "P*3e" {
                    assert_eq!(verdict, Verdict::Extends);
                } else {
                    assert!(matches!(verdict, Verdict::Collapsed(_)));
                }
            }
            let result = Search::new(&b, Profile::MidV1, g, 10000)
                .with_cache(g == Generator::Staged)
                .after(&b, "2d2e", 3)
                .unwrap()
                .0;
            if rook == "6R2" {
                assert_eq!(result, Outcome::Beyond(3));
            } else {
                assert!(matches!(result, Outcome::Found(s) if s.length == 3));
            }
        }
    }
}
