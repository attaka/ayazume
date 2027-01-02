//! Works that hold as many tesuji as they can. They are woven from the end:
//! two plies are put before a complete work, which stays complete if no other
//! check mates and no other reply holds out longer. All that comes after is
//! known already, so that long works cost little more than short ones.
use super::{
    diagram::Diagram,
    dice::Dice,
    judge::{Answer, Judge, Keeps, Try, Work},
    level::tempting,
    motif::cleared,
    role::loose,
    shelf::{Limit, Plan, Tally},
    tesuji::{latent, mask, tesuji, worth, Tesuji},
    undo::{earlier, taking, Step},
};
use rust_tsume::{
    board::Move,
    movegen::{checking_moves, legal_moves},
    piece::{Color, Piece, PieceKind},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    time::Instant,
};

#[derive(Clone, Debug)]
pub struct Strand {
    pub work: Work,
    /// Its tesuji, one bit for each.
    pub mask: u32,
    /// Those it would have if a piece came to where it stands from the start.
    pub latent: u32,
    /// Wrong checks that tempt, for each turn.
    pub tempting: Vec<usize>,
    /// Other best defences.
    pub equal: usize,
    /// Pieces the line hardly needs.
    pub loose: usize,
    pub rating: f32,
    /// The rating, and what may yet come of it.
    promise: f32,
    /// How often it was gone on from, two plies back and by changes.
    turns: (usize, usize),
}

/// Does this check take a piece?
fn takes(w: &Work, ply: usize) -> bool {
    w.at[ply].squares[w.line[ply].to as usize].is_some()
}

/// What a work counts for under this aim. That it begins with a capture is
/// left out, as a block or a flight may still come before it.
pub fn rate(w: &Work, mask: u32, tempting: &[usize], equal: usize, loose: usize) -> f32 {
    // By the last move the work is done.
    let turns = &tempting[..(tempting.len() - 1).max(1)];
    let live: f32 = turns.iter().map(|&n| (n as f32 + 1.0).log2()).sum();
    let usual = live / turns.len() as f32;
    // To take what has just come there is no plain capture.
    let takes = |ply: &usize| takes(w, *ply) && w.line[*ply - 1].to != w.line[*ply].to;
    let taken = (2..w.plies()).step_by(2).filter(takes).count();
    let plain = taken.saturating_sub(w.plies() / 10);
    worth(mask) + 1.5 * (usual - 2.3).min(0.3) + 0.04 * live
        - 0.07 * w.diagram.pieces() as f32
        - 0.05 * w.diagram.hand.iter().sum::<u8>() as f32
        - 0.5 * plain as f32
        - 0.25 * loose.min(6) as f32
        - 0.5 * equal as f32
        - 0.6 * w.last.len().min(2) as f32
}

/// What spoiled the steps before the same work, and how often: replies that
/// save the king, and other checks that mate.
pub type Spoilers = HashMap<Move, u32>;

/// What becomes of a work with a step put before it.
pub enum Attached {
    /// It is complete, with so many more best defences.
    Whole(Box<Work>, usize),
    /// The step holds but for this check, which mates as well.
    Cooked(Move),
    Broken,
}

