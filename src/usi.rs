//! USI front end: a shogi GUI such as ShogiHome runs the solver for its mate
//! searches.
//!
//! `go mate` answers with the line of the command line's
//! `--proof-first --exact-ms`: a verified mate first, then the least length
//! with futile blocks left out, as far as the time goes. `checkmate nomate`
//! is a proof that there is no mate, and `checkmate timeout` says nothing.
use crate::{
    compose::{self, Mate, Proposal, Settled},
    exact::Exact,
    parse, Profile,
};
use rust_tsume::{
    board::{Board, Move},
    control::Control,
    movegen::legal_moves,
    proof::verify_proof_dag_covering,
    tt_dfpn::MAX_THREADS,
    usi::{parse_go, GoParams, STARTPOS_SFEN},
};
use std::io::{BufRead, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Nodes for the line of a mate that was found, as on the command line. They
/// take about two seconds, so a short limit has room for fewer.
const LINE_NODES: u64 = 1_000_000;
const LINE_NODES_PER_MS: u64 = 100;
/// Time for taking a line once its length is settled.
const LINE_MS: u32 = 30_000;
/// Less time than this is of no use to the search for the length.
const LEAST_MS: u32 = 20;
/// Time for a plain `go` without a clock that is understood.
const MOVE_MS: u64 = 3_000;
/// Long mates recurse deeper than the default stack of a thread allows.
const STACK: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    hash_mb: usize,
    threads: usize,
    length_ms: u32,
    complement: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            hash_mb: 256,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().min(4)),
            length_ms: 60_000,
            complement: true,
        }
    }
}

impl Options {
    fn declare(&self) {
        emit(&format!(
            "option name USI_Hash type spin default {} min 1 max 65536",
            self.hash_mb
        ));
        emit(&format!(
            "option name Threads type spin default {} min 1 max {MAX_THREADS}",
            self.threads
        ));
        emit(&format!(
            "option name LengthSearchMs type spin default {} min 0 max 86400000",
            self.length_ms
        ));
        emit(&format!(
            "option name ComplementDefenderHand type check default {}",
            self.complement
        ));
    }

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let bad = || format!("bad value for {name}: {value}");
        match name {
            "USI_Hash" => {
                self.hash_mb = (value.parse().ok())
                    .filter(|n| (1..=65536).contains(n))
                    .ok_or_else(bad)?
            }
            "Threads" => {
                self.threads = (value.parse().ok())
                    .filter(|n| (1..=MAX_THREADS).contains(n))
                    .ok_or_else(bad)?
            }
            "LengthSearchMs" => {
                self.length_ms = (value.parse().ok())
                    .filter(|n| *n <= 86_400_000)
                    .ok_or_else(bad)?
            }
            "ComplementDefenderHand" => self.complement = value.parse().map_err(|_| bad())?,
            // GUIs set this for every engine.
            "USI_Ponder" => {}
            _ => return Err(format!("unknown option {name}")),
        }
        Ok(())
    }
}

/// Is every piece where a game begins, as in a handicap game?
fn is_opening(b: &Board) -> bool {
    let start = Board::from_sfen(STARTPOS_SFEN).expect("valid");
    (b.squares.iter().zip(&start.squares)).all(|(p, s)| p.is_none() || p == s)
}

/// The position of a `position` command, or none if the side to be mated has
/// no king.
fn position(words: &[&str], complement: bool) -> Result<Option<Board>, String> {
    let split = words.iter().position(|w| *w == "moves");
    let (start, moves) = words.split_at(split.unwrap_or(words.len()));
    let moves = moves.get(1..).unwrap_or_default();
    let start: Vec<&str> = match start {
        ["startpos"] => STARTPOS_SFEN.split(' ').collect(),
        ["sfen", fields @ ..] => fields.to_vec(),
        _ => return Err("expected startpos or sfen".into()),
    };
    // The move number is of no use here, and GUIs differ about it.
    let [board, turn, hands, ..] = start[..] else {
        return Err("incomplete SFEN".into());
    };
    let king = if (turn == "b") == (moves.len() % 2 == 0) {
        'k'
    } else {
        'K'
    };
    if !board.contains(king) {
        return Ok(None);
    }
    let sfen = format!("{board} {turn} {hands} 1");
    let mut b = parse(&sfen, true)?;
    // The pieces a handicap leaves out are in nobody's hand.
    if complement && (hands != "-" || !is_opening(&b)) {
        b = parse(&sfen, false)?;
    }
    for word in moves {
        b = Move::from_usi(word)
            .filter(|m| legal_moves(&b).contains(m))
            .map(|m| b.apply(m))
            .ok_or_else(|| format!("illegal move {word}"))?;
    }
    Ok(Some(b))
}

enum Answer {
    Mate(Vec<Move>),
    NoMate,
    Unknown,
}

