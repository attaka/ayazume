//! The command prints where the attacker has several equally short moves.
use ayazume::{parse, Generator, Outcome, Profile, Search};
use std::process::Command;

fn run(sfen: &str, args: &[&str]) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_ayazume"))
        .arg(sfen)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{sfen} {args:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().map(str::to_string).collect()
}

fn is_attack(line: &str) -> bool {
    line.starts_with("equal_attacks=") || line.starts_with("attack=")
}

fn is_line(line: &str) -> bool {
    line.starts_with("candidate ") || line.starts_with("surplus-line ")
}

#[test]
fn a_written_example() {
    // The silver may promote or not. If it does not, both the rook and the
    // knight mate the king on 1c, but only the knight leaves nothing in hand.
    let lines = run("9/6B1k/9/6R1S/9/9/9/9/9 b N 1", &["--max", "3"]);
    let at = lines
        .iter()
        .position(|l| l.starts_with("equal_attacks="))
        .unwrap();
    let block: Vec<_> = lines.iter().filter(|l| is_attack(l)).cloned().collect();
    assert_eq!(lines[at..at + block.len()], block);
    assert!(is_line(&lines[at + block.len()]));
    assert!(!lines[..at].iter().any(|l| is_line(l)));
    let want: Vec<_> = EXAMPLE.lines().map(str::to_string).collect();
    assert_eq!(block, want);
}

const EXAMPLE: &str = "\
equal_attacks=2 clean_attacks=1 promotion_only=true ply=1 prefix=
attack=1d2c clean_lines=1 surplus_lines=2 hidden_lines=1
attack=1d2c+ clean_lines=0 surplus_lines=1 hidden_lines=1
equal_attacks=2 clean_attacks=1 promotion_only=false ply=3 prefix=1d2c 1b1c
attack=3d1d clean_lines=0 surplus_lines=1 hidden_lines=0
attack=N*2e clean_lines=1 surplus_lines=0 hidden_lines=0
";

#[test]
fn the_lines_follow_the_library() {
    for (sfen, max, strict) in [
        ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", 5, true),
        ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", 5, false),
        ("8k/9/9/7SB/9/9/9/9/9 b 2S 1", 5, true),
        ("5lk2/9/7GN/5R3/9/9/9/9/9 b N 1", 5, false),
        ("9/5B2k/5S3/7RS/9/9/9/9/9 b N 1", 5, false),
    ] {
        let policy = if strict {
            Profile::Strict
        } else {
            Profile::TailV1
        };
        let b = parse(sfen, false).unwrap();
        let Outcome::Found(s) = Search::new(&b, policy, Generator::Staged, 2_000_000)
            .solve(&b, max)
            .0
        else {
            panic!("{sfen}");
        };
        let mut want = vec![];
        for (prefix, a) in s.attacks() {
            let clean = a.moves.values().filter(|r| r.clean > 0).count();
            want.push(format!(
                "equal_attacks={} clean_attacks={clean} promotion_only={} ply={} prefix={}",
                a.moves.len(),
                a.promotion_only,
                prefix.len() + 1,
                prefix.join(" ")
            ));
            for (m, r) in &a.moves {
                want.push(format!(
                    "attack={m} clean_lines={} surplus_lines={} hidden_lines={}",
                    r.clean, r.surplus, r.hidden
                ));
            }
        }
        let max = max.to_string();
        let mut args = vec!["--max", &max, "--nodes", "2000000"];
        if strict {
            args.push("--strict");
        }
        let lines = run(sfen, &args);
        let got: Vec<_> = lines.iter().filter(|l| is_attack(l)).cloned().collect();
        assert_eq!(got, want, "{sfen} {policy:?}");
        // The summary still counts the same positions.
        let heads = want.iter().filter(|l| l.starts_with("equal_")).count();
        let count = format!("attack_forks={heads} ");
        assert!(lines.iter().any(|l| l.contains(&count)), "{sfen} {count}");
    }
}