/// Put a step before a work.
pub fn attach(
    judge: &mut Judge,
    spoilers: &mut Spoilers,
    visits: u64,
    s: &Step,
    w: &Work,
) -> Attached {
    let Some(b) = s.diagram.board() else {
        return Attached::Broken;
    };
    let n = w.plies() as u16;
    let mut checks = checking_moves(&b);
    if !checks.contains(&s.check) {
        return Attached::Broken;
    }
    let after = b.apply(s.check);
    let mut replies = legal_moves(&after);
    if !replies.contains(&s.reply) || after.apply(s.reply).hash != w.at[0].hash {
        return Attached::Broken;
    }
    // What spoiled others is the likeliest to spoil this one.
    let order = |m: &Move, all: &Spoilers| (Reverse(all.get(m).copied()), m.drop_kind.is_some());
    replies.sort_by_cached_key(|m| order(m, spoilers));
    checks.sort_by_cached_key(|m| order(m, spoilers));
    // A reply that saves the king is found sooner than another mate, and most
    // of them soon.
    for budget in [visits.min(BRIEF), visits] {
        judge.allow(budget);
        for r in replies.iter().filter(|r| **r != s.reply) {
            match judge.wins(&after.apply(*r)) {
                Some((true, _)) => {}
                None if budget < visits => {}
                found => {
                    if found.is_some() {
                        *spoilers.entry(*r).or_default() += 1;
                    }
                    judge.allow(visits);
                    return Attached::Broken;
                }
            }
        }
    }
    let (mut tries, mut saviours) = (vec![], vec![]);
    for check in checks.into_iter().filter(|c| *c != s.check) {
        match judge.answer(&b.apply(check), &mut saviours) {
            Answer::Refuted { reply, effort } => tries.push(Try {
                ply: 0,
                check,
                reply,
                effort,
            }),
            Answer::Mates => {
                *spoilers.entry(check).or_default() += 1;
                return Attached::Cooked(check);
            }
            Answer::Open => return Attached::Broken,
        }
    }
    let Some(equal) = judge.rivals(&after, &s.reply, n) else {
        return Attached::Broken;
    };
    tries.extend(w.tries.iter().map(|t| Try {
        ply: t.ply + 2,
        check: t.check,
        reply: t.reply,
        effort: t.effort,
    }));
    let mut line = vec![s.check, s.reply];
    line.extend(&w.line);
    let mut at = vec![b, after];
    at.extend(w.at.iter().cloned());
    let work = Work {
        diagram: s.diagram.clone(),
        line,
        at,
        tries,
        last: w.last.clone(),
    };
    Attached::Whole(Box::new(work), equal)
}

/// What a work from elsewhere counts for under this aim, all in all.
pub fn weight(judge: &mut Judge, w: &Work, mask: u32, equal: usize, loose: usize) -> f32 {
    let turns = (0..w.plies()).step_by(2);
    let live: Vec<usize> = turns
        .map(|i| tempting(judge, &w.at[i], &w.line[i]))
        .collect();
    rate(w, mask, &live, equal, loose)
}

/// What is known of a complete work before anything that takes long.
#[derive(Clone, Copy)]
struct Signs {
    mask: u32,
    latent: u32,
    equal: usize,
}

impl Signs {
    fn of(judge: &mut Judge, w: &Work, equal: usize) -> Self {
        Self {
            mask: mask(&tesuji(judge, &w.line, &w.at)),
            latent: latent(judge, &w.line, &w.at),
            equal,
        }
    }

    /// What the tesuji count for that one more step may bring.
    fn hope(&self) -> f32 {
        0.3 * worth(self.latent & !self.mask)
    }
}

impl Strand {
    fn new(work: Work, signs: Signs, tempting: Vec<usize>, loose: usize) -> Self {
        let rating = rate(&work, signs.mask, &tempting, signs.equal, loose);
        Self {
            work,
            mask: signs.mask,
            latent: signs.latent,
            tempting,
            equal: signs.equal,
            loose,
            rating,
            promise: rating + signs.hope(),
            turns: (0, 0),
        }
    }

    /// Does it begin with a capture?
    pub fn takes_first(&self) -> bool {
        takes(&self.work, 0)
    }

    /// All by which it may be rare.
    fn kinds(&self) -> u64 {
        kinds(self.mask, self.latent)
    }
}

fn kinds(mask: u32, latent: u32) -> u64 {
    u64::from(mask) | u64::from(latent & !mask) << 32
}

/// Measure the rest, but for what is known to tempt in the later turns.
fn weigh(judge: &mut Judge, work: Work, signs: Signs, rest: &[usize]) -> Strand {
    let turns = (0..work.plies()).step_by(2);
    let new = turns.len() - rest.len();
    let first = turns.take(new);
    let mut live: Vec<usize> = first
        .map(|i| tempting(judge, &work.at[i], &work.line[i]))
        .collect();
    live.extend(rest);
    let loose = loose(judge, &work.at[0], &work.line);
    Strand::new(work, signs, live, loose)
}

/// A work that was weighed before, but for its tesuji.
pub fn again(
    judge: &mut Judge,
    work: Work,
    tempting: Vec<usize>,
    equal: usize,
    loose: usize,
) -> Strand {
    let signs = Signs::of(judge, &work, equal);
    Strand::new(work, signs, tempting, loose)
}

/// A work from elsewhere.
pub fn fresh(judge: &mut Judge, work: Work) -> Strand {
    let equal = judge.equals(&work).unwrap_or(9);
    let signs = Signs::of(judge, &work, equal);
    weigh(judge, work, signs, &[])
}