fn usi(line: &[Move]) -> String {
    line.iter().map(Move::to_usi).collect::<Vec<_>>().join(" ")
}

fn show(line: &[Move], started: Instant, nodes: u64, note: &str) {
    emit(&format!(
        "info depth {n} time {} nodes {nodes} score mate {n} pv {}",
        started.elapsed().as_millis(),
        usi(line),
        n = line.len()
    ));
    emit(&format!("info string {note}"));
}

/// What is known about the length of the line that is shown.
fn describe(plies: usize, surplus: u16, settled: Option<Settled>) -> String {
    let known = settled.and_then(|s| Some((usize::from(s.length?), s.sure, s.exact)));
    let mut note = match known {
        Some((n, _, true)) if plies < n => format!("最も長く逃げると{n}手"),
        Some((n, _, true)) => format!("最短{n}手"),
        Some((n, true, _)) => format!("{n}手以内に詰み。より短い詰みがないかは未確認"),
        _ => format!("{plies}手の詰み手順。最短かどうかは未確認"),
    };
    // By convention a line that leaves nothing in hand goes before one of the
    // right length.
    if known.is_some_and(|(n, sure, exact)| n != plies && (sure || exact)) {
        let clean = if surplus == 0 {
            "駒の余らない"
        } else {
            ""
        };
        note += &format!("。表示は{clean}{plies}手の手順");
    }
    if surplus > 0 {
        note += &format!("。攻方の駒が{surplus}枚余る");
    }
    note
}

/// Search for `limit` milliseconds, or until there is an answer.
fn solve(root: &Board, options: &Options, limit: Option<u64>, stop: &Arc<AtomicBool>) -> Answer {
    let started = Instant::now();
    let ms = limit.map_or(u32::MAX, |t| u32::try_from(t).unwrap_or(u32::MAX));
    let nodes = (u64::from(ms) * LINE_NODES_PER_MS).min(LINE_NODES);
    let (mate, d) = compose::derive_until(
        root,
        nodes,
        ms,
        Arc::clone(stop),
        options.hash_mb,
        options.threads,
    );
    let Some(Mate {
        strategy,
        mut proposal,
        ..
    }) = mate
    else {
        return match d.search {
            "NoMate" => Answer::NoMate,
            _ => Answer::Unknown,
        };
    };
    let left = || {
        let used = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        ms.saturating_sub(used)
    };
    // Time for the length, and then for its line and for replaying that.
    let time = match limit {
        None => (options.length_ms, LINE_MS),
        Some(_) => {
            let (left, line) = (left(), (left() / 8).min(LINE_MS));
            ((left - 2 * line).min(options.length_ms), line)
        }
    };
    let mut settled = None;
    let mut nodes = d.work;
    if time.0 >= LEAST_MS && !stop.load(Ordering::Relaxed) {
        // The search for the length can take long, and a GUI that is told to
        // give up does not wait for an answer.
        if let Some(p) = &proposal {
            let note = format!("{}手以内に詰み。最短の手数を調べています", p.line.len());
            show(&p.line, started, nodes, &note);
        }
        // The published solutions count blocks as MidV3 does.
        let mut exact = Exact::new(root, Profile::MidV3, options.hash_mb);
        exact.stop_on(Some(Arc::clone(stop)));
        let mut settle = |proposal: &mut Option<Proposal>, time| {
            let s = compose::settle(root, &mut exact, proposal, Some(&strategy), time, 0);
            nodes += s.nodes;
            s
        };
        let s = settle(&mut proposal, time);
        settled = Some(s);
        // Time that the length did not need is for its line. One that is two
        // plies short is a conceded line, which is as it should be.
        let plies = proposal.as_ref().map_or(0, |p| p.line.len());
        let off = |n| plies != usize::from(n) && plies + 2 != usize::from(n);
        let missed = s.exact && s.length.is_some_and(off);
        if missed && limit.is_some() && left() / 4 >= LEAST_MS && !stop.load(Ordering::Relaxed) {
            settle(&mut proposal, (left() / 2, left() / 4));
        }
    }
    let (line, surplus) = match proposal {
        Some(p) => (p.line, p.surplus),
        // The mate is proven all the same.
        None => {
            let mut ctl = Control::new(None, None, None);
            match verify_proof_dag_covering(root, &strategy, root.turn, &mut ctl) {
                Ok(Some(proof)) => (proof.pv, 0),
                _ => return Answer::Unknown,
            }
        }
    };
    show(
        &line,
        started,
        nodes,
        &describe(line.len(), surplus, settled),
    );
    Answer::Mate(line)
}

type Root = Result<Option<Board>, String>;

