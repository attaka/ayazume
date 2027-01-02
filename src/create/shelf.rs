//! Keep the best works of every kind, and go on from them: two plies back,
//! or one change away.
use super::{
    diagram::Diagram,
    dice::Dice,
    draft::{Draft, Drafts},
    judge::{Fault, Judge, Work},
    level::{gauge, level, raw, shallow, Level, DEPTHS, LEAST, LONGEST, SCORED, SHORTEST},
    motif::{charm, Charm, Kind},
    norm::WEIGHTS,
    role::loose,
    score::{features, measure, score, Features},
    tesuji::{mask, tesuji, Shown},
    trap::{before, trap},
    undo::earlier,
    weave::weight,
};
use rust_tsume::board::Move;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

/// What the works are to excel in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Points that a solver remembers, and a good look.
    Charm,
    /// Likeness to prize works in what makes them hard.
    Hard,
    /// A high level among prize works, without a weak side.
    Prize,
    /// The same, deeper still, and again and again a drop that could be no
    /// other: of a piece that blocks, or of one that checks from afar.
    Only,
    /// As many tesuji as they can hold, and something to choose at every
    /// turn. Found by `weave`.
    Tesuji,
}

impl Aim {
    /// Is the level among prize works measured?
    pub fn levels(self) -> bool {
        matches!(self, Aim::Prize | Aim::Only)
    }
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
    /// What every work has to show.
    pub motif: Option<Kind>,
}

impl Plan {
    /// Are so many other defences that last as long no reason to drop a work?
    /// Of the 46 prize works that could be checked, 43 have no more than 3, and
    /// 22 have some.
    pub fn spares(&self, equal: usize) -> bool {
        let most = match self.aim {
            Aim::Prize | Aim::Only => 3,
            Aim::Tesuji => 1,
            _ => 0,
        };
        equal <= most
    }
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
    /// Measured only if the works are to come near to prize works.
    pub level: Option<Level>,
    /// What the shelf orders by.
    pub rating: f32,
    pub equal: usize,
    /// Pieces the line hardly needs. Measured with the level.
    pub loose: usize,
    /// Measured only if the works are to hold many of them.
    pub tesuji: Vec<Shown>,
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
    pub(super) fn add(&mut self, other: &Self) {
        self.judged += other.judged;
        self.complete += other.complete;
        self.cooked += other.cooked;
        self.surplus += other.surplus;
        self.open += other.open;
    }
}

/// Length, chief motif, pieces given up or drops that could be no other.
type Cell = (usize, Option<Kind>, usize);

const PER_CELL: usize = 16;
/// Works in a cell that end in the same way.
const PER_END: usize = 3;
const END: usize = 5;
const TOP: usize = 30;
const REACH: usize = 4;
/// Share of the time that an island with nothing to go on from gives to
/// random diagrams alone.
const EARLY: f64 = 0.15;
/// The longest round, in time and in diagrams judged by one island. Between
/// two rounds the islands draw from all that was found.
const ROUND: (f64, f64) = (60.0, 20_000.0);
const ROUNDS: usize = 3;
/// Visits that find the mate of an easy diagram. One that takes less is not
/// kept, unless it takes this share of what the one it comes from does.
const EASY: (u64, u64) = (500, 2);
/// What a work without the wanted motif loses, more than it can make up for.
const LACKING: f32 = 20.0;

pub fn ending(w: &Work) -> &[Move] {
    &w.line[w.plies().saturating_sub(END)..]
}