/// What a start would be without one of its pieces, or with one more.
struct Needs {
    /// Defenders that do their own side harm.
    harm: [bool; 81],
}

impl Needs {
    fn of(judge: &mut Judge, w: &Work) -> Self {
        let b = &w.at[0];
        let mut harm = [false; 81];
        for (s, harms) in harm.iter_mut().enumerate() {
            let theirs = |p: Piece| p.color == Color::White && p.kind != PieceKind::King;
            if b.squares[s].is_some_and(theirs) {
                let gone = cleared(b, s);
                *harms = gone.is_some_and(|b| matches!(judge.wins(&b), Some((false, _))));
            }
        }
        Self { harm }
    }

    /// How much sooner a step should be tried for what it sets up. A piece
    /// that leaves the square that the attacker enters with one of his next
    /// moves, and could have been taken there, is one that was spared. A piece
    /// given up should lure a defender to where it does harm. What is taken
    /// next should have come there to block, and a piece that comes back later
    /// should have left.
    fn weight(&self, s: &Step, line: &[Move]) -> f32 {
        let mut ours = line.iter().step_by(2);
        let leaves = |x: &Move| s.reply.from == Some(x.to) && s.check.to != x.to;
        let given = s.reply.to == s.check.to;
        let enters = given && ours.clone().take(4).any(leaves);
        let lures = given && self.harm[s.reply.to as usize];
        let blocks = !given && s.reply.to == line[0].to;
        let back = |x: &Move| x.from == Some(s.check.to) && s.check.from == Some(x.to);
        let returns = ours.any(back);
        [(enters, 12.0), (lures, 3.0), (blocks, 8.0), (returns, 6.0)]
            .iter()
            .filter(|x| x.0)
            .fold(s.weight, |w, x| w * x.1)
    }
}

/// Visits that are enough for most replies that save the king.
const BRIEF: u64 = 150;
/// Other best defences that a work may have.
const EQUAL: usize = 1;
const PER_LENGTH: usize = 60;
const PER_MASK: usize = 3;
const PER_END: usize = 8;
/// The best of every tesuji are kept beside the best of all.
const PER_KIND: usize = 6;
const REACH: usize = 4;

/// The length, and whether the first check takes a piece. Such a start is no
/// good, but what the defender puts in the way is taken next.
type Cell = (usize, bool);

fn cell(w: &Work) -> Cell {
    (w.plies(), takes(w, 0))
}

#[derive(Default)]
struct Pool(BTreeMap<Cell, Vec<Strand>>);

fn ending(w: &Work) -> &[Move] {
    &w.line[w.plies().saturating_sub(3)..]
}

impl Pool {
    /// Is there a place for a work like this behind the better ones?
    fn takes(&self, w: &Work, kinds: u64, promise: f32) -> bool {
        let Some(v) = self.0.get(&cell(w)) else {
            return true;
        };
        let better: Vec<&Strand> = v.iter().take_while(|y| y.promise >= promise).collect();
        let same = better.iter().filter(|y| y.kinds() == kinds).count();
        let alike = |y: &&&Strand| ending(&y.work) == ending(w);
        let has = |k: u32| better.iter().filter(|y| y.kinds() >> k & 1 == 1).count();
        let rare = (0..64).any(|k| kinds >> k & 1 == 1 && has(k) < PER_KIND);
        let ends = better.iter().filter(alike).count();
        same < PER_MASK
            && (rare || better.len() < PER_LENGTH && ends < PER_END)
            && !better.iter().any(|y| y.work.line == w.line)
    }

    fn place(&mut self, x: Strand) {
        if !self.takes(&x.work, x.kinds(), x.promise) {
            let v = self.0.get_mut(&cell(&x.work));
            let all = v.into_iter().flatten();
            for y in all.filter(|y| y.work.line == x.work.line) {
                let (a, b) = (y.turns, x.turns);
                y.turns = (a.0.max(b.0), a.1.max(b.1));
            }
            return;
        }
        let cell = cell(&x.work);
        let mut v = self.0.remove(&cell).unwrap_or_default();
        v.retain(|y| y.work.line != x.work.line);
        v.insert(v.partition_point(|y| y.promise >= x.promise), x);
        // What is there behind it may have to go.
        self.0.insert(cell, vec![]);
        for y in v {
            if self.takes(&y.work, y.kinds(), y.promise) {
                self.0.get_mut(&cell).unwrap().push(y);
            }
        }
    }

