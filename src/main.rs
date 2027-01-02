use ayazume::{
    compose, evidence, parse,
    strict::{self, Strict},
    Generator, Outcome, Profile, Search,
};
use rust_tsume::tt_dfpn::MAX_THREADS;

fn print_pvs(out: &mut impl std::io::Write, set: ayazume::pvs::Pvs) -> std::io::Result<()> {
    let variations = set.variations();
    writeln!(
        out,
        "pvs={} target_plies={} count={} twins={} pvs_nodes={}",
        if set.complete {
            "Complete"
        } else {
            "Incomplete"
        },
        set.plies,
        variations.len(),
        set.lines.len() - variations.len(),
        set.visits
    )?;
    for line in &variations {
        writeln!(out, "pvs-line {}", line.join(" "))?;
    }
    let twins = set.lines.iter().filter(|l| !variations.contains(l));
    for line in twins {
        writeln!(out, "pvs-twin {}", line.join(" "))?;
    }
    Ok(())
}

fn print_review(
    out: &mut impl std::io::Write,
    mut review: ayazume::pvs::Review,
) -> std::io::Result<()> {
    let others = std::mem::take(&mut review.pvs.others);
    print_pvs(out, review.pvs)?;
    if let Some((target, open)) = review.attack {
        writeln!(
            out,
            "target_state={target:?} others={} open_checks={open} others_state={}",
            others.len(),
            if open == 0 { "Complete" } else { "Incomplete" }
        )?;
        for line in others {
            writeln!(out, "pvs-other {}", line.join(" "))?;
        }
    }
    writeln!(
        out,
        "review_rounds={} unresolved_forks={} shorter_forks={} strategy_scan={} pending_lines={}",
        review.rounds,
        review.unresolved,
        review.shorter,
        match review.scan_complete {
            Some(true) => "Complete",
            Some(false) => "Incomplete",
            None => "Unavailable",
        },
        review.pending.len()
    )?;
    for (ply, reply, upper) in review.reductions {
        writeln!(
            out,
            "shorter-fork ply={ply} reply={reply} total_upper={upper}"
        )?;
    }
    for fork in review.unfinished {
        writeln!(
            out,
            "unresolved-fork ply={} reply={} stage={} total_limit={}",
            fork.ply, fork.reply, fork.stage, fork.total_limit
        )?;
    }
    for line in review.pending {
        writeln!(out, "pending-line {}", line.join(" "))?;
    }
    Ok(())
}

fn write_equal_move(
    out: &mut impl std::io::Write,
    name: &str,
    mv: &str,
    r: &ayazume::variations::Reply,
) -> std::io::Result<()> {
    writeln!(
        out,
        "{name}={mv} clean_lines={} surplus_lines={} hidden_lines={}",
        r.clean, r.surplus, r.hidden
    )
}

