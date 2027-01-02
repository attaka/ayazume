//! Writes `src/create/norm.rs`, the constants of `ayazume create --level`:
//!
//!   cargo run --release --example fit_level -- PRIZE MAGAZINE WEB MACHINE > norm.rs
//!
//! Each file has rows of name, plies, SFEN and USI line, separated by tabs.
//! Ordinary works come from two sources, so that a habit of one of them is
//! not taken for a want of quality, and the machine's own works show what it
//! reaches without any. How well the score tells the sets apart, on works
//! held out of the fit, goes to stderr. The works belong to their composers:
//! keep the files out of the repository.
use ayazume::create::{
    diagram::Diagram,
    dice::Dice,
    judge::Judge,
    level::{
        counted, gauge, played, raw, values, Habits, Raw, Turn, CHECK_SIGNS, LONGEST, MEASURES,
        MIDDLE, NAMES, REPLY_SIGNS, SCORED, TEMPTING,
    },
};
use rust_tsume::board::Move;
use std::{error::Error, sync::Mutex, thread};

type Row = [f64; MEASURES];

/// Works by their length and their measures.
#[derive(Clone, Default)]
struct Set {
    plies: Vec<f64>,
    rows: Vec<Row>,
}

impl Set {
    fn part(&self, keep: impl Fn(usize) -> bool) -> Set {
        let all = (0..self.rows.len()).filter(|&i| keep(i));
        let (plies, rows) = all.map(|i| (self.plies[i], self.rows[i])).unzip();
        Set { plies, rows }
    }
}

fn read(file: &str) -> Result<Vec<Raw>, Box<dyn Error>> {
    let text = std::fs::read_to_string(file)?;
    let lines: Vec<&str> = text.lines().collect();
    let (next, found) = (Mutex::new(0..lines.len()), Mutex::new(vec![]));
    let measure = |judge: &mut Judge, line: &str| {
        let f: Vec<&str> = line.split('\t').collect();
        let moves = f.get(3)?.split_whitespace().map(Move::from_usi);
        let moves = moves.collect::<Option<Vec<_>>>()?;
        let d = Diagram::parse(f[2]).ok()?;
        let short = moves.len() <= LONGEST;
        short
            .then(|| played(judge, &d, &moves))?
            .map(|w| raw(judge, &w))
    };
    thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let mut judge = gauge();
                loop {
                    let Some(i) = next.lock().unwrap().next() else {
                        return;
                    };
                    match measure(&mut judge, lines[i]) {
                        Some(r) => found.lock().unwrap().push((i, r)),
                        None => eprintln!("{file}:{}: left out", i + 1),
                    }
                }
            });
        }
    });
    let mut found = found.into_inner()?;
    found.sort_by_key(|f| f.0);
    Ok(found.into_iter().map(|f| f.1).collect())
}

/// Solve `h x = g` in place, for a positive definite `h`.
fn solve(mut h: Vec<Vec<f64>>, mut g: Vec<f64>) -> Vec<f64> {
    let n = g.len();
    for i in 0..n {
        let (top, rest) = h.split_at_mut(i + 1);
        for (k, row) in rest.iter_mut().enumerate() {
            let f = row[i] / top[i][i];
            for (x, y) in row.iter_mut().zip(&top[i]) {
                *x -= f * y;
            }
            g[i + 1 + k] -= f * g[i];
        }
    }
    for i in (0..n).rev() {
        let known: f64 = (i + 1..n).map(|j| h[i][j] * g[j]).sum();
        g[i] = (g[i] - known) / h[i][i];
    }
    g
}