/// The reply to `go mate`, or the move for any other `go`.
fn answer(root: &Root, options: &Options, go: &GoParams, stop: &Arc<AtomicBool>) {
    let limit = match (go.mate, go.infinite) {
        (_, true) => None,
        (true, _) => go.mate_ms,
        _ => Some(go.time_ms.unwrap_or(MOVE_MS)),
    };
    // Some GUIs show nothing for a search that ran out of time, so always
    // give the reason in words.
    let (reply, note) = match root {
        Err(e) => (
            "notimplemented".into(),
            Some(format!("探索できない局面: {e}")),
        ),
        Ok(None) => ("nomate".into(), Some("詰ます玉がない局面".into())),
        Ok(Some(b)) => match solve(b, options, limit, stop) {
            Answer::Mate(line) => (usi(&line), None),
            Answer::NoMate => ("nomate".into(), Some("詰みなし".into())),
            Answer::Unknown => {
                let note = "詰むかどうか分からないまま探索を終了";
                ("timeout".into(), Some(note.into()))
            }
        },
    };
    if let Some(note) = &note {
        emit(&format!("info string {note}"));
    }
    if go.mate {
        return emit(&format!("checkmate {reply}"));
    }
    // An analysis goes on until the GUI ends it.
    while go.infinite && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let first = reply.split(' ').next().filter(|_| note.is_none());
    emit(&format!("bestmove {}", first.unwrap_or("resign")));
}

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        // Nobody is listening any more.
        std::process::exit(0);
    }
}

struct Job {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Job {
    fn start(root: Root, options: Options, go: GoParams) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                let work = || answer(&root, &options, &go, &flag);
                // A GUI waits for its answer even if the search has failed.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
                    emit("info string internal error");
                    emit(if go.mate {
                        "checkmate timeout"
                    } else {
                        "bestmove resign"
                    });
                }
            })?;
        Ok(Job { stop, thread })
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn finish(self) {
        self.stop();
        let _ = self.thread.join();
    }
}

/// Serve a GUI on the standard streams until `quit` or the end of the input.
/// Returns whether there was any command.
pub fn run() -> bool {
    let mut input = std::io::stdin().lock();
    let mut options = Options::default();
    let mut root = position(&["startpos"], false);
    let mut job: Option<Job> = None;
    let mut any = false;
    let mut line = vec![];
    while let Ok(1..) = {
        line.clear();
        input.read_until(b'\n', &mut line)
    } {
        let text = String::from_utf8_lossy(&line);
        let words: Vec<&str> = text.split_whitespace().collect();
        let Some((&command, rest)) = words.split_first() else {
            continue;
        };
        any = true;
        match command {
            "usi" => {
                emit(concat!("id name Ayazume ", env!("CARGO_PKG_VERSION")));
                emit("id author attaka");
                Options::default().declare();
                emit("usiok");
            }
            "isready" => emit("readyok"),
            "setoption" => {
                let value = rest.iter().position(|w| *w == "value");
                let name = rest[..value.unwrap_or(rest.len())].get(1).unwrap_or(&"");
                let value = value.and_then(|i| rest.get(i + 1)).unwrap_or(&"");
                if let Err(e) = options.set(name, value) {
                    emit(&format!("info string {e}"));
                }
            }
            "position" => root = position(rest, options.complement),
            "go" => {
                if let Some(job) = job.take() {
                    job.finish();
                }
                match Job::start(root.clone(), options.clone(), parse_go(&words)) {
                    Ok(started) => job = Some(started),
                    Err(e) => emit(&format!("info string {e}")),
                }
            }
            "stop" | "gameover" => {
                if let Some(job) = &job {
                    job.stop();
                }
            }
            // The process ends without waiting for the search.
            "quit" => break,
            "usinewgame" | "ponderhit" => {}
            _ => emit(&format!("info string unknown command {command}")),
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(words: &str, complement: bool) -> u32 {
        let words: Vec<&str> = words.split(' ').collect();
        let b = position(&words, complement).unwrap().unwrap();
        b.hand_white.iter().map(|&n| u32::from(n)).sum()
    }

    #[test]
    fn omitted_hands() {
        const FIVE: &str = "sfen 7g1/6Sk1/8n/9/9/9/9/9/9 b G 1";
        assert_eq!((hand(FIVE, true), hand(FIVE, false)), (34, 0));
        assert_eq!(hand("sfen 4k4/9/9/9/9/9/9/9/4K4 b G 1", true), 37);
        assert_eq!(hand("sfen 7g1/6Sk1/8n/9/9/9/9/9/9 b Gp 1", true), 1);
        assert_eq!(hand("startpos moves 7g7f", true), 0);
        // Two pieces are left out here.
        const TWO: &str = "sfen lnsgkgsnl/9/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL w - 1";
        assert_eq!(hand(&format!("{TWO} moves 5c5d 7g7f"), true), 0);
    }
}