fn write_diag(
    out: &mut impl std::io::Write,
    prefix: &str,
    d: &compose::Diagnosis,
) -> std::io::Result<()> {
    writeln!(
        out,
        "{prefix}_stage={} {prefix}_reason={} {prefix}_search={} {prefix}_work={} {prefix}_entries={} {prefix}_search_ms={} {prefix}_elapsed_ms={} {prefix}_proof={} {prefix}_verify={} {prefix}_replay={} {prefix}_tt_hits={} {prefix}_tt_misses={} {prefix}_tt_replacements={}",
        d.stage,
        d.reason,
        d.search,
        d.work,
        d.entries,
        d.search_ms,
        d.elapsed_ms,
        d.proof,
        d.verify,
        d.replay, d.tt_hits, d.tt_misses, d.tt_replacements
    )
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{IsTerminal, Write};
    let mut out = std::io::stdout().lock();
    let mut args = std::env::args().skip(1);
    let usage =
        "ayazume 'SFEN' [--explicit] [--max 7] [--nodes 1000000] [--eager] [--strict | --compare-rules | --mid | --mid2 | --mid3] [--audit] [--cache]";
    let mut mid = false;
    let mut mid_policy = Profile::MidV1;
    let mut blocks = false;
    let mut compare = false;
    let mut after = None;
    let mut price = false;
    let mut check = 0u64;
    let mut ms = None;
    let mut retry = None;
    let mut save = None;
    let mut verify = None;
    let mut explain_tail = false;
    let mut why = None;
    let mut proposal_only = false;
    let mut pvs = false;
    let mut promotions = false;
    let mut spectrum = None;
    let mut level = 0u8;
    let mut seed = None;
    let mut cache = false;
    let mut refine_ms = None;
    let mut auto_nodes = false;
    let mut threads = 1usize;
    let mut load_proof = None;
    let mut proof_first = false;
    let mut shorten_ms = None;
    let mut exact_ms = None;
    let mut exact = false;
    let first = args.next();
    // A GUI starts an engine without arguments and talks to it over a pipe.
    let piped = first.is_none() && !std::io::stdin().is_terminal();
    if piped || first.as_deref() == Some("usi") {
        drop(out);
        return if ayazume::usi::run() || !piped {
            Ok(())
        } else {
            Err(usage.into())
        };
    }
    let sfen = first.ok_or(usage)?;
    if sfen == "create" {
        drop(out);
        return ayazume::create::cli::run(args);
    }
    if sfen == "--help" {
        writeln!(
            out,
            "ayazume usi\n{usage} [--ms 12000] [--auto-nodes] [--proof-first [--threads N]] [--shorten-ms N] [--exact-ms N | --exact] [--retry NODES MS] [--level 0..50] [--check N] [--after USI] [--explain-tail | --explain-blocks | --why-defense USI] [--price] [--proof FILE | --verify FILE | --from-proof FILE] [--proposal-only [--refine-ms N] | --pvs | --pvs-from USI] [--promotion-lines] [--spectrum NODES]"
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
            "--retry" => {
                retry = Some((
                    args.next().ok_or(usage)?.parse::<u64>()?,
                    args.next().ok_or(usage)?.parse::<u32>()?,
                ))
            }
            "--ms" => ms = Some(args.next().ok_or(usage)?.parse::<u32>()?),
            "--from-proof" => load_proof = Some(args.next().ok_or(usage)?),
            "--shorten-ms" => shorten_ms = Some(args.next().ok_or(usage)?.parse::<u32>()?),
            "--exact-ms" => exact_ms = Some(args.next().ok_or(usage)?.parse::<u32>()?),
            "--exact" => exact = true,
            "--proof-first" => proof_first = true,
            "--auto-nodes" => auto_nodes = true,
            "--threads" => threads = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            "--check" => check = args.next().ok_or(usage)?.parse()?,
            "--proof" => save = Some(args.next().ok_or(usage)?),
            "--verify" => verify = Some(args.next().ok_or(usage)?),
            "--explicit" => explicit = true,
            "--eager" => eager = true,
            "--cache" => cache = true,
            "--audit" => audit = true,
            "--compare-rules" => compare = true,
            "--explain-blocks" => {
                mid = true;
                blocks = true;
            }
            "--mid" => mid = true,
            "--mid2" => {
                mid = true;
                mid_policy = Profile::MidV2;
            }
            "--mid3" => {
                mid = true;
                mid_policy = Profile::MidV3;
            }
            "--strict" => strict_only = true,
            "--max" => max = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            "--nodes" => budget = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            "--why-defense" => why = Some(args.next().ok_or(usage)?),
            "--explain-tail" => explain_tail = true,
            "--refine-ms" => refine_ms = Some(args.next().ok_or(usage)?.parse::<u32>()?),
            "--level" => level = args.next().ok_or(usage)?.parse().map_err(|_| usage)?,
            "--spectrum" => spectrum = Some(args.next().ok_or(usage)?.parse::<u64>()?),
            "--promotion-lines" => promotions = true,
            "--pvs" => pvs = true,
            "--pvs-from" => seed = Some(args.next().ok_or(usage)?),
            "--proposal-only" => proposal_only = true,
            _ => return Err(usage.into()),
        }
    }
    if !(1..=127).contains(&max) {
        return Err("max must be in 1..=127".into());
    }
    if !(1..=MAX_THREADS).contains(&threads) {
        return Err(format!("threads must be in 1..={MAX_THREADS}").into());
    }
    if threads > 1 && !proof_first {
        return Err("--threads requires --proof-first".into());
    }
    if load_proof.is_some()
        && (!(pvs || proposal_only)
            || after.is_some()
            || save.is_some()
            || verify.is_some()
            || retry.is_some()
            || ms.is_some()
            || proof_first
            || auto_nodes
            || eager)
    {
        return Err("--from-proof requires --pvs or --proposal-only without search options".into());
    }
    if shorten_ms.is_some() && (!(proposal_only || pvs) || shorten_ms == Some(0)) {
        return Err(
            "--shorten-ms requires --proposal-only or --pvs and positive milliseconds".into(),
        );
    }
    if exact_ms.is_some() && (!(proposal_only || pvs) || exact_ms == Some(0)) {
        return Err(
            "--exact-ms requires --proposal-only or --pvs and positive milliseconds".into(),
        );
    }
    if exact && !pvs && seed.is_none() {
        return Err("--exact requires --pvs or --pvs-from".into());
    }
    if (exact || exact_ms.is_some()) && level > 0 {
        return Err("--exact and --exact-ms do not take --level".into());
    }
    // The published solutions count blocks as MidV3 does.
    if (exact || exact_ms.is_some()) && !mid {
        mid_policy = Profile::MidV3;
        mid = true;
    }
    if proof_first && !pvs && !proposal_only {
        return Err("--proof-first requires --proposal-only or --pvs".into());
    }
    if spectrum.is_some() && (!pvs || spectrum == Some(0)) {
        return Err("--spectrum requires --pvs and a positive node budget".into());
    }
    if promotions && !pvs && seed.is_none() {
        return Err("--promotion-lines requires --pvs or --pvs-from".into());
    }
    if pvs && seed.is_some() || proposal_only && (pvs || seed.is_some()) {
        return Err("choose one PV mode".into());
    }
    if seed.is_some()
        && (save.is_some() || ms.is_some() || check > 0 || refine_ms.is_some() || eager)
    {
        return Err("incompatible option for --pvs-from".into());
    }
    if retry.is_some()
        && (!pvs
            || seed.is_some()
            || save.is_some()
            || retry.is_some_and(|(n, t)| n == 0 || t == 0))
    {
        return Err("--retry requires --pvs and positive NODES MS, without --proof".into());
    }
    if level > 50 {
        return Err("--level must be in 0..=50".into());
    }
    if level > 0
        && (strict_only
            || compare
            || why.is_some()
            || explain_tail
            || after.is_some()
            || blocks
            || verify.is_some())
    {
        return Err("--level requires PV enumeration".into());
    }
    proposal_only |= pvs || seed.is_some();
    if cache && (proposal_only || explain_tail || verify.is_some()) {
        return Err("--cache requires enumeration".into());
    }
    if refine_ms.is_some() && !proposal_only {
        return Err("--refine-ms requires --proposal-only".into());
    }
    if proposal_only
        && (after.is_some()
            || audit
            || strict_only
            || compare
            || price
            || verify.is_some()
            || explain_tail)
    {
        return Err("incompatible option for --proposal-only".into());
    }
    if mid
        && (strict_only
            || compare
            || explain_tail
            || why.is_some()
            || verify.is_some()
            || price
            || (proposal_only && !pvs && seed.is_none() && exact_ms.is_none()))
    {
        return Err("incompatible option for --mid".into());
    }
    let policy = if mid {
        mid_policy
    } else if strict_only {
        Profile::Strict
    } else {
        Profile::TailV1
    };
    let b = parse(&sfen, explicit)?;
    if blocks {
        use ayazume::mid::{classify_profile, Verdict};
        if save.is_some() || ms.is_some() || audit || eager || check > 0 || proposal_only {
            return Err("incompatible option for --explain-blocks".into());
        }
        let prefix = after
            .as_deref()
            .ok_or("--explain-blocks requires --after USI")?;
        let report = classify_profile(&b, prefix, max, budget, Generator::Staged, policy)?;
        writeln!(
            out,
            "profile={policy:?} allowance={} blocks={} visits={} non_blocks={}",
            report.allowance.map_or("Unknown".into(), |d| d.to_string()),
            report.blocks.len(),
            report.visits,
            report
                .non_blocks
                .iter()
                .map(|m| m.to_usi())
                .collect::<Vec<_>>()
                .join(",")
        )?;
        for (m, v) in report.blocks {
            let note = match v {
                Verdict::Within => "Within　合駒を数えても基準手数以内".into(),
                Verdict::Collapsed(c) => format!(
                    "Collapsed capture={}　この王手で取れば残りの手数は基準以内{}",
                    c.to_usi(),
                    if policy == Profile::MidV3 {
                        "か、前の局面に戻せる"
                    } else {
                        ""
                    }
                ),
                Verdict::Extends => "Extends　基準手数では処理できない".into(),
                Verdict::Unknown => "Unknown　未確定".into(),
            };
            writeln!(out, "block={} verdict={note}", m.to_usi())?;
        }
        return Ok(());
    }
    if let Some(defense) = why {
        if compare
            || strict_only
            || proposal_only
            || explain_tail
            || price
            || audit
            || eager
            || save.is_some()
            || verify.is_some()
            || check > 0
            || ms.is_some()
        {
            return Err("incompatible option for --why-defense".into());
        }
        let prefix = after.as_deref().ok_or("--why-defense requires --after")?;
        write!(
            out,
            "{}",
            ayazume::why::explain(&b, prefix, &defense, max, budget)?
        )?;
        return Ok(());
    }
    let table_mb = std::env::var("RT_TT_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(256);
    let mut solver =
        (exact && seed.is_some()).then(|| ayazume::exact::Exact::new(&b, mid_policy, table_mb));
    let report_pvs = |out: &mut std::io::StdoutLock<'_>,
                      seq: &str,
                      strategy: Option<&ayazume::pvs::StrategyLines>,
                      solver: Option<&mut ayazume::exact::Exact>|
     -> Result<(), Box<dyn std::error::Error>> {
        let mut known = None;
        let (overruns, visits) = if let Some(solver) = solver {
            let (review, judged) = ayazume::pvs::review_exact(&b, seq, solver, budget)?;
            let visits = review.pvs.visits;
            print_review(out, review)?;
            known = Some(judged);
            (vec![], visits)
        } else if level == 0 {
            let (set, overruns) = ayazume::pvs::enumerate_with_overruns(&b, seq, budget, policy)?;
            let visits = set.visits;
            print_pvs(out, set)?;
            (overruns, visits)
        } else {
            let mut review = ayazume::pvs::review(&b, seq, strategy, budget, policy, level)?;
            let visits = review.pvs.visits;
            let overruns = std::mem::take(&mut review.overruns);
            print_review(out, review)?;
            (overruns, visits)
        };
        // The enumeration of a long line rarely finishes. Keep a share for
        // the replies already known to exceed it.
        let spare = budget.saturating_sub(visits).max(budget / 4);
        let judged = match known {
            Some(judged) => judged,
            None => ayazume::pvs::judge(&b, seq, &overruns, spare, policy)?,
        };
        let mut overrun_nodes = 0u128;
        for judged in judged {
            overrun_nodes += u128::from(judged.visits);
            let result = match judged.outlasts {
                Some(true) => "Outlasts",
                Some(false) => "Collapsed",
                None => "Unknown",
            };
            let (ply, reply) = (judged.fork.0 + 1, judged.fork.1.to_usi());
            writeln!(
                out,
                "overrun-fork ply={ply} reply={reply} result={result} nodes={}",
                judged.visits
            )?;
            if judged.outlasts != Some(true) {
                continue;
            }
            use ayazume::pvs::Longer;
            let note = match judged.longer {
                Some(Longer::Surplus) => {
                    "over=2 surplus=Forced　2手長いが、攻方は必ず駒を余らせられる"
                }
                Some(Longer::Clean) => {
                    "over=2 surplus=Avoidable　2手長く、玉方は駒を余らせない順を選べる"
                }
                Some(Longer::Futile) => "over=Futile　2手長い変化を基準にすれば省ける合駒",
                Some(Longer::Beyond) => "over=Beyond2　指定手数に2手足しても詰みを強制できない",
                None => "over=Unknown　未確定",
            };
            writeln!(out, "longer-fork ply={ply} reply={reply} {note}")?;
        }
        let total = u128::from(visits) + overrun_nodes;
        writeln!(
            out,
            "total_review_nodes={total} overrun_nodes={overrun_nodes}"
        )?;
        if promotions {
            let mut promotion_nodes = 0u128;
            let seeds = ayazume::pvs::promotion_seeds(&b, seq)?;
            let cap = budget.checked_div(seeds.len() as u64).unwrap_or(0);
            for line in seeds {
                let alt = line.join(" ");
                let set = if level == 0 {
                    ayazume::pvs::enumerate_profile(&b, &alt, cap, policy)?
                } else {
                    ayazume::pvs::review(&b, &alt, None, cap, policy, level)?.pvs
                };
                promotion_nodes += u128::from(set.visits);
                writeln!(
                    out,
                    "attack-seed complete={} nodes={} usi={alt}",
                    set.complete, set.visits
                )?;
                for v in set.lines {
                    writeln!(out, "attack-line {}", v.join(" "))?;
                }
            }
            writeln!(
                out,
                "promotion_nodes={promotion_nodes} total_with_promotions={}",
                total + promotion_nodes
            )?;
        }
        Ok(())
    };
    if let Some(seq) = seed {
        report_pvs(&mut out, &seq, None, solver.as_mut())?;
        return Ok(());
    }
    if explain_tail {
        if compare
            || strict_only
            || save.is_some()
            || verify.is_some()
            || price
            || check > 0
            || ms.is_some()
            || audit
            || eager
        {
            return Err("incompatible option for --explain-tail".into());
        }
        let prefix = after
            .as_deref()
            .ok_or("--explain-tail requires --after USI")?;
        if prefix.split_whitespace().count() > usize::from(max) {
            return Err("prefix exceeds --max".into());
        }
        let outcome = ayazume::explain::explain_tail(&b, prefix, budget)?;
        writeln!(out, "sfen={} profile=TailV1", b.to_sfen())?;
        writeln!(out, "scope=Subtree after={prefix}")?;
        write!(out, "{}", ayazume::explain::render(&outcome))?;
        return Ok(());
    }
    let g = if eager {
        Generator::Eager
    } else {
        Generator::Staged
    };
    if compare {
        if strict_only || save.is_some() || verify.is_some() || price || check > 0 || ms.is_some() {
            return Err("--compare-rules only supports enumeration options".into());
        }
        let prefix = after.as_deref().unwrap_or("");
        writeln!(
            out,
            "sfen={} max={max} nodes={budget} generator={g:?} after={prefix}",
            b.to_sfen()
        )?;
        let mut lengths = [None; 2];
        for (index, profile) in [Profile::Strict, Profile::TailV1].into_iter().enumerate() {
            let search = |generator| {
                Search::new(&b, profile, generator, budget)
                    .with_cache(cache && generator != Generator::Replay)
                    .after(&b, prefix, max)
            };
            let (result, visits, _) = search(g)?;
            let audit_status = if !audit {
                "Off"
            } else if matches!(result, Outcome::Interrupted { .. }) {
                "Unknown"
            } else {
                match search(Generator::Replay)?.0 {
                    Outcome::Interrupted { .. } => "Unknown",
                    replay if replay == result => "Matched",
                    _ => return Err("generator disagreement".into()),
                }
            };
            write!(
                out,
                "profile={profile:?} visits={visits} audit={audit_status} "
            )?;
            match result {
                Outcome::Found(solution) => {
                    lengths[index] = Some(solution.length);
                    let hidden = solution
                        .lines
                        .iter()
                        .filter(|line| line.hidden_tail)
                        .count();
                    writeln!(
                        out,
                        "enumeration=Complete length={} lines={} hidden_tail_lines={hidden}",
                        solution.length,
                        solution.lines.len()
                    )?;
                }
                Outcome::Beyond(d) => writeln!(out, "enumeration=Unknown lower_exclusive={d}")?,
                Outcome::Interrupted { exact_length } => writeln!(
                    out,
                    "enumeration=Unknown reason=Budget exact_length={exact_length:?}"
                )?,
            }
        }
        if let [Some(strict), Some(tail)] = lengths {
            let delta = strict
                .checked_sub(tail)
                .ok_or("TailV1 longer than Strict")?;
            writeln!(out, "strict_minus_tail={delta}")?;
        } else {
            writeln!(out, "strict_minus_tail=Unknown")?;
        }
        return Ok(());
    }
    writeln!(out, "sfen={} profile={policy:?}", b.to_sfen())?;
    if let Some(seq) = after.as_ref() {
        if verify.is_some() || save.is_some() || price || check > 0 {
            return Err("--after is for enumeration only".into());
        }
        writeln!(out, "scope=Subtree after={seq}")?;
    }
    let mut loaded = None;
    if let Some(file) = verify.as_ref().or(load_proof.as_ref()) {
        if save.is_some() {
            return Err("choose proof or verify".into());
        }
        use std::io::Read;
        let mut proof = String::new();
        std::fs::File::open(file)?
            .take(16 * 1024 * 1024 + 1)
            .read_to_string(&mut proof)?;
        let (dag, n) =
            evidence::decode(&b, &proof, budget).ok_or("invalid proof or verification limit")?;
        writeln!(out, "verified=Mate strict_upper={n}")?;
        if load_proof.is_none() {
            return Ok(());
        }
        let mut ctl = rust_tsume::control::Control::new(None, None, Some(budget));
        let verified = rust_tsume::proof::verify_proof_dag_covering(&b, &dag, b.turn, &mut ctl)
            .ok()
            .flatten()
            .ok_or("strategy verification failed or exhausted")?;
        let mut replay = rust_tsume::control::Control::new(None, None, Some(budget));
        let proposal = compose::propose(&b, &verified.pv, &mut replay, check);
        loaded = Some(compose::Mate {
            upper: n,
            strategy: std::sync::Arc::new(dag),
            proposal,
        });
    }
    let mut diag = None;
    let mut exact_left = exact_ms;
    let mut full = if loaded.is_some() {
        loaded
    } else if after.is_none() && (!strict_only || save.is_some()) {
        let limit = ms.unwrap_or(12000);
        let (mate, d) = if proof_first {
            // Without a mate there is no length to settle. So the search may
            // use that time as well, and what it leaves is for the length.
            let time = (limit, exact_ms.unwrap_or(0));
            let (mate, d) =
                compose::derive_proof_first(&b, budget, !eager, time, check, auto_nodes, threads);
            let over = d.search_ms.saturating_sub(limit.into()) as u32;
            exact_left = exact_ms.map(|ms| ms.saturating_sub(over));
            (mate, d)
        } else if auto_nodes {
            compose::derive_diagnosed_auto(&b, budget, !eager, limit, check)
        } else {
            compose::derive_diagnosed(&b, budget, !eager, limit, check)
        };
        diag = Some(d);
        mate
    } else {
        None
    };
    if let Some((nodes, limit)) = retry {
        if full.as_ref().and_then(|m| m.proposal.as_ref()).is_none() {
            let first_diag = diag.clone();
            let wide = !auto_nodes
                && nodes <= budget
                && first_diag
                    .as_ref()
                    .is_some_and(|d| d.reason == "NodeBudget");
            let (extra, retry_d) = if wide {
                compose::retry_wide(&b, nodes, !eager, limit, check, proof_first)
            } else if proof_first {
                compose::derive_proof_first(&b, nodes, !eager, (limit, 0), check, false, threads)
            } else {
                compose::derive_diagnosed(&b, nodes, !eager, limit, check)
            };
            let recovered = extra.as_ref().is_some_and(|m| m.proposal.is_some());
            if recovered || full.is_none() {
                full = extra;
                diag = Some(retry_d.clone());
            }
            writeln!(
                out,
                "retry_nodes={nodes} retry_ms={limit} retry_recovered={recovered} retry_wide={wide}"
            )?;
            if let Some(d) = &first_diag {
                write_diag(&mut out, "first", d)?;
            }
            write_diag(&mut out, "retry", &retry_d)?;
        }
    }
    if let (Some(ms), Some(mate)) = (shorten_ms, full.as_mut()) {
        let old = mate.upper;
        let changed = compose::shorten_proof(&b, mate, ms, budget, check);
        writeln!(
            out,
            "shortened={changed} previous_upper={old} strict_upper={}",
            mate.upper
        )?;
    }
    if let Some(cap) = spectrum {
        if let Some(mate) = &full {
            let paths = ayazume::pvs::spectrum(&b, &mate.strategy, cap);
            writeln!(
                out,
                "spectrum={} max_plies=127 nodes={}",
                if paths.complete {
                    "Complete"
                } else {
                    "Incomplete"
                },
                paths.visits
            )?;
            let mut extra = std::collections::BTreeSet::new();
            for (len, lines) in paths.lines {
                writeln!(out, "spectrum-group length={len} paths={}", lines.len())?;
                let expand =
                    promotions && mate.proposal.as_ref().is_some_and(|p| p.line.len() == len);
                for (i, line) in lines.into_iter().enumerate() {
                    let seq = line
                        .iter()
                        .map(|m| m.to_usi())
                        .collect::<Vec<_>>()
                        .join(" ");
                    writeln!(out, "spectrum-line {seq}")?;
                    if expand && i < 128 {
                        extra.extend(ayazume::pvs::promotion_seeds(&b, &seq)?);
                    }
                }
            }
            for line in extra {
                writeln!(out, "spectrum-attack {}", line.join(" "))?;
            }
        } else {
            writeln!(out, "spectrum=Unavailable")?;
        }
    }
    // Only now, as the main search has released its own table.
    if exact || exact_ms.is_some() {
        solver = Some(ayazume::exact::Exact::new(&b, mid_policy, table_mb));
    }
    let fact = match full.as_ref() {
        Some(mate) => Strict::Upper(mate.upper),
        None if proof_first && diag.as_ref().is_some_and(|d| d.search == "NoMate") => {
            Strict::NoMate
        }
        None if after.is_some() || proof_first => Strict::Unknown,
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
        let mut found = full.as_mut().and_then(|m| m.proposal.take());
        if let (Some(p), Some(limit)) = (found.as_mut(), refine_ms) {
            let state = if p.surplus == 0 {
                "Unneeded"
            } else if compose::refine_surplus(&b, p, limit, check) {
                "Replaced"
            } else {
                "Kept"
            };
            writeln!(out, "refinement={state}")?;
        }
        if let (Some(solver), Some(left), Some(limit), true) = (
            solver.as_mut(),
            exact_left,
            exact_ms,
            fact != Strict::NoMate,
        ) {
            let strict = full.as_ref().map(|m| &*m.strategy);
            let s = compose::settle(&b, solver, &mut found, strict, (left, limit), check);
            // Comparing lengths alone never certifies the moves of a proposal.
            let relation = match (found.as_ref(), s.length) {
                (None, _) => "NoProposal",
                (_, None) => "Unknown",
                (Some(p), Some(n)) if p.line.len() == usize::from(n) => {
                    if s.exact {
                        "MatchesExact"
                    } else if s.sure {
                        "MatchesUpper"
                    } else {
                        "MatchesAssumed"
                    }
                }
                (Some(p), Some(n)) if p.line.len() > usize::from(n) => "Longer",
                _ => "Shorter",
            };
            let reached = |i: usize| s.reached[i].map_or("-".into(), |t| t.to_string());
            writeln!(
                out,
                "rule={mid_policy:?} rule_length={} rule_state={} rule_nodes={} line={} line_length_relation={relation} assumed_ms={} sure_ms={} least_ms={}",
                s.length.map_or("Unknown".into(), |n| n.to_string()),
                match s.length {
                    Some(_) if s.exact => "Exact",
                    Some(_) if s.sure => "Upper",
                    Some(_) => "Assumed",
                    None => "Unknown",
                },
                s.nodes,
                if s.replaced { "Replaced" } else { "Kept" },
                reached(0),
                reached(1),
                reached(2)
            )?;
        }
        if let Some(mut p) = found {
            let mut strategy = None;
            if let Some(mate) = full
                .as_ref()
                .filter(|_| level > 0 && p.line.len() <= ayazume::pvs::MAX_PLIES)
            {
                let mut scan =
                    ayazume::pvs::StrategyLines::scan(&b, &mate.strategy, p.line.len(), budget)
                        .with_policy(mid_policy);
                let mut changed =
                    mate.upper == p.line.len() && scan.rebuild(&mut p, level, budget, check);
                if level >= 3 && mid {
                    let before = p.line.len();
                    if let Some(reason) =
                        scan.reconsider(&mate.strategy, mate.upper, &mut p, budget, check)
                    {
                        changed = true;
                        writeln!(
                            out,
                            "revision={reason} previous_plies={before} revised_plies={}",
                            p.line.len()
                        )?;
                    }
                    if before == p.line.len() {
                        if let Some(prefix) =
                            scan.shorten_tail(&mate.strategy, &mut p, budget, check)
                        {
                            changed = true;
                            writeln!(
                                out,
                                "revision=ShorterTail fixed_prefix={prefix} previous_plies={before} revised_plies={}",
                                p.line.len()
                            )?;
                        }
                    }
                }
                writeln!(
                    out,
                    "level={level} rebuild={} strict_probes={} shorter_probes={} rebuild_nodes={}",
                    if changed { "Replaced" } else { "Kept" },
                    scan.probes,
                    scan.comparisons
                        .iter()
                        .filter(|c| matches!(
                            c.verdict,
                            rust_tsume::shortest::StrictBoundedVerdict::Proven { .. }
                        ))
                        .count(),
                    scan.visits
                )?;
                for c in &scan.comparisons {
                    use rust_tsume::shortest::StrictBoundedVerdict::*;
                    let reason = match c.verdict {
                        Proven { strict_plies } => {
                            format!("Shorter strict_suffix_upper={strict_plies}")
                        }
                        DisprovenWithin => "NoShorterStrict".into(),
                        Unknown => "Unknown".into(),
                    };
                    writeln!(
                        out,
                        "comparison ply={} reply={} strict_suffix_limit={} result={reason}",
                        c.ply,
                        c.reply.to_usi(),
                        c.limit
                    )?;
                }
                strategy = Some(scan);
            }
            // Serialize only after all revisions. The displayed line and the
            // seed for defence enumeration must describe the same history.
            let seq = p
                .line
                .iter()
                .map(|m| m.to_usi())
                .collect::<Vec<_>>()
                .join(" ");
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
                seq
            )?;
            if let Some(d) = &diag {
                write_diag(&mut out, "proposal", d)?;
            }
            if pvs || !proposal_only {
                if p.line.len() > ayazume::pvs::MAX_PLIES {
                    writeln!(out, "pvs=Unknown reason=Length")?;
                } else {
                    report_pvs(&mut out, &seq, strategy.as_ref(), solver.as_mut())?;
                }
            }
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
            if let Some(d) = &diag {
                write_diag(&mut out, "proposal", d)?;
            }
            if pvs || !proposal_only {
                writeln!(out, "pvs=Unknown reason=NoProposal")?;
            }
        }
    }
    if after.is_none() {
        writeln!(out, "strict_dfpn={fact:?}")?;
    }
    if fact == Strict::NoMate {
        writeln!(out, "result=NoMate")?;
        if proposal_only {
            writeln!(out, "enumeration=Skipped")?;
        }
        return Ok(());
    }
    if proposal_only {
        writeln!(out, "enumeration=Skipped")?;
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
    let (res, n, deferred) = Search::new(&b, policy, g, budget).with_cache(cache).after(
        &b,
        after.as_deref().unwrap_or(""),
        max,
    )?;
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
                    write_equal_move(&mut out, "reply", &m, &r)?;
                }
            }
            for (prefix, attack) in s.attacks() {
                let clean = attack.moves.values().filter(|r| r.clean > 0).count();
                writeln!(
                    out,
                    "equal_attacks={} clean_attacks={clean} promotion_only={} ply={} prefix={}",
                    attack.moves.len(),
                    attack.promotion_only,
                    prefix.len() + 1,
                    prefix.join(" ")
                )?;
                for (m, r) in attack.moves {
                    write_equal_move(&mut out, "attack", &m, &r)?;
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