/// Climb to the top of a concave function with a penalty on large weights.
fn climb(penalty: &[f64], slope: impl Fn(&[f64], &mut [f64], &mut [Vec<f64>])) -> Vec<f64> {
    let n = penalty.len();
    let mut w = vec![0.0; n];
    for _ in 0..50 {
        let mut g: Vec<f64> = w.iter().zip(penalty).map(|(w, p)| -w * p).collect();
        let mut h = vec![vec![0.0; n]; n];
        for (i, p) in penalty.iter().enumerate() {
            h[i][i] = *p;
        }
        slope(&w, &mut g, &mut h);
        let step = solve(h, g);
        w.iter_mut().zip(&step).for_each(|(w, s)| *w += s);
        if step.iter().all(|s| s.abs() < 1e-9) {
            break;
        }
    }
    w
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// What the signs of a move weigh when it is chosen among the others of its
/// turn: a softmax over the moves.
fn habit<const N: usize>(turns: &[&Turn<N>]) -> [f32; N] {
    let turns: Vec<_> = turns.iter().filter(|t| t.signs.len() > 1).collect();
    let all = || turns.iter().flat_map(|t| &t.signs);
    let count = all().count() as f64;
    let mean: [f64; N] = std::array::from_fn(|i| all().map(|s| s[i] as f64).sum::<f64>() / count);
    let spread: [f64; N] = std::array::from_fn(|i| {
        let square = all().map(|s| (s[i] as f64 - mean[i]).powi(2)).sum::<f64>();
        (square / count).sqrt() + 1e-9
    });
    let scaled = |s: &[f32; N]| -> Vec<f64> {
        (0..N)
            .map(|i| (s[i] as f64 - mean[i]) / spread[i])
            .collect()
    };
    let scaled: Vec<(usize, Vec<Vec<f64>>)> = turns
        .iter()
        .map(|t| (t.own, t.signs.iter().map(scaled).collect()))
        .collect();
    let w = climb(&[1.0; N], |w, g, h| {
        for (own, moves) in &scaled {
            let heights: Vec<f64> = moves.iter().map(|m| dot(m, w)).collect();
            let top = heights.iter().copied().fold(f64::MIN, f64::max);
            let chances: Vec<f64> = heights.iter().map(|x| (x - top).exp()).collect();
            let sum: f64 = chances.iter().sum();
            let mut mean = vec![0.0; N];
            for (m, c) in moves.iter().zip(&chances) {
                for i in 0..N {
                    mean[i] += m[i] * c / sum;
                    for j in 0..N {
                        h[i][j] += m[i] * m[j] * c / sum;
                    }
                }
            }
            for i in 0..N {
                g[i] += moves[*own][i] - mean[i];
                for j in 0..N {
                    h[i][j] -= mean[i] * mean[j];
                }
            }
        }
    });
    std::array::from_fn(|i| (w[i] / spread[i]) as f32)
}

fn habits(works: &[&Raw]) -> Habits {
    let checks: Vec<_> = works.iter().flat_map(|r| &r.checks).collect();
    let answers: Vec<_> = works.iter().flat_map(|r| &r.answers).collect();
    Habits {
        check: habit::<CHECK_SIGNS>(&checks),
        reply: habit::<REPLY_SIGNS>(&answers),
    }
}

/// A group for each of `n` works, all groups of about the same size.
fn groups(n: usize, k: usize, dice: &mut Dice) -> Vec<usize> {
    let mut g: Vec<usize> = (0..n).map(|i| i % k).collect();
    for i in (1..n).rev() {
        g.swap(i, dice.below(i + 1));
    }
    g
}

fn valued<'a>(works: impl Iterator<Item = (&'a Raw, &'a Habits)>) -> Set {
    let all = works.map(|(r, h)| (r.plies as f64, values(r, h).0.map(f64::from)));
    let (plies, rows) = all.unzip();
    Set { plies, rows }
}

/// Weights that give `set` the lengths of `to`, adding up to one.
fn matched(set: &[f64], to: &[f64]) -> Vec<f64> {
    // For every length, how many works there are about it.
    let density = |all: &[f64]| -> Vec<f64> {
        let about = |x: usize| {
            let gap = all.iter().map(|y| ((x as f64).ln() - y.ln()) / 0.12);
            gap.map(|g| (-g * g / 2.0).exp()).sum()
        };
        (0..=LONGEST).map(about).collect()
    };
    let (own, goal) = (density(set), density(to));
    let w = set.iter().map(|&x| goal[x as usize] / own[x as usize]);
    let w: Vec<f64> = w.collect();
    let sum: f64 = w.iter().sum();
    w.iter().map(|w| w / sum).collect()
}

