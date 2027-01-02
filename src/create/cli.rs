//! `ayazume create`.
use super::{
    diagram::{kind, Diagram, KINDS},
    dice::Dice,
    inspect::{inspect, Report},
    judge::{Fault, Flaws, Judge},
    level::{self, gauge, level, played, raw},
    mend::mend,
    motif::Kind,
    role::Role,
    sheet::Sheet,
    shelf::{appraise, ending, evolve, settle, Aim, Entry, Limit, Plan, Way},
    weave::{weave, Strand},
};
use rust_tsume::board::{sq_to_usi, Move};
use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    io::Write,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const USAGE: &str = "\
ayazume create [--plies 7-15] [--ms 60000 | --steps N] [--threads 4] [--top 5] [--seed N] \
[--aim charm|hard|prize|only|tesuji] [--motif NAME] [--visits N] [--flaws] [--from FILE] [--known FILE]
ayazume create --inspect SFEN [--kif]
ayazume create --level SFEN [--line \"USI MOVES\"]
ayazume create --mend SFEN --line \"USI MOVES\" [--ms 10000] [--top 5]
ayazume create --extend SFEN [--plies N-M] [--ms 60000] [--top 5]";

/// Visits per position for the works to print, and nodes for the lengths.
const SURE: (u64, u64) = (50_000, 1_000_000);
/// Visits per position for a work given by the user.
const PATIENT: (u64, u64) = (500_000, 20_000_000);
/// The longest works looked for.
const LONGEST: usize = 41;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Task {
    Create,
    Inspect(Diagram),
    Level(Diagram),
    Mend(Diagram),
    Extend(Diagram),
}

struct Options {
    task: Task,
    plan: Plan,
    top: usize,
    flaws: bool,
    kif: bool,
    line: Option<String>,
    from: Option<String>,
    known: Option<String>,
}

fn options(args: &mut dyn Iterator<Item = String>) -> Result<Options> {
    let clock = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let mut o = Options {
        task: Task::Create,
        plan: Plan {
            least: 7,
            most: 15,
            // Short enough to type again.
            seed: clock.as_secs() % 1_000_000,
            threads: 4,
            limit: Limit::Time(Duration::from_secs(60)),
            aim: Aim::Charm,
            visits: 2_500,
            given_only: false,
            motif: None,
        },
        top: 5,
        flaws: false,
        kif: false,
        line: None,
        from: None,
        known: None,
    };
    let (mut plies, mut limit, mut visits) = (None, None, None);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--flaws" => {
                o.flaws = true;
                continue;
            }
            "--kif" => {
                o.kif = true;
                continue;
            }
            _ => {}
        }
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--inspect" => o.task = Task::Inspect(Diagram::parse(&value)?),
            "--level" => o.task = Task::Level(Diagram::parse(&value)?),
            "--mend" => o.task = Task::Mend(Diagram::parse(&value)?),
            "--extend" => o.task = Task::Extend(Diagram::parse(&value)?),
            "--line" => o.line = Some(value),
            "--plies" => {
                let (least, most) = value.split_once('-').unwrap_or((&value, &value));
                plies = Some((least.parse()?, most.parse()?));
            }
            "--ms" => limit = Some(Limit::Time(Duration::from_millis(value.parse()?))),
            "--steps" => limit = Some(Limit::Steps(value.parse()?)),
            "--threads" => o.plan.threads = value.parse()?,
            "--top" => o.top = value.parse()?,
            "--seed" => o.plan.seed = value.parse()?,
            "--aim" => {
                o.plan.aim = match value.as_str() {
                    "charm" => Aim::Charm,
                    "hard" => Aim::Hard,
                    "prize" => Aim::Prize,
                    "only" => Aim::Only,
                    "tesuji" => Aim::Tesuji,
                    _ => return Err(USAGE.into()),
                }
            }
            "--motif" => {
                let names = Kind::ALL.map(Kind::name);
                let i = names.iter().position(|&n| n == value);
                let i = i.ok_or_else(|| format!("--motif takes one of {}", names.join(" ")))?;
                o.plan.motif = Some(Kind::ALL[i]);
            }
            "--visits" => visits = Some(value.parse()?),
            "--from" => o.from = Some(value),
            "--known" => o.known = Some(value),
            _ => return Err(USAGE.into()),
        }
    }
    if let Task::Mend(_) = o.task {
        o.plan.limit = Limit::Time(Duration::from_secs(10));
    }
    if let Task::Extend(d) = &o.task {
        let n = Judge::new(PATIENT.0, PATIENT.1, 16)
            .solve(d, 1, LONGEST as u16, 9)
            .map_err(|f| fault(&f))?
            .0
            .len();
        (o.plan.least, o.plan.most) = (n + 2, n + 8);
        o.plan.given_only = true;
    }
    (o.plan.least, o.plan.most) = plies.unwrap_or((o.plan.least, o.plan.most));
    o.plan.limit = limit.unwrap_or(o.plan.limit);
    match o.plan.aim {
        // Deep works take more visits than others to judge.
        Aim::Prize => o.plan.visits = 12_000,
        Aim::Only => o.plan.visits = 20_000,
        Aim::Tesuji => o.plan.visits = 3_000,
        _ => {}
    }
    o.plan.visits = visits.unwrap_or(o.plan.visits);
    let p = &o.plan;
    if !(1..=p.most).contains(&p.least) || p.most > LONGEST {
        return Err(format!("--plies takes lengths up to {LONGEST}, such as 7-15").into());
    }
    if p.aim.levels() && p.most > level::LONGEST {
        return Err(format!(
            "--aim {{prize|only}} takes lengths up to {}",
            level::LONGEST
        )
        .into());
    }
    if !(1..=64).contains(&p.threads) {
        return Err("--threads must be in 1..=64".into());
    }
    Ok(o)
}