struct Island {
    plan: Plan,
    /// Its own, unlike the one of the plan.
    seed: u64,
    dice: Dice,
    judge: Judge,
    gauge: Judge,
    cells: BTreeMap<Cell, Vec<Entry>>,
    drafts: Drafts,
    /// Begin with random diagrams for a while, as there is nothing else.
    fresh: bool,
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
    fn new(plan: Plan, seed: u64) -> Self {
        Self {
            plan,
            seed,
            dice: Dice::new(seed),
            judge: Judge::new(plan.visits, 60_000, 2),
            gauge: gauge(),
            cells: BTreeMap::new(),
            drafts: Drafts::default(),
            fresh: true,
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

    /// Begin with the given diagrams and the works of earlier islands, then
    /// look for more until the limit.
    fn run(
        mut self,
        given: Vec<Diagram>,
        works: Vec<Entry>,
        drafts: Vec<Draft>,
    ) -> (Vec<Entry>, Vec<Draft>, Tally) {
        for x in drafts {
            self.seen.insert(x.diagram.clone());
            self.drafts.place(x);
        }
        for mut x in works {
            x.turns = (0, 0);
            self.seen.insert(x.work.diagram.clone());
            self.place(x);
        }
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
        self.fresh = self.cells.is_empty();
        while !self.past(1.0) {
            if !self.drafts.is_empty() && self.dice.below(40) > 0 {
                for _ in 0..40 {
                    if self.past(1.0) {
                        break;
                    }
                    self.redraft();
                }
                continue;
            }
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
        (all, self.drafts.into_all().collect(), self.tally)
    }

    /// Go on from a draft, or from a work, to something near it.
    fn redraft(&mut self) {
        let work = match self.dice.below(4) {
            0 => self.choose(),
            _ => None,
        };
        let (d, at) = match (work, self.drafts.choose(&mut self.dice)) {
            (Some((cell, i)), _) => {
                let w = &self.cells[&cell][i].work;
                (&w.diagram, &w.at)
            }
            (_, Some(x)) => (&x.diagram, &x.at),
            _ => return,
        };
        let (n, dice) = (at.len() - 1, &mut self.dice);
        let (way, diagram, guess) = match dice.below(20) {
            0..=12 => {
                let mut next = dice.pick(&mut d.changes(REACH));
                if dice.below(3) == 0 {
                    next = next.and_then(|d| dice.pick(&mut d.changes(REACH)));
                }
                (Way::Change, next, n)
            }
            13..=17 => {
                let all = earlier(d).into_iter().map(|s| (s.diagram, s.weight));
                let next = dice.deal(all.collect()).into_iter().next();
                (Way::Undo, next, n + 2)
            }
            // The line without its first moves.
            _ => {
                let skip = 2 * (1 + dice.below(n / 2));
                let rest = (skip + 4 < n).then(|| Diagram::of(&at[skip]));
                (Way::Change, rest, n.saturating_sub(skip))
            }
        };
        let (Some(diagram), true) = (diagram, guess <= self.plan.most) else {
            return;
        };
        let (from, least) = (d.clone(), 5);
        let c = Candidate {
            diagram,
            way,
            least,
            guess,
        };
        self.attempt(&c, Some(&from));
    }

    /// The next diagrams to judge, and what they come from. None if there is
    /// nothing to go on from.
    fn next(&mut self) -> Option<(Vec<Candidate>, Option<Diagram>)> {
        let early = self.fresh && !self.past(EARLY);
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
            let seeds = match self.plan.motif {
                Some(Kind::Unpromoted) => self.declined(),
                _ => (0..30)
                    .map(|_| Candidate {
                        diagram: Diagram::random(&mut self.dice),
                        way: Way::Seed,
                        least: 1,
                        guess: 3,
                    })
                    .collect(),
            };
            return Some((seeds, None));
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
            Way::Undo => earlier(&d)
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

    /// Diagrams that begin with a promotion declined, if the limit does not
    /// come first.
    fn declined(&mut self) -> Vec<Candidate> {
        let mut out = vec![];
        while out.is_empty() && !self.past(1.0) {
            let Some((d, at)) = trap(&mut self.dice) else {
                continue;
            };
            self.tally.judged += 1;
            let most = self.plan.most.saturating_sub(2) as u16;
            let Ok(w) = self.judge.judge(&d, 1, most, 5) else {
                continue;
            };
            let plies = w.plies() + 2;
            out.extend(before(&d, at).into_iter().map(|diagram| Candidate {
                diagram,
                way: Way::Seed,
                least: plies,
                guess: plies,
            }));
        }
        out
    }

    /// A work to go on from: any length as often as any other, then half the
    /// time any cell, and half the time one of the best. A high level is rare,
    /// so under that aim the best get most of the time.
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
        let wide = match self.plan.aim {
            Aim::Prize | Aim::Only => 1,
            _ => 4,
        };
        if self.dice.below(8) < wide {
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
        if self.plan.aim == Aim::Prize && !matches!(c.way, Way::Seed | Way::Given) {
            // Most of what is made is solved at once. That is told long before
            // anything else about it.
            let b = c.diagram.board()?;
            match self.judge.wins(&b) {
                Some((true, visits)) if !shallow(visits, c.guess) => {}
                _ => return None,
            }
        }
        if self.plan.aim == Aim::Only {
            self.draft(c, from);
            return None;
        }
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

    /// Keep what has drops that could be no other, complete or not.
    fn draft(&mut self, c: &Candidate, from: Option<&Diagram>) {
        let most = self.plan.most as u16;
        let guess = most.min(c.guess as u16);
        // What takes far longer to solve than what it comes from seldom has a
        // mate, and what takes far less is not worth a closer look.
        if let Some(x) = from.and_then(|d| self.judge.wins(&d.board()?)) {
            let Some(b) = c.diagram.board() else {
                return;
            };
            self.judge
                .allow(self.plan.visits.min(4 * x.1.max(EASY.0 / 2)));
            let found = self.judge.wins(&b);
            self.judge.allow(self.plan.visits);
            match found {
                Some((true, visits)) if visits >= EASY.0.min(x.1 / EASY.1) => {}
                Some(_) => return,
                None => return self.tally.open += 1,
            }
        }
        let solved = self.judge.solve(&c.diagram, c.least as u16, most, guess);
        let (line, at) = match solved {
            Ok(x) => x,
            Err(Fault::Surplus) => return self.tally.surplus += 1,
            Err(Fault::Open) => return self.tally.open += 1,
            Err(_) => return,
        };
        // To measure a work takes much longer than to draft one.
        let worth = match Draft::new(
            &mut self.judge,
            &self.drafts,
            &c.diagram,
            line.clone(),
            at.clone(),
        ) {
            Some(x) if x.cooked > 0 => {
                self.tally.cooked += 1;
                self.drafts.place(x);
                return;
            }
            Some(x) => {
                self.tally.complete += 1;
                let flawless = x.last == 0;
                self.drafts.place(x) && flawless
            }
            // Something has to be there to go on from.
            None => self.drafts.is_empty(),
        };
        if worth {
            if let Ok(w) = self.judge.beside(&c.diagram, line, at) {
                self.shelve(w, c.way, from);
            }
        }
    }

    fn entry(&mut self, work: Work, equal: usize, way: Way, from: Option<&Diagram>) -> Entry {
        let mut f = features(&work);
        f.solve = (self.judge.effort(&work.at[0], 30_000) as f32 + 1.0).log2();
        // The wrong checks cost too much to measure here.
        f.refute = 9.4;
        let hard = score(&f, work.plies(), equal, work.last.len());
        let charm = charm(&mut self.judge, &work);
        // It takes as long to measure as dozens of diagrams to judge.
        let (blocks, drops) = charm.only();
        let worth = match self.plan.aim {
            Aim::Prize => true,
            Aim::Only => blocks + drops > 0,
            _ => false,
        };
        let level = worth.then(|| level(&raw(&mut self.gauge, &work)));
        let loose = match worth {
            true => loose(&mut self.judge, &work.at[0], &work.line),
            false => 0,
        };
        let rating = rate(
            &self.plan,
            hard,
            &charm,
            level.as_ref(),
            loose,
            equal,
            work.last.len(),
        );
        Entry {
            work,
            charm,
            features: f,
            hard,
            level,
            rating,
            equal,
            loose,
            tesuji: vec![],
            way,
            from: from.cloned(),
            seed: self.plan.seed,
            turns: (0, 0),
        }
    }

    fn cell(&self, x: &Entry) -> Cell {
        if self.plan.aim == Aim::Only {
            let (blocks, drops) = x.charm.only();
            return (
                x.work.plies(),
                x.charm.chief(),
                4 * blocks.min(3) + drops.min(3),
            );
        }
        let given_up = x.features.sacrifices.min(3);
        // What the defender does well earns few points, and yet prize works
        // seldom lack it.
        let defence = [Kind::BareBlock, Kind::Block, Kind::MovedBlock];
        let shown = |k: &Kind| self.plan.aim == Aim::Prize && x.charm.of(*k) > 0.0;
        let chief = defence.into_iter().find(shown).or(x.charm.chief());
        (x.work.plies(), chief, given_up)
    }

    /// Would this work find a place if it were better by so much?
    fn fits(&self, x: &Entry, more: f32) -> bool {
        let Some(v) = self.cells.get(&self.cell(x)) else {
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
        let sound = x.work.plies() >= 5 && self.plan.spares(equal) && x.work.last.is_empty();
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
        self.place(x);
    }

    /// Put a work that fits where it belongs.
    fn place(&mut self, x: Entry) {
        let cell = self.cell(&x);
        let v = self.cells.entry(cell).or_default();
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

/// More than this above the usual, in standard deviations, does not make up
/// for a weak side.
const ENOUGH: f32 = 1.0;

/// What a work counts for whose level was not measured.
const UNKNOWN: f32 = -2.0;
/// What a piece takes off that the line hardly needs.
const LOOSE: f32 = 1.2;

fn all_round(level: &Level) -> f32 {
    let apart = |i: usize| level.measures[i].apart.clamp(LEAST, ENOUGH);
    let scored: f32 = (0..SCORED).map(|i| WEIGHTS[i] * apart(i)).sum();
    scored + 0.3 * apart(SCORED)
}

fn rate(
    plan: &Plan,
    hard: f32,
    charm: &Charm,
    level: Option<&Level>,
    loose: usize,
    equal: usize,
    last: usize,
) -> f32 {
    let lacks = plan.motif.is_some_and(|k| charm.of(k) == 0.0);
    let points = match plan.aim {
        Aim::Hard => hard,
        Aim::Charm => {
            // Neither is worth much without the other, and flaws count twice.
            charm.total() + hard - 0.5 * last as f32 - 0.5 * equal.min(4) as f32
        }
        Aim::Prize | Aim::Only => {
            let good = 0.1 * charm.total().min(8.0) - 0.15 * equal.min(8) as f32;
            let points = level.map_or(UNKNOWN, all_round) + good - LOOSE * loose as f32;
            if plan.aim == Aim::Prize {
                points
            } else {
                let (blocks, drops) = charm.only();
                let deep = |l: &Level| DEPTHS.map(|i| l.measures[i].apart.clamp(LEAST, 2.0));
                let deep: f32 = level.map_or(0.0, |l| deep(l).iter().sum());
                points + 0.4 * deep + 0.5 * (blocks + drops) as f32
            }
        }
        Aim::Tesuji => unreachable!("weighed by `weave`"),
    };
    points - if lacks { LACKING } else { 0.0 }
}

/// What an island starts a later round from: a few works, each with an ending
/// of its own. One island in four gets the kin of a single good work, to
/// improve on it, and now and then one starts afresh.
fn parents(plan: &Plan, all: &[Entry], dice: &mut Dice) -> Vec<Entry> {
    // Flaws would pass on to what comes from them.
    let sound = |x: &&Entry| plan.spares(x.equal) && x.work.last.is_empty() && x.work.plies() >= 5;
    let mut pool: Vec<&Entry> = all.iter().filter(sound).collect();
    if pool.len() < 10 {
        pool = all.iter().filter(|x| x.work.plies() > 1).collect();
    }
    // The best of every ending, in order.
    let mut ends = HashSet::new();
    let mut best = pool.clone();
    best.retain(|x| ends.insert(ending(&x.work)));
    let luck = dice.below(20);
    if !plan.given_only && luck < 2 {
        return vec![];
    }
    if luck < 7 && !best.is_empty() {
        let end = ending(&best[dice.below(best.len().min(60))].work);
        let kin = |x: &&&Entry| x.work.line.ends_with(&end[end.len().saturating_sub(3)..]);
        return pool.iter().filter(kin).take(12).copied().cloned().collect();
    }
    let mut common: HashMap<Kind, usize> = HashMap::new();
    for kind in best.iter().flat_map(|x| x.charm.kinds()) {
        *common.entry(kind).or_default() += 1;
    }
    let rare = |x: &&Entry| x.charm.kinds().iter().any(|k| common[k] * 10 < best.len());
    let short = |x: &&Entry| x.work.plies() <= 9;
    let mut out: Vec<&Entry> = vec![];
    for (n, mut group) in [
        (6, best.iter().copied().take(80).collect::<Vec<_>>()),
        (6, best.iter().copied().filter(rare).take(150).collect()),
        (8, best.iter().copied().filter(short).collect()),
    ] {
        group.retain(|x| !out.iter().any(|y| ending(&x.work) == ending(&y.work)));
        out.extend((0..n).map_while(|_| dice.pick(&mut group)));
    }
    out.into_iter().cloned().collect()
}

/// Put what the islands found in order, the best first, and drop what is
/// much like something better.
fn sift(all: &mut Vec<Entry>) {
    all.sort_by(|a, b| {
        let order = b.rating.total_cmp(&a.rating);
        order.then_with(|| a.work.diagram.cmp(&b.work.diagram))
    });
    let mut lines = HashSet::new();
    let mut ends: HashMap<(usize, Vec<Move>), usize> = HashMap::new();
    all.retain(|x| {
        if !lines.insert(x.work.line.clone()) {
            return false;
        }
        let end = (x.work.plies(), ending(&x.work).to_vec());
        let same = ends.entry(end).or_default();
        *same += 1;
        *same <= PER_CELL
    });
}

/// Run the islands in rounds and put together what they found, the best
/// first. The given diagrams are dealt out among them in the first round.
pub fn evolve(plan: &Plan, given: &[Diagram]) -> (Vec<Entry>, Tally) {
    let mut plan = *plan;
    let parts = match plan.limit {
        Limit::Time(t) => t.as_secs_f64() / ROUND.0,
        Limit::Steps(n) => n as f64 / plan.threads as f64 / ROUND.1,
    };
    let rounds = (parts.ceil() as usize).max(ROUNDS);
    plan.limit = match plan.limit {
        Limit::Time(t) => Limit::Time(t / rounds as u32),
        Limit::Steps(n) => Limit::Steps(n.div_ceil(rounds as u64)),
    };
    let (mut all, mut tally) = (vec![], Tally::default());
    let mut dice = Dice::new(plan.seed);
    let mut drafts: Vec<Vec<Draft>> = vec![vec![]; plan.threads];
    for round in 0..rounds {
        let islands: Vec<_> = (0..plan.threads)
            .map(|thread| {
                let (mut own, mut works) = (vec![], vec![]);
                if round == 0 {
                    // A few go to several islands rather than leave one idle.
                    let all = given.iter().cycle().take(given.len().max(plan.threads));
                    own.extend(all.skip(thread).step_by(plan.threads).cloned());
                } else {
                    works = parents(&plan, &all, &mut dice);
                }
                // Its own drafts, and a few of the others.
                let mut kept = vec![];
                for (i, x) in drafts.iter().enumerate() {
                    let near = |_: &&Draft| i == thread || dice.below(10) == 0;
                    kept.extend(x.iter().filter(near).cloned());
                }
                let seed = dice.roll();
                std::thread::Builder::new()
                    // The search goes deep.
                    .stack_size(256 << 20)
                    .spawn(move || Island::new(plan, seed).run(own, works, kept))
                    .expect("a thread")
            })
            .collect();
        for (island, kept) in islands.into_iter().zip(&mut drafts) {
            let (found, rest, part) = island.join().expect("an island");
            all.extend(found);
            *kept = rest;
            tally.add(&part);
        }
        if let Some(k) = plan.motif {
            all.retain(|x| x.charm.of(k) > 0.0);
        }
        sift(&mut all);
    }
    (all, tally)
}

/// A work from elsewhere, measured in full.
pub fn appraise(judge: &mut Judge, plan: &Plan, work: Work, equal: usize, way: Way) -> Entry {
    let mut x = Entry {
        charm: charm(judge, &work),
        features: features(&work),
        hard: 0.0,
        level: None,
        rating: 0.0,
        equal,
        loose: 0,
        tesuji: vec![],
        way,
        from: None,
        seed: 0,
        turns: (0, 0),
        work,
    };
    settle(judge, plan, &mut x);
    x
}

/// Measure what was guessed while looking for works.
pub fn settle(judge: &mut Judge, plan: &Plan, x: &mut Entry) {
    measure(judge, &x.work, &mut x.features);
    let (plies, last) = (x.work.plies(), x.work.last.len());
    x.hard = score(&x.features, plies, x.equal, last);
    let many = plan.aim == Aim::Tesuji;
    if plan.aim.levels() || many && (SHORTEST..=LONGEST).contains(&plies) {
        x.level = Some(level(&raw(&mut gauge(), &x.work)));
    }
    if x.level.is_some() || many {
        x.loose = loose(judge, &x.work.at[0], &x.work.line);
    }
    if many {
        x.tesuji = tesuji(judge, &x.work.line, &x.work.at);
        x.rating = weight(judge, &x.work, mask(&x.tesuji), x.equal, x.loose);
        return;
    }
    x.rating = rate(
        plan,
        x.hard,
        &x.charm,
        x.level.as_ref(),
        x.loose,
        x.equal,
        last,
    );
}