/// What a lack of tempting checks weighs. It is set by hand: works that are
/// deep and yet leave nothing to choose come from a search for depth, and none
/// of the sets has enough of them for a fit to see.
const LACK: f64 = 0.7;

/// Prize works weigh as much as all the others.
const SHARES: [f64; 4] = [1.0, 0.5, 0.25, 0.25];

struct Model {
    /// Base, slope and spread of each measure.
    norms: [[f64; 3]; MEASURES],
    weights: Vec<f64>,
}

impl Model {
    fn apart(&self, plies: f64, row: &Row) -> Row {
        std::array::from_fn(|i| {
            let [base, slope, spread] = self.norms[i];
            (row[i] - base - slope * plies.ln()) / spread
        })
    }

    /// What counts for the score, and a one for the bias.
    fn parts(&self, plies: f64, row: &Row) -> [f64; SCORED + 1] {
        let apart = self.apart(plies, row);
        let part = |i: usize| f64::from(counted(i, apart[i] as f32));
        std::array::from_fn(|i| if i < SCORED { part(i) } else { 1.0 })
    }

    fn score(&self, set: &Set) -> Vec<f64> {
        let all = set.plies.iter().zip(&set.rows);
        all.map(|(&n, r)| dot(&self.parts(n, r), &self.weights))
            .collect()
    }

    /// Prize works against ordinary ones of the same lengths.
    fn fit(sets: &[Set; 4]) -> Model {
        let prize = &sets[0];
        let x: Vec<f64> = prize.plies.iter().map(|n| n.ln()).collect();
        let n = x.len() as f64;
        let mx = x.iter().sum::<f64>() / n;
        let norms = std::array::from_fn(|i| {
            let y: Vec<f64> = prize.rows.iter().map(|r| r[i]).collect();
            let my = y.iter().sum::<f64>() / n;
            let over = x.iter().zip(&y).map(|(x, y)| (x - mx) * (y - my));
            let slope = over.sum::<f64>() / x.iter().map(|x| (x - mx).powi(2)).sum::<f64>();
            let rest = x.iter().zip(&y).map(|(x, y)| y - my - slope * (x - mx));
            let spread = (rest.map(|r| r * r).sum::<f64>() / n).sqrt();
            [my - slope * mx, slope, spread + 1e-9]
        });
        let mut m = Model {
            norms,
            weights: vec![],
        };
        let mut rows = vec![];
        for (i, (set, share)) in sets.iter().zip(SHARES).enumerate() {
            let w = matched(&set.plies, &prize.plies);
            for ((&plies, r), w) in set.plies.iter().zip(&set.rows).zip(w) {
                rows.push((m.parts(plies, r), (i == 0) as u8 as f64, share * w * n));
            }
        }
        let mut penalty = [3.0; SCORED + 1];
        penalty[SCORED] = 1e-6;
        penalty[TEMPTING] = 1e9;
        m.weights = climb(&penalty, |w, g, h| {
            for (x, y, share) in &rows {
                let p = 1.0 / (1.0 + (-dot(x, w) - LACK * x[TEMPTING]).exp());
                for i in 0..x.len() {
                    g[i] += share * (y - p) * x[i];
                    for j in 0..x.len() {
                        h[i][j] += share * p * (1.0 - p) * x[i] * x[j];
                    }
                }
            }
        });
        m.weights[TEMPTING] = LACK;
        m
    }
}

