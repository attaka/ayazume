//! MidV2: a block is futile only if the attacker mates in time without the
//! captured piece. Published solutions are compared after the search.
use ayazume::{
    mid::{classify_profile, Verdict},
    parse, Generator, Outcome, Profile, Search,
};

const MINI: &str = "8k/9/7G1/6R2/6L2/9/9/9/9 b p 1";

fn length(sfen: &str, policy: Profile, nodes: u64) -> u16 {
    let b = parse(sfen, false).unwrap();
    let search = Search::new(&b, policy, Generator::Staged, nodes).with_memo(true);
    // The length is exact even if listing every optimal line runs out.
    match search.solve(&b, 15).0 {
        Outcome::Found(s) => s.length,
        Outcome::Interrupted {
            exact_length: Some(n),
        } => n,
        other => panic!("{other:?}"),
    }
}

// The captured piece is needed, but MidV1 still skips the block.
fn check(sfen: &str, solution: &str, nodes: u64, fixed: usize) {
    assert_eq!(length(sfen, Profile::MidV1, nodes), 13);
    assert_eq!(length(sfen, Profile::MidV2, nodes), 15);
    let moves: Vec<_> = solution.split(' ').map(String::from).collect();
    let b = parse(sfen, false).unwrap();
    let outcome = Search::new(&b, Profile::MidV2, Generator::Staged, nodes)
        .with_memo(true)
        .after(&b, &moves[..fixed].join(" "), 15)
        .unwrap()
        .0;
    let Outcome::Found(s) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(s.length, 15);
    assert!(s.lines.iter().any(|l| l.surplus == 0 && l.moves == moves));
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z086_keeps_the_knight_block() {
    check(
        "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1",
        "3f2f N*3g 3h3g 3d2d N*1f 2d1d 3g3d 3b3d 1f2d 1d2d N*3f 3d3f 2f3f 2d3d L*3e",
        4_000_000,
        0,
    );
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimizations")]
fn z161_keeps_the_silver_block() {
    check(
        "9/5pnp1/4l3l/3l2p2/4Pk3/4pBl1G/9/5+R3/9 b 2Srb3g2s3n13p 1",
        "4f1i S*4g 4h4g 4e3e S*4d 3b4d 1i4f 3e4e S*5d 5c5d 4f5g 4e5e 4g4e 5e4e S*4f",
        20_000_000,
        4,
    );
}

#[test]
fn a_block_that_gains_nothing_is_still_skipped() {
    let b = parse(MINI, true).unwrap();
    for generator in [Generator::Staged, Generator::Eager, Generator::Replay] {
        let r = classify_profile(&b, "3d1d", 3, 50_000, generator, Profile::MidV2).unwrap();
        assert_eq!(r.allowance, Some(2));
        assert_eq!(r.blocks[0].1, Verdict::Within);
        assert!(matches!(r.blocks[1].1, Verdict::Collapsed(m) if m.to_usi() == "1d1c"));
    }
    assert!(classify_profile(&b, "3d1d", 3, 10, Generator::Staged, Profile::TailV1).is_err());
}

#[test]
fn memo_agrees_with_path_search() {
    for (sfen, explicit, max) in [
        (MINI, true, 5),
        ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", false, 5),
        ("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false, 5),
        ("8k/9/9/7SB/9/9/9/9/9 b 2S 1", false, 5),
        (
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            false,
            3,
        ),
    ] {
        let b = parse(sfen, explicit).unwrap();
        for policy in [
            Profile::Strict,
            Profile::TailV1,
            Profile::MidV1,
            Profile::MidV2,
        ] {
            let run = |memo| {
                Search::new(&b, policy, Generator::Staged, 5_000_000)
                    .with_memo(memo)
                    .solve(&b, max)
                    .0
            };
            let plain = run(false);
            assert!(!matches!(plain, Outcome::Interrupted { .. }), "{sfen}");
            assert_eq!(run(true), plain, "{sfen} {policy:?}");
        }
    }
}

#[test]
fn memo_rejects_a_return_to_the_fixed_prefix() {
    let root = parse("6l1k/6p2/7R1/7N1/9/9/9/9/9 b G 1", true).unwrap();
    // 2a1a restores the initial board before the proposed gold drop.
    for memo in [false, true] {
        let result = Search::new(&root, Profile::MidV2, Generator::Staged, 500000)
            .with_memo(memo)
            .after(&root, "2c1c 1a2a 1c2c", 5)
            .unwrap();
        assert_eq!(result.0, Outcome::Beyond(5));
    }
}