    fn all(&self) -> impl Iterator<Item = &Strand> {
        self.0.values().flatten()
    }
}

struct Loom {
    plan: Plan,
    dice: Dice,
    judge: Judge,
    pool: Pool,
    seen: HashSet<Diagram>,
    tally: Tally,
    start: Instant,
    steps: u64,
}

impl Loom {
    fn over(&self) -> bool {
        match self.plan.limit {
            Limit::Steps(_) => self.tally.judged >= self.steps,
            Limit::Time(t) => self.start.elapsed() >= t,
        }
    }

    /// Keep a complete work if it is good enough. What tempts in the turns of
    /// `near` is taken for what tempts here in the last turns, for good if the
    /// work only goes before it.
    fn keep(&mut self, mut work: Work, equal: usize, near: Option<&Strand>) {
        /// More than that seldom tempt at one turn, and no more pieces than
        /// these are loose without being in the way.
        const MANY: usize = 10;
        self.tally.complete += 1;
        let mut signs = Signs::of(&mut self.judge, &work, equal);
        let turns = work.plies().div_ceil(2);
        let known = near.map_or(&[][..], |x| &x.tempting);
        let known = &known[known.len().saturating_sub(turns)..];
        let mut guess = vec![MANY; turns - known.len()];
        guess.extend(known);
        let best = rate(&work, signs.mask, &guess, equal, 0) + signs.hope();
        if !self
            .pool
            .takes(&work, kinds(signs.mask, signs.latent), best)
        {
            return;
        }
        // What comes off makes it better, but takes time to find.
        if let Some(w) = self.judge.trimmed(&work) {
            signs = Signs::of(&mut self.judge, &w, equal);
            work = w;
        }
        let before =
            |x: &Strand| x.work.plies() < work.plies() && work.line.ends_with(&x.work.line);
        let rest = if near.is_some_and(before) { known } else { &[] };
        let x = weigh(&mut self.judge, work, signs, rest);
        self.pool.place(x);
    }

    /// Every tesuji gets its share, whatever the others are worth. Then the
    /// longer works come more often, as there is more to them, and the best of
    /// them, as long as there is something new to be had from them.
    fn choose(&mut self) -> Option<Strand> {
        let present = self.pool.all().fold(0, |all, x| all | x.kinds());
        let mut all: Vec<u32> = (0..64).filter(|k| present >> k & 1 == 1).collect();
        // Now and then any work.
        all.push(64);
        let kind = self.dice.pick(&mut all)?;
        let has = |x: &Strand| kind == 64 || x.kinds() >> kind & 1 == 1;
        let cells = self.pool.0.iter().filter(|(_, v)| v.iter().any(has));
        let cells: Vec<Cell> = cells.map(|(c, _)| *c).collect();
        let n = cells.len();
        if n == 0 {
            return None;
        }
        let cell = cells[self.dice.below(n).max(self.dice.below(n))];
        let v = self.pool.0.get_mut(&cell)?;
        const SPENT: f32 = 0.5;
        let mut score = |x: &Strand| {
            let luck = self.dice.below(200) as f32 / 100.0;
            x.promise - SPENT * x.turns.0 as f32 + luck
        };
        let scores: Vec<f32> = v.iter().map(&mut score).collect();
        let some = (0..v.len()).filter(|&i| has(&v[i]));
        let i = some.max_by(|&a, &b| scores[a].total_cmp(&scores[b]))?;
        let x = v[i].clone();
        v[i].turns.0 += 1;
        Some(x)
    }

    fn seed(&mut self) {
        for _ in 0..40 {
            let d = Diagram::random(&mut self.dice);
            self.tally.judged += 1;
            if let Ok(w) = self.judge.judge(&d, 1, 9, 3) {
                let equal = self.judge.equals(&w).unwrap_or(9);
                if equal <= EQUAL && w.last.is_empty() {
                    self.keep(w, equal, None);
                }
            }
        }
    }

