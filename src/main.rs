use ayazume::{
    compose, evidence, parse,
    strict::{self, Strict},
    Generator, Outcome, Profile, Search,
};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let mut args = std::env::args().skip(1);
    let usage =
        "ayazume 'SFEN' [--explicit] [--max 7] [--nodes 1000000] [--eager] [--strict] [--audit]";
    let mut after = None;
    let mut price = false;
    let mut check = 0u64;
    let mut ms = 12000u32;
    let mut save = None;
    let mut verify = None;
    let sfen = args.next().ok_or(usage)?;
    if sfen == "--help" {
        writeln!(
            out,
            "{usage} [--ms 12000] [--check N] [--after USI] [--price] [--proof FILE | --verify FILE]"
        )?;
        return Ok(());
    }
    let (mut explicit, mut eager, mut audit, mut strict_only) = (false, false, false, false);
    let mut max = 7u16;
    let mut budget = 1_000_000u64;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--after" => after = Some(args.next().ok_or(usage)?),
            "--price" => price = true,
            "--ms" => ms = args.next().ok_or(usage)?.parse()?,
            "--check" => check = args.next().ok_or(usage)?.parse()?,
            "--proof" => save = Some(args.next().ok_or(usage)?),
            "--verify" => verify = Some(args.next().ok_or(usage)?),
            "--explicit" => explicit = true,
            "--eager" => eager = true,
            "--audit" => audit = true,
            "--strict" => strict_only = true,
            "--max" => max = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            "--nodes" => budget = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            _ => return Err(usage.into()),
        }
    }
    if !(1..=127).contains(&max) {
        return Err("max must be in 1..=127".into());
    }
    let b = parse(&sfen, explicit)?;
    let policy = if strict_only {
        Profile::Strict
    } else {
        Profile::TailV1
    };
    let g = if eager {
        Generator::Eager
    } else {
        Generator::Staged
    };
    writeln!(out, "sfen={} profile={policy:?}", b.to_sfen())?;
    if let Some(seq) = after.as_ref() {
        if verify.is_some() || save.is_some() || price || check > 0 {
            return Err("--after is for enumeration only".into());
        }
        writeln!(out, "scope=Subtree after={seq}")?;
    }
    if let Some(file) = verify {
        if save.is_some() {
            return Err("choose proof or verify".into());
        }
        use std::io::Read;
        let mut proof = String::new();
        std::fs::File::open(file)?
            .take(16 * 1024 * 1024 + 1)
            .read_to_string(&mut proof)?;
        let n =
            evidence::verify(&b, &proof, budget).ok_or("invalid proof or verification limit")?;
        writeln!(out, "verified=Mate strict_upper={n}")?;
        return Ok(());
    }
    let full = if after.is_none() && (!strict_only || save.is_some()) {
        compose::derive(&b, budget, !eager, ms, check)
    } else {
        None
    };
    let fact = match full.as_ref() {
        Some(mate) => Strict::Upper(mate.upper),
        None if after.is_some() => Strict::Unknown,
        None => strict::search(&b, budget, !eager),
    };
    if let Some(file) = save {
        let mate = full.as_ref().ok_or("strict strategy unavailable")?;
        let encoded = evidence::encode(&b, &mate.strategy, budget)
            .ok_or("export limit or invalid strategy")?;
        let bound = evidence::verify(&b, &encoded, budget).ok_or("independent replay failed")?;
        std::fs::File::create_new(file)?.write_all(encoded.as_bytes())?;
        writeln!(out, "proof=Verified strict_upper={bound}")?;
    }
    if !strict_only && after.is_none() {
        if let Some(p) = full.and_then(|m| m.proposal) {
            writeln!(
                out,
                "proposal={} plies={} surplus={} pv={}",
                if p.surplus == 0 {
                    "Replayed"
                } else {
                    "Surplus"
                },
                p.line.len(),
                p.surplus,
                p.line
                    .iter()
                    .map(|m| m.to_usi())
                    .collect::<Vec<_>>()
                    .join(" ")
            )?;
            if let Some(r) = p.check {
                writeln!(
                    out,
                    "nominal_check={:?} line_valid={}",
                    r.outcome, r.line_valid
                )?;
                for a in r.attackers.iter().chain(&r.defences) {
                    writeln!(
                        out,
                        "ply={} alternatives={} mate={} unknown={}",
                        a.ply, a.alternatives, a.mating_alternatives, a.unknown_alternatives
                    )?;
                }
                if let Some(c) = r.counterexample {
                    writeln!(out, "counterexample={} move={}", c.ply, c.mv.to_usi())?;
                }
            }
        } else {
            writeln!(out, "proposal=Unknown")?;
        }
    }
    if after.is_none() {
        writeln!(out, "strict_dfpn={fact:?}")?;
    }
    if fact == Strict::NoMate {
        writeln!(out, "result=NoMate")?;
        return Ok(());
    }
    if let Strict::Upper(n) = fact {
        max = max.min(u16::try_from(n).unwrap_or(u16::MAX));
    }
    if price {
        let cost = ayazume::price::bounds(&b, max, budget);
        writeln!(
            out,
            "price_history lower={} upper={} visits={}",
            cost.lower,
            cost.upper
                .map_or_else(|| "unknown".into(), |v| v.to_string()),
            cost.visits
        )?;
    }
    let (res, n, deferred) =
        Search::new(&b, policy, g, budget).after(&b, after.as_deref().unwrap_or(""), max)?;
    writeln!(out, "visits={n} deferred={deferred}")?;
    if matches!(res, Outcome::Beyond(_)) && matches!(fact,Strict::Upper(u) if u<=max as usize) {
        return Err("contradiction with verified strict proof".into());
    }
    if audit && !matches!(res, Outcome::Interrupted { .. }) {
        let (replay, _, _) = Search::new(&b, policy, Generator::Replay, budget).after(
            &b,
            after.as_deref().unwrap_or(""),
            max,
        )?;
        if matches!(replay, Outcome::Interrupted { .. }) {
            writeln!(out, "audit=Unknown")?;
        } else if replay != res {
            return Err("generator disagreement".into());
        } else {
            writeln!(out, "audit=Matched")?;
        }
    }
    match res {
        Outcome::Beyond(d) => writeln!(out, "enumeration=Unknown lower_exclusive={d}")?,
        Outcome::Interrupted { exact_length } => writeln!(
            out,
            "enumeration=Unknown reason=Budget exact_length={exact_length:?}"
        )?,
        Outcome::Found(s) => {
            let classes = s.class_keys().len();
            let status = match classes {
                0 => "SurplusOnly",
                1 => "OneClass",
                _ => "MultipleClasses",
            };
            writeln!(out, "enumeration={status} length={} classes={classes} lines={} attack_forks={} defense_forks={} shorter_replies={}",s.length,s.lines.len(),s.attack_forks,s.defense_forks,s.shorter_replies)?;
            for (prefix, replies) in s.forks() {
                let clean = replies.values().filter(|r| r.clean > 0).count();
                writeln!(
                    out,
                    "equal_replies={} clean_replies={clean} ply={} prefix={}",
                    replies.len(),
                    prefix.len() + 1,
                    prefix.join(" ")
                )?;
                for (m, r) in replies {
                    writeln!(
                        out,
                        "reply={m} clean_lines={} surplus_lines={} hidden_lines={}",
                        r.clean, r.surplus, r.hidden
                    )?;
                }
            }
            for l in s.lines {
                writeln!(
                    out,
                    "{} surplus={} hidden_tail={} {}",
                    if l.surplus == 0 {
                        "candidate"
                    } else {
                        "surplus-line"
                    },
                    l.surplus,
                    l.hidden_tail,
                    l.moves.join(" ")
                )?;
            }
        }
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) =>
        {
            std::process::ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::ExitCode::from(2)
        }
    }
}