/// Nothing printed here holds a quote, a backslash or a control character.
fn quoted(s: &str) -> String {
    format!("\"{s}\"")
}

fn listed(all: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", all.into_iter().collect::<Vec<_>>().join(","))
}

fn piece_at(d: &Diagram, s: usize) -> String {
    let kind = KINDS[kind(d.squares[s])];
    let plus = if kind.is_promoted() { "+" } else { "" };
    let square = sq_to_usi(s as u8);
    quoted(&format!("{plus}{}{square}", kind.sfen_char()))
}

/// What a work is and how it is rated, without the closing brace.
fn work_json(x: &Entry, flaws: &Flaws) -> String {
    let (w, f) = (&x.work, &x.features);
    let motifs = x.charm.motifs.iter().map(|m| {
        format!(
            r#"{{"name":"{}","ply":{},"points":{:.2}}}"#,
            m.kind.name(),
            // What the final position shows goes with the last move.
            (m.ply + 1).min(w.plies()),
            m.points
        )
    });
    let roles = Role::ALL.map(|role| {
        let all = flaws.roles.iter().filter(|x| x.1 == role);
        let all = listed(all.map(|x| piece_at(&w.diagram, x.0)));
        format!(r#""{}":{all}"#, role.name())
    });
    format!(
        concat!(
            r#"{{"plies":{},"sfen":{},"line":{},"rating":{:.2},"charm":{:.2},"score":{:.2},"#,
            r#""motifs":{},"#,
            r#""features":{{"solve":{:.1},"refute":{:.1},"defences":{:.1},"checks":{:.1},"#,
            r#""rank":{:.1},"sacrifices":{},"pieces":{},"hand":{}}},"#,
            r#""flaws":{{"last_move":{},"equal_lines":{},"spare":{}}},"roles":{{{}}},"refuted":{}"#,
        ),
        w.plies(),
        quoted(&w.diagram.sfen()),
        quoted(&w.usi()),
        x.rating,
        x.charm.total(),
        x.hard,
        listed(motifs),
        f.solve,
        f.refute,
        f.defences,
        f.checks,
        f.rank,
        f.sacrifices,
        f.pieces,
        f.hand,
        flaws.last,
        flaws.equal,
        listed(flaws.spare.iter().map(|&s| piece_at(&w.diagram, s))),
        roles.join(","),
        w.tries.len(),
    )
}

fn json(x: &Entry, flaws: &Flaws) -> String {
    let level = x.level.as_ref().map_or(String::new(), |l| {
        let points = l.measures.iter().map(|m| format!("{:.2}", m.apart));
        format!(
            r#","level":{{"verdict":"{}","prize":{},"apart":{}}}"#,
            l.verdict(),
            l.prize.floor(),
            listed(points)
        )
    });
    let tesuji = x.tesuji.iter().map(|t| {
        let (name, ply) = (t.tesuji.name(), t.ply + 1);
        format!(r#"{{"name":"{name}","ply":{ply}}}"#)
    });
    let tesuji = match x.tesuji.len() {
        0 => String::new(),
        _ => format!(r#","tesuji":{}"#, listed(tesuji)),
    };
    format!(
        r#"{}{level}{tesuji},"made":{{"seed":{},"by":{},"from":{}}}}}"#,
        work_json(x, flaws),
        x.seed,
        quoted(x.way.name()),
        x.from.as_ref().map_or("null".into(), |d| quoted(&d.sfen())),
    )
}

/// The diagrams in a file, every SFEN of every line.
fn diagrams(file: &str) -> Result<Vec<Diagram>> {
    let mut all = vec![];
    for line in std::fs::read_to_string(file)?.lines() {
        let words: Vec<_> = line
            .split(['"', '\t', ' ', ','])
            .filter(|w| !w.is_empty())
            .collect();
        for w in words.windows(3).filter(|w| w[0].matches('/').count() == 8) {
            all.extend(Diagram::parse(&format!("{} {} {} 1", w[0], w[1], w[2])));
        }
    }
    Ok(all)
}

/// Once more with a larger budget, in full. None if the work does not hold.
fn confirm(judge: &mut Judge, x: &mut Entry) -> Option<Flaws> {
    let n = x.work.plies() as u16;
    let w = judge.judge(&x.work.diagram, n, n, n).ok()?;
    let flaws = judge.flaws(&w)?;
    x.work = w;
    Some(flaws)
}

fn fault(f: &Fault) -> &'static str {
    match f {
        Fault::Illegal => "illegal",
        Fault::NoMate => "no_mate",
        Fault::Open => "open",
        Fault::Length => "too_long",
        Fault::Surplus => "surplus",
        Fault::Cook { .. } => "cook",
    }
}

fn create(out: &mut impl Write, o: &Options, mut given: Vec<Diagram>) -> Result<()> {
    let load = |file: &Option<String>| file.as_deref().map_or(Ok(vec![]), diagrams);
    let known: HashSet<Diagram> = load(&o.known)?.iter().map(Diagram::shape).collect();
    given.extend(load(&o.from)?);
    let mut judge = Judge::new(SURE.0, SURE.1, 16);
    let (all, tally) = match o.plan.aim {
        Aim::Tesuji => {
            let mut plan = o.plan;
            if !plan.given_only {
                // Chance seldom brings a start, so the first part of the time
                // goes to small works of any kind.
                let share = |part: u32| match plan.limit {
                    Limit::Time(t) => Limit::Time(t * part / 4),
                    Limit::Steps(n) => Limit::Steps(n * u64::from(part) / 4),
                };
                let (first, rest) = (share(1), share(3));
                let small = Plan {
                    most: plan.most.min(11),
                    limit: first,
                    aim: Aim::Charm,
                    ..plan
                };
                let (found, _) = evolve(&small, &given);
                given.extend(found.into_iter().map(|x| x.work.diagram));
                plan.limit = rest;
            }
            let (mut all, tally) = weave(&plan, &given, vec![]);
            all.sort_by(|a, b| b.rating.total_cmp(&a.rating));
            // To measure a work in full takes long.
            let mut chosen: BTreeMap<usize, usize> = BTreeMap::new();
            all.retain(|x: &Strand| {
                let n = chosen.entry(x.work.plies()).or_default();
                let fits = x.work.plies() >= o.plan.least && !x.takes_first();
                *n += fits as usize;
                fits && *n <= 4 * o.top
            });
            let works = all.into_iter().map(|x| {
                let mut y = appraise(&mut judge, &o.plan, x.work, x.equal, Way::Undo);
                y.seed = o.plan.seed;
                y
            });
            (works.collect(), tally)
        }
        _ => evolve(&o.plan, &given),
    };
    let mut by_length: BTreeMap<usize, Vec<(Entry, Flaws)>> = BTreeMap::new();
    for mut x in all {
        let n = x.work.plies();
        let flawed = !o.plan.spares(x.equal) || !x.work.last.is_empty();
        if n < o.plan.least || flawed && !o.flaws {
            continue;
        }
        let chosen = by_length.entry(n).or_default();
        // The order may change a little when everything is measured.
        let alike = |y: &(Entry, Flaws)| ending(&y.0.work) == ending(&x.work);
        if chosen.len() >= 2 * o.top || chosen.iter().any(alike) {
            continue;
        }
        if known.contains(&x.work.diagram.shape()) {
            continue;
        }
        let Some(flaws) = confirm(&mut judge, &mut x) else {
            continue;
        };
        let others = Flaws {
            equal: 0,
            ..flaws.clone()
        };
        if o.plan.spares(flaws.equal) && others.none() || o.flaws {
            settle(&mut judge, &o.plan, &mut x);
            chosen.push((x, flaws));
        }
    }
    for chosen in by_length.values_mut() {
        chosen.sort_by(|a, b| b.0.rating.total_cmp(&a.0.rating));
        for (x, flaws) in chosen.iter().take(o.top) {
            writeln!(out, "{}", json(x, flaws))?;
        }
    }
    eprintln!(
        "seed={} judged={} complete={} cooked={} surplus={} open={}",
        o.plan.seed, tally.judged, tally.complete, tally.cooked, tally.surplus, tally.open
    );
    Ok(())
}

fn look(out: &mut impl Write, o: &Options, d: &Diagram) -> Result<()> {
    let mut judge = Judge::new(PATIENT.0, PATIENT.1, 64);
    let report = match inspect(&mut judge, d, LONGEST as u16) {
        Ok(r) => r,
        Err(f) if o.kif => return Err(fault(&f).into()),
        Err(f) => {
            let (sfen, f) = (quoted(&d.sfen()), fault(&f));
            writeln!(out, r#"{{"sfen":{sfen},"complete":false,"fault":"{f}"}}"#)?;
            return Ok(());
        }
    };
    let complete = report.is_complete();
    let Report {
        work,
        rivals,
        open,
        flaws,
    } = report;
    let known = flaws.is_some();
    let flaws = flaws.unwrap_or_default();
    let x = appraise(&mut judge, &o.plan, work, flaws.equal, Way::Given);
    if o.kif {
        // Here a doubt costs no more than a remark.
        judge.allow(SURE.0);
        let sheet = Sheet::new(&mut judge, &x.work);
        out.write_all(sheet.kif(&x.work, &x.charm).as_bytes())?;
        return Ok(());
    }
    let rivals = rivals.iter().map(|(ply, check, rival)| {
        let (ply, check, name) = (ply + 1, check.to_usi(), rival.name());
        format!(r#"{{"ply":{ply},"check":"{check}","kind":"{name}"}}"#)
    });
    let open = open
        .iter()
        .map(|(ply, check)| format!(r#"{{"ply":{},"check":"{}"}}"#, ply + 1, check.to_usi()));
    writeln!(
        out,
        r#"{},"complete":{complete},"flaws_known":{known},"rivals":{},"open":{}}}"#,
        work_json(&x, &flaws),
        listed(rivals),
        listed(open),
    )?;
    Ok(())
}

fn moves(line: &str) -> Result<Vec<Move>> {
    line.split_whitespace()
        .map(|m| Move::from_usi(m).ok_or_else(|| format!("invalid move {m}").into()))
        .collect()
}

fn rate(out: &mut impl Write, o: &Options, d: &Diagram) -> Result<()> {
    let mut judge = Judge::new(PATIENT.0, PATIENT.1, 64);
    // In published works the search takes some variations for other mates, so
    // a given line is rated as it is.
    let found = match &o.line {
        Some(line) => {
            let w = played(&mut judge, d, &moves(line)?);
            (w.ok_or("--line does not end in mate")?, None)
        }
        None => match inspect(&mut judge, d, level::LONGEST as u16) {
            Ok(r) => {
                let complete = r.is_complete();
                (r.work, Some(complete))
            }
            Err(f) => {
                let (sfen, f) = (quoted(&d.sfen()), fault(&f));
                writeln!(out, r#"{{"sfen":{sfen},"complete":false,"fault":"{f}"}}"#)?;
                return Ok(());
            }
        },
    };
    let (w, complete) = found;
    let lengths = level::SHORTEST..=level::LONGEST;
    if !lengths.contains(&w.plies()) {
        let (least, most) = lengths.into_inner();
        return Err(format!("--level knows prize works of {least} to {most} plies").into());
    }
    let x = level(&raw(&mut gauge(), &w));
    let measures = x.measures.iter().map(|m| {
        format!(
            r#"{{"name":"{}","value":{:.2},"usual":{:.2},"rank":{},"points":{}}}"#,
            m.name,
            m.value + 0.0,
            m.usual,
            m.rank.map_or("null".into(), |r| format!("{r:.0}")),
            m.points.map_or("null".into(), |p| format!("{p:.2}")),
        )
    });
    writeln!(
        out,
        concat!(
            r#"{{"plies":{},"sfen":{},"line":{},"complete":{},"verdict":"{}","#,
            r#""score":{:.2},"prize":{:.0},"ordinary":{:.0},"measures":{},"surprises":{}}}"#
        ),
        w.plies(),
        quoted(&w.diagram.sfen()),
        quoted(&w.usi()),
        complete.map_or("null".into(), |c| c.to_string()),
        x.verdict(),
        x.score,
        // Rounded down, as the verdict goes by full percents.
        x.prize.floor(),
        x.ordinary.floor(),
        listed(measures),
        listed(x.surprises.iter().map(|s| format!("{s:.1}"))),
    )?;
    Ok(())
}

fn repair(out: &mut impl Write, o: &Options, d: &Diagram) -> Result<()> {
    let line = moves(o.line.as_deref().ok_or(USAGE)?)?;
    let mut judge = Judge::new(SURE.0, SURE.1, 16);
    let deadline = match o.plan.limit {
        Limit::Time(t) => Some(Instant::now() + t),
        Limit::Steps(_) => None,
    };
    let mut dice = Dice::new(o.plan.seed);
    // More than asked for, to choose from.
    let (works, count) = mend(&mut judge, d, &line, 4 * o.top, &mut dice, deadline);
    let mut all = vec![];
    for w in works {
        let Some(flaws) = judge.flaws(&w) else {
            continue;
        };
        if flaws.none() || o.flaws {
            let mut x = appraise(&mut judge, &o.plan, w, flaws.equal, Way::Mend);
            (x.from, x.seed) = (Some(d.clone()), o.plan.seed);
            all.push((x, flaws));
        }
    }
    all.sort_by(|a, b| b.0.rating.total_cmp(&a.0.rating));
    for (x, flaws) in all.iter().take(o.top) {
        writeln!(out, "{}", json(x, flaws))?;
    }
    eprintln!(
        "seed={} judged={} broken={} cooked={} open={}",
        o.plan.seed, count.tried, count.broken, count.cooked, count.open
    );
    Ok(())
}

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let o = options(&mut args)?;
    let mut out = std::io::stdout().lock();
    match &o.task {
        Task::Create => create(&mut out, &o, vec![]),
        Task::Extend(d) => create(&mut out, &o, vec![d.clone()]),
        Task::Inspect(d) => look(&mut out, &o, d),
        Task::Level(d) => rate(&mut out, &o, d),
        Task::Mend(d) => repair(&mut out, &o, d),
    }
}