    /// Put every step there is before a work. There are seldom more than a
    /// hundred.
    fn back(&mut self, x: &Strand) {
        if x.work.plies() + 2 > self.plan.most {
            return;
        }
        let needs = Needs::of(&mut self.judge, &x.work);
        let mut spoilers = Spoilers::new();
        let d = &x.work.diagram;
        for s in earlier(d).into_iter().chain(taking(d)) {
            if self.over() {
                break;
            }
            if !self.seen.insert(s.diagram.clone()) {
                continue;
            }
            self.tally.judged += 1;
            let (judge, visits) = (&mut self.judge, self.plan.visits);
            match attach(judge, &mut spoilers, visits, &s, &x.work) {
                Attached::Whole(w, equal) if equal + x.equal <= EQUAL => {
                    self.keep(*w, equal + x.equal, Some(x));
                }
                Attached::Whole(..) => {}
                Attached::Cooked(check) => {
                    self.tally.cooked += 1;
                    if needs.weight(&s, &x.work.line) > 3.0 && self.dice.below(4) == 0 {
                        self.mend(x, &s, check);
                    }
                }
                Attached::Broken => {}
            }
        }
    }

    /// Diagrams with the very same line, one change away or two: other steps
    /// lead there.
    fn drift(&mut self, x: &Strand) {
        const TRIES: usize = 80;
        let w = &x.work;
        let mut all = w.diagram.changes(REACH);
        let mut cooks: Vec<(usize, Move)> = vec![];
        let mut near: Vec<Diagram> = vec![];
        for _ in 0..TRIES {
            if self.over() {
                break;
            }
            let twice = self.dice.below(3) == 0;
            let next = match self.dice.pick(&mut near) {
                Some(d) if twice => self.dice.pick(&mut d.changes(REACH)),
                _ => self.dice.pick(&mut all),
            };
            let Some(d) = next.filter(|d| self.seen.insert(d.clone())) else {
                continue;
            };
            self.tally.judged += 1;
            match self.judge.keeps(&d, &w.line, &cooks) {
                Keeps::Yes(w) if w.last.is_empty() => {
                    near.push(d);
                    let equal = self.judge.equals(&w).unwrap_or(9);
                    if equal > EQUAL {
                        continue;
                    }
                    // What tempts hardly changes, and is measured for what is
                    // kept.
                    let y = Strand {
                        work: (*w).clone(),
                        equal,
                        ..x.clone()
                    };
                    self.keep(*w, equal, Some(x));
                    self.back(&y);
                }
                Keeps::Cook(ply, check) if !cooks.contains(&(ply, check)) => {
                    cooks.push((ply, check));
                }
                _ => {}
            }
        }
    }

    /// A step that another mate spoils, but that would add something rare, is
    /// worth a search for a change that leaves only its own line.
    fn mend(&mut self, x: &Strand, s: &Step, check: Move) {
        const GAIN: f32 = 1.4;
        const TRIES: usize = 200;
        const WANT: usize = 3;
        let Some(b) = s.diagram.board() else { return };
        let mut line = vec![s.check, s.reply];
        line.extend(&x.work.line);
        let mut at = vec![b.clone(), b.apply(s.check)];
        at.extend(x.work.at.iter().cloned());
        let shown = mask(&tesuji(&mut self.judge, &line, &at));
        if worth(shown) < worth(x.mask) + GAIN {
            return;
        }
        let mut cooks = vec![(0, check)];
        let mut all = s.diagram.changes(REACH);
        let mut found = 0;
        for _ in 0..TRIES {
            let Some(d) = self.dice.pick(&mut all) else {
                break;
            };
            if found == WANT || self.over() {
                break;
            }
            self.tally.judged += 1;
            match self.judge.keeps(&d, &line, &cooks) {
                Keeps::Yes(w) => {
                    found += 1;
                    let equal = self.judge.equals(&w).unwrap_or(9);
                    if equal <= EQUAL && w.last.is_empty() {
                        self.keep(*w, equal, None);
                    }
                }
                Keeps::Cook(ply, check) if !cooks.contains(&(ply, check)) => {
                    cooks.push((ply, check));
                }
                _ => {}
            }
        }
    }

    fn change(&mut self, x: &Strand) {
        const SIZE: usize = 60;
        let n = x.work.plies() as u16;
        let mut all = x.work.diagram.changes(REACH);
        for _ in 0..SIZE {
            let Some(d) = self.dice.pick(&mut all) else {
                break;
            };
            if self.over() {
                break;
            }
            if !self.seen.insert(d.clone()) {
                continue;
            }
            self.tally.judged += 1;
            // Most of what is made has no mate, and that is told at once.
            let mates = d.board().and_then(|b| self.judge.wins(&b));
            if !matches!(mates, Some((true, _))) {
                continue;
            }
            let most = (n + 6).min(self.plan.most as u16);
            let Ok(w) = self.judge.judge(&d, n.saturating_sub(2).max(1), most, n) else {
                continue;
            };
            let equal = self.judge.equals(&w).unwrap_or(9);
            if equal <= EQUAL && w.last.is_empty() {
                self.keep(w, equal, Some(x));
            }
        }
    }

