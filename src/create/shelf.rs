//! Keep the best works of every kind, and go on from them: two plies back,
//! or one change away.
use super::{
    diagram::Diagram,
    dice::Dice,
    judge::{Fault, Judge, Work},
    motif::{charm, Charm, Kind},
    score::{features, measure, score, Features},
};
use rust_tsume::board::Move;
use std::{
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};

/// What the works are to excel in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Points that a solver remembers, and a good look.
    Charm,
    /// Likeness to prize works in what makes them hard.
    Hard,
}

/// When to stop.
#[derive(Clone, Copy, Debug)]
pub enum Limit {
    Time(Duration),
    /// Diagrams judged, over all threads. The result is the same every time.
    Steps(u64),
}

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub least: usize,
    pub most: usize,
    pub seed: u64,
    pub threads: usize,
    pub limit: Limit,
    pub aim: Aim,
    /// Visits per position while looking for works.
    pub visits: u64,
    /// Go on from the given diagrams only, without random ones.
    pub given_only: bool,
}

/// How a diagram came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Way {
    Given,
    Seed,
    Undo,
    Change,
    /// A change to a diagram that failed only by another mate.
    Repair,
    /// A change that gives a wanted line back its only solution.
    Mend,
}

impl Way {
    pub fn name(self) -> &'static str {
        match self {
            Way::Given => "given",
            Way::Seed => "seed",
            Way::Undo => "undo",
            Way::Change => "change",
            Way::Repair => "repair",
            Way::Mend => "mend",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub work: Work,
    pub charm: Charm,
    pub features: Features,
    pub hard: f32,
    /// What the shelf orders by.
    pub rating: f32,
    pub equal: usize,
    pub way: Way,
    pub from: Option<Diagram>,
    pub seed: u64,
    /// Searched from already: how often two plies back, and by changes.
    turns: (usize, usize),
}

/// What became of the diagrams judged.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tally {
    pub judged: u64,
    pub complete: u64,
    pub cooked: u64,
    pub surplus: u64,
    pub open: u64,
}

impl Tally {
    fn add(&mut self, other: &Self) {
        self.judged += other.judged;
        self.complete += other.complete;
        self.cooked += other.cooked;
        self.surplus += other.surplus;
        self.open += other.open;
    }
}

/// Length, chief motif, pieces given up.
type Cell = (usize, Option<Kind>, usize);

const PER_CELL: usize = 16;
/// Works in a cell that end in the same way.
const PER_END: usize = 3;
const END: usize = 5;
const TOP: usize = 30;
const REACH: usize = 4;

pub fn ending(w: &Work) -> &[Move] {
    &w.line[w.plies().saturating_sub(END)..]
}

struct Island {
    plan: Plan,
    seed: u64,
    dice: Dice,
    judge: Judge,
    cells: BTreeMap<Cell, Vec<Entry>>,
    seen: HashSet<Diagram>,
    tally: Tally,
    start: Instant,
    steps: u64,
}

struct Candidate {
    diagram: Diagram,
    way: Way,
    least: usize,
    guess: usize,
}

impl Island {
    fn new(plan: Plan, thread: u64) -> Self {
        let seed = plan.seed.wrapping_mul(64).wrapping_add(thread);
        Self {
            plan,
            seed,
            dice: Dice::new(seed),
            judge: Judge::new(plan.visits, 60_000, 2),
            cells: BTreeMap::new(),
            seen: HashSet::new(),
            tally: Tally::default(),
            start: Instant::now(),
            steps: match plan.limit {
                Limit::Steps(n) => n.div_ceil(plan.threads as u64),
                Limit::Time(_) => u64::MAX,
            },
        }
    }

    /// Is this share of the limit used up?
    fn past(&self, share: f64) -> bool {
        match self.plan.limit {
            Limit::Steps(_) => self.tally.judged as f64 >= share * self.steps as f64,
            Limit::Time(t) => self.start.elapsed().as_secs_f64() >= share * t.as_secs_f64(),
        }
    }

    /// Begin with the given diagrams, then look for more until the limit.
    fn run(mut self, given: Vec<Diagram>) -> (Vec<Entry>, Tally) {
        for d in given {
            self.judge.allow(4 * self.plan.visits);
            self.attempt(
                &Candidate {
                    diagram: d,
                    way: Way::Given,
                    least: 1,
                    guess: 9,
                },
                None,
            );
        }
        self.judge.allow(self.plan.visits);
        while !self.past(1.0) {
            let Some((batch, from)) = self.next() else {
                break;
            };
            let mut cooked = vec![];
            for c in batch {
                if self.past(1.0) {
                    break;
                }
                if let Some(x) = self.attempt(&c, from.as_ref()) {
                    cooked.push(x);
                }
            }
            // Now and then look beside one that only another mate spoils.
            if self.dice.below(3) == 0 {
                let Some((d, least, plies)) = self.dice.pick(&mut cooked) else {
                    continue;
                };
                let mut all = d.changes(REACH);
                for _ in 0..40 {
                    let Some(diagram) = self.dice.pick(&mut all) else {
                        break;
                    };
                    if self.past(1.0) {
                        break;
                    }
                    let c = Candidate {
                        diagram,
                        way: Way::Repair,
                        least,
                        guess: plies,
                    };
                    self.attempt(&c, Some(&d));
                }
            }
        }
        let all = self.cells.into_values().flatten().collect();
        (all, self.tally)
    }

