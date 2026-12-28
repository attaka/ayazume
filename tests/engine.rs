use ayazume::{parse, price};
use std::process::Command;
const FIVE: &str = "7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
const BLOCK: &str = "7lk/9/7G1/6R2/9/9/9/9/9 b sg 1";

#[test]
fn history_cost_and_exhaustion() {
    let root = parse(BLOCK, false).unwrap();
    let full = price::bounds(&root, 5, 100000);
    assert_eq!((full.lower, full.upper), (4, Some(4)));
    let cut = price::bounds(&root, 5, 0);
    assert_eq!((cut.lower, cut.upper), (1, None));
}

#[test]
fn strategy_round_trip() {
    let path = std::env::temp_dir().join(format!("aya-{}-proof", std::process::id()));
    let file = path.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&[FIVE, "--proof", file, "--check", "3000", "--audit"]);
    assert!(output.status.success(), "{:?}", output);
    let log = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "proposal=Replayed plies=5 surplus=0 pv=G*2c 2b1a 3b2a+ 1a2a G*2b",
        "nominal_check=Complete",
        "audit=Matched",
        "enumeration=OneClass",
    ] {
        assert!(log.contains(expected), "{log}");
    }
    assert!(run(&[FIVE, "--verify", file]).status.success());
    assert!(!run(&[BLOCK, "--verify", file]).status.success());
    assert!(!run(&[FIVE, "--verify", file, "--nodes", "1"])
        .status
        .success());
    let proof = std::fs::read_to_string(file).unwrap();
    for bad in [
        proof.replacen("D 1", "D 0", 1),
        proof.replace("G*2c", "P*9i"),
        format!("{proof}D 0\n"),
        proof.replace("D 0", ""),
    ] {
        std::fs::write(file, bad).unwrap();
        assert!(!run(&[FIVE, "--verify", file]).status.success());
    }
    std::fs::remove_file(file).unwrap();
}