/// Scores of works that were held out, averaged over ten ways to split them.
fn held_out(sets: &[Set; 4], dice: &mut Dice) -> [Vec<f64>; 4] {
    const TIMES: usize = 10;
    let mut scores = sets.each_ref().map(|s| vec![0.0; s.rows.len()]);
    for _ in 0..TIMES {
        let g = sets.each_ref().map(|s| groups(s.rows.len(), 10, dice));
        for k in 0..10 {
            let rest = std::array::from_fn(|i| sets[i].part(|j| g[i][j] != k));
            let m = Model::fit(&rest);
            for i in 0..4 {
                let own: Vec<usize> = (0..g[i].len()).filter(|&j| g[i][j] == k).collect();
                let s = m.score(&sets[i].part(|j| g[i][j] == k));
                for (j, s) in own.into_iter().zip(s) {
                    scores[i][j] += s / TIMES as f64;
                }
            }
        }
    }
    scores
}

/// Evenly spaced quantiles, from the least to the most.
fn quantiles<const N: usize>(all: &[f64], weights: &[f64]) -> [f32; N] {
    let mut all: Vec<(f64, f64)> = all.iter().copied().zip(weights.iter().copied()).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let whole: f64 = all.iter().map(|a| a.1).sum::<f64>();
    // Where each work stands, the first at 0 and the last at 1.
    let (first, last) = (all[0].1, all[all.len() - 1].1);
    let (mut at, mut below) = (vec![], 0.0);
    for (x, w) in &all {
        let place = (below + w / 2.0 - first / 2.0) / (whole - first / 2.0 - last / 2.0);
        at.push((place, *x));
        below += w;
    }
    std::array::from_fn(|i| {
        let q = i as f64 / (N - 1) as f64;
        let k = at.partition_point(|a| a.0 < q).clamp(1, at.len() - 1);
        let (a, b) = (at[k - 1], at[k]);
        let part = ((q - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
        (a.1 + part * (b.1 - a.1)) as f32
    })
}

/// The chance that a prize work has more than an ordinary one.
fn above(prize: &[f64], other: &[f64], weights: &[f64]) -> f64 {
    let mut sum = 0.0;
    for p in prize {
        for (o, w) in other.iter().zip(weights) {
            sum += w * ((p > o) as u8 as f64 + (p == o) as u8 as f64 / 2.0);
        }
    }
    sum / prize.len() as f64 / weights.iter().sum::<f64>()
}

fn report(prize: (&Set, &[f64]), other: (&Set, &[f64]), name: &str) {
    let cuts = quantiles::<21>(prize.1, &vec![1.0; prize.1.len()]);
    for (least, most) in [(1.0, 29.0), (1.0, 11.0), (12.0, 17.0), (18.0, 29.0)] {
        let pick = |s: (&Set, &[f64])| -> (Vec<f64>, Vec<f64>) {
            let all = s.0.plies.iter().copied().zip(s.1.iter().copied());
            all.filter(|x| (least..=most).contains(&x.0)).unzip()
        };
        let ((pn, ps), (on, os)) = (pick(prize), pick(other));
        if on.is_empty() {
            continue;
        }
        let w = matched(&on, &pn);
        let reach = |cut: f32| -> f64 {
            let all = os.iter().zip(&w).filter(|x| *x.0 >= cut as f64);
            100.0 * all.map(|x| x.1).sum::<f64>().abs()
        };
        let count = os.iter().filter(|s| **s >= cuts[5] as f64).count();
        eprintln!(
            "{name:9} {least:2}-{most:2}: {:3} prize, {:4} other, told apart {:.2}, \
             above the lowest tenth {:3.0}%, quarter {:3.0}% ({count}), half {:3.0}%",
            pn.len(),
            on.len(),
            above(&ps, &os, &w),
            reach(cuts[2]),
            reach(cuts[5]),
            reach(cuts[10]),
        );
    }
}

fn list(all: &[f32]) -> String {
    // Adding zero turns -0 into 0.
    let all = all.iter().map(|x| format!("{:.4}", x + 0.0));
    format!("[{}]", all.collect::<Vec<_>>().join(", "))
}

fn main() -> Result<(), Box<dyn Error>> {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.len() != 4 {
        return Err("usage: fit_level PRIZE MAGAZINE WEB MACHINE".into());
    }
    let works = files.iter().map(|f| read(f));
    let works = works.collect::<Result<Vec<Vec<Raw>>, _>>()?;
    let mut dice = Dice::new(1);

    // The habits come from ordinary human works, and no work is judged by
    // habits that it took part in.
    let ordinary: Vec<&Raw> = works[1].iter().chain(&works[2]).collect();
    let all = habits(&ordinary);
    const PARTS: usize = 6;
    let g = groups(ordinary.len(), PARTS, &mut dice);
    let others: Vec<Habits> = thread::scope(|s| {
        let parts: Vec<_> = (0..PARTS)
            .map(|k| {
                let rest: Vec<&Raw> = ordinary
                    .iter()
                    .zip(&g)
                    .filter(|(_, g)| **g != k)
                    .map(|(r, _)| *r)
                    .collect();
                s.spawn(move || habits(&rest))
            })
            .collect();
        parts.into_iter().map(|p| p.join().unwrap()).collect()
    });
    let own = |works: &'_ [Raw], from: usize| {
        let all = works.iter().enumerate();
        valued(all.map(|(i, r)| (r, &others[g[from + i]])))
    };
    let sets = [
        valued(works[0].iter().map(|r| (r, &all))),
        own(&works[1], 0),
        own(&works[2], works[1].len()),
        valued(works[3].iter().map(|r| (r, &all))),
    ];

    let model = Model::fit(&sets);
    let scores = held_out(&sets, &mut dice);
    let prize = (&sets[0], &scores[0][..]);
    for (i, name) in [(1, "magazine"), (2, "web"), (3, "machine")] {
        report(prize, (&sets[i], &scores[i]), name);
    }
    let apart = |s: &Set, i: usize| -> Vec<f64> {
        let all = s.plies.iter().zip(&s.rows);
        all.map(|(&n, r)| model.apart(n, r)[i]).collect()
    };
    for (i, name) in NAMES.iter().enumerate() {
        let told = [1, 2, 3].map(|k| {
            let w = matched(&sets[k].plies, &sets[0].plies);
            above(&apart(&sets[0], i), &apart(&sets[k], i), &w)
        });
        let [magazine, web, machine] = told;
        eprintln!("magazine {magazine:.2} web {web:.2} machine {machine:.2} {name}");
    }

    println!("//! Written by `examples/fit_level.rs`: only averages and quantiles of works.");
    println!("use super::level::{{Habits, Norm}};\n");
    println!("pub const HABITS: Habits = Habits {{");
    println!(
        "check: {}, reply: {} }};",
        list(&all.check),
        list(&all.reply)
    );
    println!("pub const NORMS: [Norm; {MEASURES}] = [");
    let even = |n: usize| vec![1.0; n];
    for (i, name) in NAMES.iter().enumerate() {
        let [base, slope, spread] = model.norms[i];
        let deciles = quantiles::<11>(&apart(&sets[0], i), &even(sets[0].rows.len()));
        let usual = base + slope * (MIDDLE as f64).ln();
        println!("// {name}\nNorm {{ usual: {usual:.4}, slope: {slope:.4}, spread: {spread:.4},");
        println!("deciles: {} }},", list(&deciles));
    }
    let weights: Vec<f32> = model.weights.iter().map(|&w| w as f32).collect();
    println!("];");
    println!(
        "pub const WEIGHTS: [f32; {SCORED}] = {};",
        list(&weights[..SCORED])
    );
    println!("pub const BIAS: f32 = {:.4};", weights[SCORED]);
    println!("/// Scores of prize works, and of ordinary works from a magazine.");
    let scale = quantiles::<21>(&scores[0], &even(scores[0].len()));
    println!("pub const PRIZE: [f32; 21] = {};", list(&scale));
    let w = matched(&sets[1].plies, &sets[0].plies);
    let scale = quantiles::<21>(&scores[1], &w);
    println!("pub const ORDINARY: [f32; 21] = {};", list(&scale));
    Ok(())
}