    /// The next diagrams to judge, and what they come from. None if there is
    /// nothing to go on from.
    fn next(&mut self) -> Option<(Vec<Candidate>, Option<Diagram>)> {
        let early = !self.past(0.05) && self.tally.judged < 10_000;
        let random = !self.plan.given_only;
        let pick = if random && (early || self.dice.below(8) == 0) {
            None
        } else {
            self.choose()
        };
        let Some((cell, i)) = pick else {
            if !random {
                return None;
            }
            let seeds = (0..30).map(|_| Candidate {
                diagram: Diagram::random(&mut self.dice),
                way: Way::Seed,
                least: 1,
                guess: 3,
            });
            return Some((seeds.collect(), None));
        };
        let most = self.plan.most;
        let x = &mut self.cells.get_mut(&cell).unwrap()[i];
        let plies = x.work.plies();
        let d = x.work.diagram.clone();
        // Two plies back first, and now and then again where there is more.
        let undo = plies + 2 <= most && (x.turns.0 == 0 || self.dice.below(6) == 0);
        let (way, turn, size, least) = if undo {
            x.turns.0 += 1;
            (Way::Undo, x.turns.0 - 1, 120, plies + 1)
        } else {
            x.turns.1 += 1;
            (Way::Change, x.turns.1 - 1, 40, plies)
        };
        let all: Vec<(Diagram, f32)> = match way {
            Way::Undo => super::undo::earlier(&d)
                .into_iter()
                .map(|s| (s.diagram, s.weight))
                .collect(),
            _ => d.changes(REACH).into_iter().map(|d| (d, 1.0)).collect(),
        };
        // The same order every time, so that each turn takes the next part.
        let mut order = Dice::new(self.seed ^ d.squares.iter().fold(7, |h, &c| h * 31 + c as u64));
        let batch = order
            .deal(all)
            .into_iter()
            .skip(turn * size)
            .take(size)
            .map(|diagram| Candidate {
                diagram,
                way,
                least,
                guess: if undo { plies + 2 } else { plies },
            })
            .collect();
        Some((batch, Some(d)))
    }

    /// A work to go on from: any length as often as any other, then half the
    /// time any cell, and half the time one of the best.
    fn choose(&mut self) -> Option<(Cell, usize)> {
        let mut lengths: Vec<usize> = self.cells.keys().map(|c| c.0).collect();
        lengths.dedup();
        lengths.retain(|&n| n > 1);
        if lengths.is_empty() {
            return None;
        }
        let n = lengths[self.dice.below(lengths.len())];
        let low = |dice: &mut Dice, n: usize| dice.below(n).min(dice.below(n));
        let cells: Vec<Cell> = self.cells.keys().filter(|c| c.0 == n).copied().collect();
        if self.dice.below(2) == 0 {
            let cell = cells[self.dice.below(cells.len())];
            let i = low(&mut self.dice, self.cells[&cell].len());
            return Some((cell, i));
        }
        let mut all: Vec<(f32, Cell, usize)> = cells
            .iter()
            .flat_map(|c| {
                let rated = self.cells[c].iter().enumerate();
                rated.map(|(i, x)| (x.rating, *c, i))
            })
            .collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        let i = low(&mut self.dice, all.len().min(TOP));
        Some((all[i].1, all[i].2))
    }

    /// Judge a diagram and shelve it if it is complete. What only another
    /// mate spoils comes back, with the least length and the length found.
    fn attempt(
        &mut self,
        c: &Candidate,
        from: Option<&Diagram>,
    ) -> Option<(Diagram, usize, usize)> {
        if self.seen.len() > 3_000_000 {
            self.seen.clear();
        }
        if !self.seen.insert(c.diagram.clone()) {
            return None;
        }
        self.tally.judged += 1;
        let most = (c.guess + 8).min(self.plan.most) as u16;
        let r = self.judge.judge(
            &c.diagram,
            c.least as u16,
            most,
            c.guess.min(most as usize) as u16,
        );
        match r {
            Ok(w) => {
                self.tally.complete += 1;
                self.shelve(w, c.way, from);
            }
            Err(Fault::Cook { line, .. }) => {
                self.tally.cooked += 1;
                if c.way == Way::Change && line.len() >= c.least {
                    return Some((c.diagram.clone(), c.least, line.len()));
                }
            }
            Err(Fault::Surplus) => self.tally.surplus += 1,
            Err(Fault::Open) => self.tally.open += 1,
            Err(_) => {}
        }
        None
    }