    fn run(mut self, given: Vec<Diagram>, kin: Vec<Strand>) -> (Vec<Strand>, Tally) {
        for x in kin {
            self.seen.insert(x.work.diagram.clone());
            self.pool.place(x);
        }
        for d in given {
            if self.over() {
                break;
            }
            self.tally.judged += 1;
            if let Ok(w) = self.judge.judge(&d, 1, self.plan.most as u16, 9) {
                let equal = self.judge.equals(&w).unwrap_or(9);
                if equal <= EQUAL && w.last.is_empty() {
                    self.keep(w, equal, None);
                }
            }
        }
        while !self.over() {
            if self.seen.len() > 2_000_000 {
                self.seen.clear();
            }
            let few = self.pool.all().count() < 30;
            if !self.plan.given_only && self.dice.below(12) < if few { 9 } else { 1 } {
                self.seed();
                continue;
            }
            let Some(x) = self.choose() else {
                if self.plan.given_only {
                    break;
                }
                self.seed();
                continue;
            };
            let judged = self.tally.judged;
            match x.turns.0 {
                0 => self.back(&x),
                _ if self.dice.below(8) == 0 => self.change(&x),
                _ => self.drift(&x),
            }
            // To find nothing new counts as well, or there might be no end.
            self.tally.judged = self.tally.judged.max(judged + 1);
        }
        (self.pool.0.into_values().flatten().collect(), self.tally)
    }
}

const ROUND: f64 = 60.0;

/// Weave on several looms at once and put together what they made, the best
/// of every length first.
pub fn weave(plan: &Plan, given: &[Diagram], from: Vec<Strand>) -> (Vec<Strand>, Tally) {
    let mut plan = *plan;
    let rounds = match plan.limit {
        Limit::Time(t) => (t.as_secs_f64() / ROUND).ceil().max(1.0) as usize,
        Limit::Steps(n) => (n / plan.threads as u64 / 20_000).max(1) as usize,
    };
    plan.limit = match plan.limit {
        Limit::Time(t) => Limit::Time(t / rounds as u32),
        Limit::Steps(n) => Limit::Steps(n.div_ceil(rounds as u64)),
    };
    let mut dice = Dice::new(plan.seed);
    let (mut pool, mut tally) = (Pool::default(), Tally::default());
    for x in from {
        pool.place(x);
    }
    for round in 0..rounds {
        let looms: Vec<_> = (0..plan.threads)
            .map(|i| {
                let all = given.iter().skip(i).step_by(plan.threads);
                let own = if round == 0 {
                    all.cloned().collect()
                } else {
                    vec![]
                };
                // Each gets a part of all there is.
                let kin = pool.all().filter(|_| dice.below(2) == 0).cloned().collect();
                let loom = Loom {
                    plan,
                    dice: Dice::new(dice.roll()),
                    judge: Judge::new(plan.visits, 60_000, 1),
                    pool: Pool::default(),
                    seen: HashSet::new(),
                    tally: Tally::default(),
                    start: Instant::now(),
                    steps: match plan.limit {
                        Limit::Steps(n) => n.div_ceil(plan.threads as u64),
                        Limit::Time(_) => u64::MAX,
                    },
                };
                std::thread::Builder::new()
                    // The search goes deep.
                    .stack_size(256 << 20)
                    .spawn(move || loom.run(own, kin))
                    .expect("a thread")
            })
            .collect();
        for loom in looms {
            let (found, part) = loom.join().expect("a loom");
            for x in found {
                pool.place(x);
            }
            tally.add(&part);
        }
    }
    (pool.0.into_values().flatten().collect(), tally)
}

/// The names of a set of tesuji.
pub fn names(mask: u32) -> Vec<&'static str> {
    let has = |t: &&Tesuji| mask & t.bit() != 0;
    Tesuji::ALL.iter().filter(has).map(|t| t.name()).collect()
}
