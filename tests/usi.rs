//! The engine as a GUI sees it: a process without arguments behind a pipe.
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const FIVE: &str = "position sfen 7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
/// 25 plies, which takes the search for the length about a second.
const LONG: &str =
    "position sfen 2l2S2s/7l+P/5B3/3+Snp1p+p/3n1kl2/7R1/1PPP4+l/3S2N1G/3B1N2+R b P3g10p 1";
const PATIENCE: Duration = Duration::from_secs(60);

struct Engine {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Engine {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Engine {
            input: child.stdin.take().unwrap(),
            child,
            lines,
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap();
    }

    /// Everything up to the first line that begins with `end`.
    fn until(&self, end: &str) -> Vec<String> {
        let mut seen = vec![];
        loop {
            match self.lines.recv_timeout(PATIENCE) {
                Ok(line) => seen.push(line),
                Err(e) => panic!("no {end}: {e}, {seen:?}"),
            }
            if seen[seen.len() - 1].starts_with(end) {
                return seen;
            }
        }
    }

    fn ask(&mut self, position: &str, go: &str) -> Vec<String> {
        self.send(position);
        self.send(go);
        self.until("checkmate")
    }

    fn mate(&mut self, position: &str, go: &str) -> String {
        self.ask(position, go).pop().unwrap()
    }

    fn quits(mut self) {
        self.send("quit");
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("still running");
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_gui_gets_the_line_of_a_mate() {
    for args in [&[][..], &["usi"]] {
        let mut e = Engine::start(args);
        e.send("usi");
        let hello = e.until("usiok");
        assert!(hello[0].starts_with("id name Ayazume"), "{hello:?}");
        assert!(
            hello.iter().any(|l| l.contains("USI_Hash type spin")),
            "{hello:?}"
        );
        assert!(
            hello.iter().any(|l| l.contains("Threads type spin")),
            "{hello:?}"
        );
        e.send("setoption name USI_Hash value 16");
        e.send("setoption name Threads value 2");
        e.send("setoption name USI_Ponder value true");
        e.send("isready");
        assert_eq!(e.until("readyok"), ["readyok"]);
        e.send("usinewgame");
        for go in ["go mate infinite", "go mate 10000"] {
            let log = e.ask(FIVE, go);
            let [.., info, note, answer] = &log[..] else {
                panic!("{log:?}");
            };
            assert_eq!(answer, "checkmate G*2c 2b1a 3b2a+ 1a2a G*2b");
            assert!(
                info.contains(" score mate 5 pv G*2c ") && info.starts_with("info depth 5 "),
                "{info}"
            );
            assert_eq!(note, "info string 最短5手");
        }
        e.quits();
    }
}

#[test]
fn positions_in_a_game_and_bad_ones() {
    let mut e = Engine::start(&[]);
    let after = |moves: &str| format!("{FIVE} moves {moves}");
    assert_eq!(
        e.mate(&after("G*2c 2b1a"), "go mate infinite"),
        "checkmate 3b2a+ 1a2a G*2b"
    );
    // White mates as well, and both kings may be there.
    assert_eq!(
        e.mate(
            "position sfen 4k4/9/9/9/9/9/4p4/9/4K4 w g 9",
            "go mate 10000"
        ),
        "checkmate G*5h"
    );
    for (position, answer) in [
        ("position startpos moves 7g7f 3c3d", "nomate"),
        // The attacker, who has no king, cannot be mated.
        (&after("G*2c"), "nomate"),
        (&after("G*2a 2b1a"), "notimplemented"),
        (&after("2b1a"), "nomate"),
        ("position sfen 4k4/9/9 b G 1", "notimplemented"),
        ("position sfen 4k4", "notimplemented"),
        ("position", "notimplemented"),
    ] {
        let log = e.ask(position, "go mate 10000");
        assert_eq!(log[log.len() - 1], format!("checkmate {answer}"), "{log:?}");
        assert!(log[log.len() - 2].starts_with("info string "), "{log:?}");
    }
    assert!(e.mate(FIVE, "go mate 10000").starts_with("checkmate G*2c"));
    e.quits();
}

#[test]
fn the_rest_of_the_pieces_go_to_the_defender() {
    const BACK: &str = "position sfen 7k1/9/7K1/9/9/9/9/9/9 b R 1";
    let mut e = Engine::start(&[]);
    assert_eq!(e.mate(BACK, "go mate 10000"), "checkmate R*2b 2a3a 2b3b+");
    // With nothing to put between, the check from afar mates at once.
    e.send("setoption name ComplementDefenderHand value false");
    assert_eq!(e.mate(BACK, "go mate 10000"), "checkmate R*4a");
    e.quits();
}

#[test]
fn a_search_can_be_cut_short() {
    let mut e = Engine::start(&[]);
    // Without a limit, and ended before the length is known.
    for pause in [0, 300] {
        e.send(LONG);
        e.send("go mate infinite");
        std::thread::sleep(Duration::from_millis(pause));
        let told = Instant::now();
        e.send("stop");
        let log = e.until("checkmate");
        assert!(told.elapsed() < Duration::from_secs(10), "{log:?}");
        let answer = &log[log.len() - 1];
        assert!(
            answer == "checkmate timeout" || answer.starts_with("checkmate 4i5g "),
            "{log:?}"
        );
    }
    let log = e.ask(LONG, "go mate 1");
    assert_eq!(log[log.len() - 1], "checkmate timeout");
    assert!(log[log.len() - 2].starts_with("info string "), "{log:?}");
    // A new search replaces the one that is running.
    e.send(LONG);
    e.send("go mate infinite");
    e.send(FIVE);
    e.send("go mate infinite");
    e.until("checkmate");
    assert!(e.until("checkmate")[0].contains(" pv G*2c "));
    // Neither does quitting wait for a search.
    e.send(LONG);
    e.send("go mate infinite");
    e.quits();
}

#[test]
fn the_length_is_optional() {
    let mut e = Engine::start(&[]);
    e.send("setoption name LengthSearchMs value 0");
    let log = e.ask(LONG, "go mate infinite");
    assert_eq!(log.len(), 3, "{log:?}");
    assert!(log[1].ends_with("最短かどうかは未確認"), "{log:?}");
    for bad in [
        "LengthSearchMs value x",
        "USI_Hash value 0",
        "Threads value 0",
        "Nothing",
    ] {
        e.send(&format!("setoption name {bad}"));
        assert!(e.until("info string")[0].contains(bad.split(' ').next().unwrap()));
    }
    e.quits();
}

#[test]
fn a_plain_search_answers_with_a_move() {
    let mut e = Engine::start(&[]);
    e.send(FIVE);
    e.send("go infinite");
    std::thread::sleep(Duration::from_millis(500));
    e.send("stop");
    assert_eq!(e.until("bestmove").pop().unwrap(), "bestmove G*2c");
    e.send("position startpos");
    e.send("go btime 0 wtime 0 byoyomi 1000");
    assert_eq!(e.until("bestmove").pop().unwrap(), "bestmove resign");
    e.quits();
}

#[test]
fn nothing_on_the_input_is_no_gui() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ayazume"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    assert_eq!(run(&[]).status.code(), Some(2));
    assert!(run(&["usi"]).status.success());
}