    fn entry(&mut self, work: Work, equal: usize, way: Way, from: Option<&Diagram>) -> Entry {
        let mut f = features(&work);
        f.solve = (self.judge.effort(&work.at[0], 30_000) as f32 + 1.0).log2();
        // The wrong checks cost too much to measure here.
        f.refute = 9.4;
        let hard = score(&f, work.plies(), equal, work.last.len());
        let charm = charm(&mut self.judge, &work);
        let rating = rate(self.plan.aim, hard, &charm, equal, work.last.len());
        Entry {
            work,
            charm,
            features: f,
            hard,
            rating,
            equal,
            way,
            from: from.cloned(),
            seed: self.seed,
            turns: (0, 0),
        }
    }

    fn cell(x: &Entry) -> Cell {
        let given_up = x.features.sacrifices.min(3);
        (x.work.plies(), x.charm.chief(), given_up)
    }

    /// Would this work find a place if it were better by so much?
    fn fits(&self, x: &Entry, more: f32) -> bool {
        let Some(v) = self.cells.get(&Self::cell(x)) else {
            return true;
        };
        let rating = x.rating + more;
        let ahead = |y: &&Entry| y.rating >= rating;
        let alike = |y: &&Entry| ending(&y.work) == ending(&x.work);
        v.iter().filter(ahead).count() < PER_CELL
            && v.iter().filter(ahead).filter(alike).count() < PER_END
            && !v.iter().filter(ahead).any(|y| y.work.line == x.work.line)
    }

    fn shelve(&mut self, w: Work, way: Way, from: Option<&Diagram>) {
        let equal = self.judge.equals(&w).unwrap_or(8);
        let mut x = self.entry(w, equal, way, from);
        let sound = x.work.plies() >= 5 && equal == 0 && x.work.last.is_empty();
        // What comes off makes it better, but takes time to find.
        if !self.fits(&x, if sound { 0.5 } else { 0.0 }) {
            return;
        }
        if sound {
            if let Some(w) = self.judge.trimmed(&x.work) {
                self.seen.insert(w.diagram.clone());
                x = self.entry(w, equal, way, from);
                if !self.fits(&x, 0.0) {
                    return;
                }
            }
        }
        let v = self.cells.entry(Self::cell(&x)).or_default();
        v.retain(|y| y.work.line != x.work.line);
        let end = ending(&x.work);
        let alike = |y: &Entry| ending(&y.work) == end;
        if v.iter().filter(|y| alike(y)).count() >= PER_END {
            // The list is in order, so the last one is the worst.
            v.remove(v.iter().rposition(alike).unwrap());
        }
        let i = v.partition_point(|y| y.rating >= x.rating);
        v.insert(i, x);
        v.truncate(PER_CELL);
    }
}

pub fn rate(aim: Aim, hard: f32, charm: &Charm, equal: usize, last: usize) -> f32 {
    match aim {
        Aim::Hard => hard,
        Aim::Charm => {
            // Neither is worth much without the other, and flaws count twice.
            charm.total() + hard - 0.5 * last as f32 - 0.5 * equal.min(4) as f32
        }
    }
}

/// Run all islands and put together what they found, the best first. The
/// given diagrams are shared out among them.
pub fn evolve(plan: &Plan, given: &[Diagram]) -> (Vec<Entry>, Tally) {
    let plan = *plan;
    let islands: Vec<_> = (0..plan.threads as u64)
        .map(|thread| {
            let own = given.iter().skip(thread as usize).step_by(plan.threads);
            let own = own.cloned().collect();
            std::thread::Builder::new()
                // The search goes deep.
                .stack_size(256 << 20)
                .spawn(move || Island::new(plan, thread).run(own))
                .expect("a thread")
        })
        .collect();
    let (mut all, mut tally) = (vec![], Tally::default());
    for island in islands {
        let (found, part) = island.join().expect("an island");
        all.extend(found);
        tally.add(&part);
    }
    all.sort_by(|a, b| {
        b.rating
            .total_cmp(&a.rating)
            .then_with(|| a.work.diagram.cmp(&b.work.diagram))
    });
    (all, tally)
}

/// A work from elsewhere, measured in full.
pub fn appraise(judge: &mut Judge, aim: Aim, work: Work, equal: usize, way: Way) -> Entry {
    let mut x = Entry {
        charm: charm(judge, &work),
        features: features(&work),
        hard: 0.0,
        rating: 0.0,
        equal,
        way,
        from: None,
        seed: 0,
        turns: (0, 0),
        work,
    };
    settle(judge, aim, &mut x);
    x
}

/// Measure what was guessed while looking for works.
pub fn settle(judge: &mut Judge, aim: Aim, x: &mut Entry) {
    measure(judge, &x.work, &mut x.features);
    let (plies, last) = (x.work.plies(), x.work.last.len());
    x.hard = score(&x.features, plies, x.equal, last);
    x.rating = rate(aim, x.hard, &x.charm, x.equal, last);
}
