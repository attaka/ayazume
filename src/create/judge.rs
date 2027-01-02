//! Is a diagram a complete work? It has a mate of known least length, no
//! other check mates at any length before the last move, and the attacker
//! keeps nothing. What the budget leaves open never counts as complete.
use super::{
    diagram::{Diagram, KING},
    role::{roles, Role},
};
use crate::{exact::Exact, Board, Move, Profile};
use rust_tsume::{
    control::Control,
    movegen::{checking_moves, legal_moves},
    tt_dfpn::{TtSolver, TtVerifiedVerdict},
};
use std::collections::{BTreeSet, HashMap};

/// Why a diagram is not a complete work.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// Not a proper start: too many pieces, a king in check, two pawns on a
    /// file, or a piece that can never move.
    Illegal,
    NoMate,
    /// The budget ran out.
    Open,
    /// Shorter than asked for, or longer.
    Length,
    /// Every best line leaves the attacker a piece.
    Surplus,
    /// Another check mates as well, at `ply` of this line.
    Cook {
        ply: usize,
        check: Move,
        line: Vec<Move>,
    },
}

/// A check beside the line, and the reply that saves the king from it.
#[derive(Clone, Debug)]
pub struct Try {
    pub ply: usize,
    pub check: Move,
    pub reply: Move,
    /// Positions looked at to show that this reply holds, and that the
    /// replies looked at before it do not.
    pub effort: u64,
}

/// A complete work.
#[derive(Clone, Debug)]
pub struct Work {
    pub diagram: Diagram,
    pub line: Vec<Move>,
    /// The positions along the line, both ends included.
    pub at: Vec<Board>,
    pub tries: Vec<Try>,
    /// Checks that mate instead of the last move, at once or later.
    pub last: Vec<Move>,
}

impl Work {
    pub fn plies(&self) -> usize {
        self.line.len()
    }

    pub fn usi(&self) -> String {
        let line: Vec<_> = self.line.iter().map(Move::to_usi).collect();
        line.join(" ")
    }
}

/// What a complete work can still be blamed for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flaws {
    /// Other checks that mate on the last move.
    pub last: usize,
    /// Other defences that last as long and leave the attacker nothing.
    pub equal: usize,
    /// Squares of pieces that could be taken off without changing the line.
    pub spare: Vec<usize>,
    /// What every piece is there for. An idle one is a flaw.
    pub roles: Vec<(usize, Role)>,
}

impl Flaws {
    pub fn none(&self) -> bool {
        let idle = self.roles.iter().any(|x| x.1 == Role::Idle);
        self.last == 0 && self.equal == 0 && self.spare.is_empty() && !idle
    }
}

/// What becomes of a check.
pub enum Answer {
    Mates,
    Refuted { reply: Move, effort: u64 },
    Open,
}

pub struct Judge {
    mates: TtSolver,
    exact: Exact,
    /// Certified positions with the attacker to move: is there a mate, and
    /// how many positions did it take to know?
    known: HashMap<(u64, u64), (bool, u64)>,
    visits: u64,
    nodes: u64,
    /// How many pieces of each kind the positions in these tables lack.
    lack: [i8; 7],
    /// Judges of positions that lack others, the last asked first.
    asides: Vec<Judge>,
}

/// How many pieces of each kind are missing from a position, or too many.
fn lack(b: &Board) -> [i8; 7] {
    let mut left = [18, 4, 4, 4, 4, 2, 2];
    for k in b
        .squares
        .iter()
        .flatten()
        .filter_map(|p| p.kind.as_hand_kind())
    {
        left[k as usize] -= 1;
    }
    for (n, (ours, theirs)) in left.iter_mut().zip(b.hand_black.iter().zip(b.hand_white)) {
        *n -= (ours + theirs) as i8;
    }
    left
}

/// How much certificates may cost beside the search itself.
const CERTIFY: u64 = 200;
const REMEMBER: usize = 1_000_000;

impl Judge {
    /// `visits` is the budget for the question whether a position has a mate
    /// at all, and `nodes` the one for the least length.
    pub fn new(visits: u64, nodes: u64, table_mb: usize) -> Self {
        let start = Board::from_sfen("8k/9/9/9/9/9/9/9/9 b - 1").unwrap();
        Self {
            mates: TtSolver::new(table_mb),
            exact: Exact::new(&start, Profile::MidV3, table_mb),
            known: HashMap::new(),
            visits,
            nodes,
            lack: [0; 7],
            asides: vec![],
        }
    }

    /// The judge for a position that lacks other pieces than those in these
    /// tables do. The tables tell positions by the board and what the attacker
    /// holds, as the defender holds the rest. So positions in which the rest
    /// differs must not meet there.
    fn aside(&mut self, b: &Board) -> Option<&mut Judge> {
        /// More kinds of them are seldom asked about at a time.
        const MANY: usize = 12;
        let lack = lack(b);
        if lack == self.lack {
            return None;
        }
        let mut judge = match self.asides.iter().position(|j| j.lack == lack) {
            Some(i) => self.asides.remove(i),
            None => {
                self.asides.truncate(MANY - 1);
                Self {
                    lack,
                    ..Self::new(0, 0, 1)
                }
            }
        };
        (judge.visits, judge.nodes) = (self.visits, self.nodes);
        self.asides.insert(0, judge);
        self.asides.first_mut()
    }

    /// Change the budget for the question whether a position has a mate.
    pub fn allow(&mut self, visits: u64) {
        self.visits = visits;
    }

    /// Does the attacker, to move, mate at any length? None if the budget
    /// runs out. Both answers rest on a checked certificate.
    pub fn wins(&mut self, b: &Board) -> Option<(bool, u64)> {
        if let Some(j) = self.aside(b) {
            return j.wins(b);
        }
        let key = (b.hash, b.board_hash2);
        if let Some(&known) = self.known.get(&key) {
            return Some(known);
        }
        self.mates.configure(true, true, self.visits, None, None);
        let mut limit = Control::new(None, None, Some(self.visits * CERTIFY));
        let r = self.mates.solve_verified(b, &mut limit).ok()?;
        let won = match r.verdict {
            TtVerifiedVerdict::Mate(_) => true,
            TtVerifiedVerdict::NoMate(_) => false,
            TtVerifiedVerdict::Unknown => return None,
        };
        if self.known.len() >= REMEMBER {
            self.known.clear();
        }
        self.known.insert(key, (won, r.raw.visits));
        Some((won, r.raw.visits))
    }

    /// Positions a fresh search for a mate looks at, up to `cap`, and whether
    /// it finds one. Only for scores: what is open counts as no mate.
    pub fn look(&mut self, b: &Board, cap: u64) -> (u64, bool) {
        if let Some(j) = self.aside(b) {
            return j.look(b, cap);
        }
        self.mates.configure(true, true, cap, None, None);
        let mut limit = Control::new(None, None, Some(cap * CERTIFY));
        match self.mates.solve_verified(b, &mut limit) {
            Ok(r) => (
                r.raw.visits,
                matches!(r.verdict, TtVerifiedVerdict::Mate(_)),
            ),
            Err(_) => (cap, false),
        }
    }

    pub fn effort(&mut self, b: &Board, cap: u64) -> u64 {
        self.look(b, cap).0
    }

    /// What becomes of the check that led to `b`, with the defender to move.
    /// Replies that have saved the king before are tried first.
    pub fn answer(&mut self, b: &Board, saviours: &mut Vec<Move>) -> Answer {
        let mut replies = legal_moves(b);
        replies.sort_by_key(|m| {
            let quiet = b.squares[m.to as usize].is_none();
            (!saviours.contains(m), m.drop_kind.is_some(), quiet)
        });
        let (mut open, mut effort) = (false, 0);
        for reply in replies {
            match self.wins(&b.apply(reply)) {
                Some((false, n)) => {
                    if !saviours.contains(&reply) {
                        saviours.push(reply);
                    }
                    effort += n;
                    return Answer::Refuted { reply, effort };
                }
                Some((true, n)) => effort += n,
                None => open = true,
            }
        }
        if open {
            Answer::Open
        } else {
            Answer::Mates
        }
    }

    /// The best line of a diagram with the positions along it, if its length
    /// is known to be the least and between `least` and `most`. The length
    /// `guess` is tried first.
    pub fn solve(
        &mut self,
        d: &Diagram,
        least: u16,
        most: u16,
        guess: u16,
    ) -> Result<(Vec<Move>, Vec<Board>), Fault> {
        let b = d.board().ok_or(Fault::Illegal)?;
        match self.wins(&b) {
            Some((true, _)) => {}
            Some((false, _)) => return Err(Fault::NoMate),
            None => return Err(Fault::Open),
        }
        self.exact.allow(self.nodes, None);
        let plies = match self.exact.minimize(&b, most, guess) {
            (Some(h), true) => h,
            (None, true) => return Err(Fault::Length),
            _ => return Err(Fault::Open),
        };
        if plies < least {
            return Err(Fault::Length);
        }
        let line = self.exact.line(&b, plies, &[], self.nodes);
        let line = line.ok_or(Fault::Surplus)?;
        let at = follow(&b, &line).ok_or(Fault::Surplus)?;
        if at[line.len()].hand_black != [0; 7] {
            return Err(Fault::Surplus);
        }
        Ok((line, at))
    }

    /// A complete work of `least` to `most` plies, or what it fails on.
    pub fn judge(&mut self, d: &Diagram, least: u16, most: u16, guess: u16) -> Result<Work, Fault> {
        let (line, at) = self.solve(d, least, most, guess)?;
        self.beside(d, line, at)
    }

    /// Look at every check beside a line that is known to be a best one.
    pub fn beside(&mut self, d: &Diagram, line: Vec<Move>, at: Vec<Board>) -> Result<Work, Fault> {
        let (mut tries, mut last) = (vec![], vec![]);
        let mut saviours = vec![];
        // The last ones are the cheapest, and as likely to mate.
        for ply in (0..line.len()).step_by(2).rev() {
            for check in checking_moves(&at[ply]) {
                if check == line[ply] {
                    continue;
                }
                match self.answer(&at[ply].apply(check), &mut saviours) {
                    Answer::Mates if ply + 1 == line.len() => last.push(check),
                    Answer::Mates => return Err(Fault::Cook { ply, check, line }),
                    Answer::Open => return Err(Fault::Open),
                    Answer::Refuted { reply, effort } => tries.push(Try {
                        ply,
                        check,
                        reply,
                        effort,
                    }),
                }
            }
        }
        Ok(Work {
            diagram: d.clone(),
            line,
            at,
            tries,
            last,
        })
    }

    /// Other best defences, counted by what the defender plays. What follows
    /// from blocking the same square with another piece is left out, as nobody
    /// minds that there is a choice. None if the budget runs out.
    pub fn equals(&mut self, w: &Work) -> Option<usize> {
        if let Some(j) = self.aside(&w.at[0]) {
            return j.equals(w);
        }
        self.exact.allow(self.nodes, None);
        let all = self.exact.all(&w.at[0], w.plies() as u16)?;
        let line: Vec<String> = w.line.iter().map(|m| m.to_usi()).collect();
        // A drop is told by its square alone.
        let drops = |m: &str| m[1..].starts_with('*');
        let plain = |m: &String| m[drops(m) as usize..].to_string();
        let others: BTreeSet<Vec<String>> = all
            .iter()
            .filter(|other| {
                let mut replies = line.iter().zip(*other).skip(1).step_by(2);
                let first = replies.find(|(a, b)| a != b);
                first.is_some_and(|(a, b)| plain(a) != plain(b))
            })
            .map(|other| other.iter().skip(1).step_by(2).map(plain).collect())
            .collect();
        Some(others.len())
    }

    /// The same work without one of its pieces, if the line stays the same
    /// and the last move has no more rivals.
    fn without(&mut self, w: &Work, square: usize) -> Option<Work> {
        let mut d = w.diagram.clone();
        d.squares[square] = 0;
        let n = w.plies() as u16;
        let x = self.judge(&d, n, n, n).ok()?;
        (x.line == w.line && x.last.len() <= w.last.len()).then_some(x)
    }

    fn movable(w: &Work) -> Vec<usize> {
        let free = |&s: &usize| !matches!(w.diagram.squares[s], 0 | KING);
        (0..81).filter(free).collect()
    }

    pub fn spare(&mut self, w: &Work) -> Vec<usize> {
        let mut squares = Self::movable(w);
        squares.retain(|&s| self.without(w, s).is_some());
        squares
    }

    /// Take off every piece the work can do without.
    pub fn trimmed(&mut self, w: &Work) -> Option<Work> {
        let mut best = None;
        loop {
            let now = best.as_ref().unwrap_or(w);
            let squares = Self::movable(now);
            let Some(x) = squares.into_iter().find_map(|s| self.without(now, s)) else {
                return best;
            };
            best = Some(x);
        }
    }

    pub fn flaws(&mut self, w: &Work) -> Option<Flaws> {
        Some(Flaws {
            last: w.last.len(),
            equal: self.equals(w)?,
            spare: self.spare(w),
            roles: roles(self, w),
        })
    }

    /// Does the check that led to `b` mate without coming back to one of these
    /// positions? None if the budget runs out.
    pub fn mates_without(&mut self, b: &Board, positions: &[Board]) -> Option<bool> {
        if let Some(j) = self.aside(b) {
            return j.mates_without(b, positions);
        }
        let hashes: Vec<u64> = positions.iter().map(|b| b.hash).collect();
        self.mates.configure(true, true, self.visits, None, None);
        let mut open = false;
        for reply in legal_moves(b) {
            let next = b.apply(reply);
            if hashes.contains(&next.hash) {
                return Some(false);
            }
            match self.mates.mates_without(&next, &hashes) {
                Some(false) => return Some(false),
                Some(true) => {}
                None => open = true,
            }
        }
        (!open).then_some(true)
    }

    /// Is there a mate within so many plies, whichever side is to move?
    pub fn within(&mut self, b: &Board, plies: u16) -> Option<bool> {
        if let Some(j) = self.aside(b) {
            return j.within(b, plies);
        }
        self.exact.allow(self.nodes, None);
        self.exact.within(b, plies).ok()
    }

    /// What else could be dropped where the defender has dropped a piece, with
    /// `left` plies to go after it: how many other pieces, and how many of
    /// them hold out as well as it does, leaving the attacker nothing. None if
    /// the budget runs out.
    pub fn other_drops(&mut self, b: &Board, drop: &Move, left: u16) -> Option<(usize, usize)> {
        if let Some(j) = self.aside(b) {
            return j.other_drops(b, drop, left);
        }
        let others = legal_moves(b)
            .into_iter()
            .filter(|m| m.to == drop.to && m.drop_kind.is_some() && m.drop_kind != drop.drop_kind);
        let (mut all, mut equal) = (0, 0);
        for m in others {
            let after = b.apply(m);
            if !self.within(&after, left)? {
                return None;
            }
            self.exact.allow(self.nodes, None);
            all += 1;
            equal += !self.exact.outdone(&after, left)? as usize;
        }
        Some((all, equal))
    }

    /// Other replies to the check that led to `b` that hold out for `left`
    /// plies after them and leave the attacker nothing, counted by what moves
    /// and where. None if one of them holds out longer, or the budget runs out.
    pub fn rivals(&mut self, b: &Board, own: &Move, left: u16) -> Option<usize> {
        if let Some(j) = self.aside(b) {
            return j.rivals(b, own, left);
        }
        let way = |m: &Move| (m.from, m.to);
        let mut ways = BTreeSet::new();
        for m in legal_moves(b) {
            if m == *own {
                continue;
            }
            let after = b.apply(m);
            if !self.within(&after, left)? {
                return None;
            }
            if way(&m) == way(own) || ways.contains(&way(&m)) {
                continue;
            }
            self.exact.allow(self.nodes, None);
            if !self.exact.outdone(&after, left)? {
                ways.insert(way(&m));
            }
        }
        Some(ways.len())
    }

    /// Is the game over, but perhaps for blocks that are taken at once?
    pub fn is_mate(&mut self, b: &Board) -> bool {
        self.within(b, 0) == Some(true)
    }

    /// The shortest mate for the attacker to move, whatever it leaves in
    /// hand. None if there is none within so many plies, or the budget runs
    /// out.
    pub fn shortest(&mut self, b: &Board, most: u16) -> Option<Vec<Move>> {
        if let Some(j) = self.aside(b) {
            return j.shortest(b, most);
        }
        self.exact.allow(self.nodes, None);
        let (Some(plies), true) = self.exact.minimize(b, most, most) else {
            return None;
        };
        if let Some(line) = self.exact.line(b, plies, &[], self.nodes) {
            return Some(line);
        }
        let (mut line, mut b) = (vec![], b.clone());
        for left in (0..plies).rev() {
            let attack = left % 2 == 0;
            let moves = if attack {
                checking_moves(&b)
            } else {
                legal_moves(&b)
            };
            let best = moves.into_iter().find(|&m| {
                let next = b.apply(m);
                let sooner = |j: &mut Self| left > 1 && j.within(&next, left - 2) != Some(false);
                self.within(&next, left) == Some(true) && (attack || !sooner(self))
            })?;
            b = b.apply(best);
            line.push(best);
        }
        Some(line)
    }

    /// Is the given line the only solution?
    pub fn keeps(&mut self, d: &Diagram, line: &[Move], guess: &[(usize, Move)]) -> Keeps {
        match d.board() {
            Some(b) => self.keeps_from(&b, line, guess),
            None => Keeps::Broken,
        }
    }

    /// The same for a position in which pieces may be missing altogether.
    pub fn keeps_from(&mut self, b: &Board, line: &[Move], guess: &[(usize, Move)]) -> Keeps {
        let Some(at) = follow(b, line) else {
            return Keeps::Broken;
        };
        let n = line.len();
        if !self.is_mate(&at[n]) || at[n].hand_black != [0; 7] {
            return Keeps::Broken;
        }
        // What mated before is the likeliest to mate again.
        let mut saviours = vec![];
        for &(ply, check) in guess {
            let (Some(b), Some(&own)) = (at.get(ply), line.get(ply)) else {
                continue;
            };
            if check == own || ply + 1 == n || !checking_moves(b).contains(&check) {
                continue;
            }
            if let Answer::Mates = self.answer(&b.apply(check), &mut saviours) {
                return Keeps::Cook(ply, check);
            }
        }
        for ply in (1..n).step_by(2).rev() {
            match self.within(&at[ply], (n - ply) as u16) {
                Some(true) => {}
                Some(false) => return Keeps::Broken,
                None => return Keeps::Open,
            }
        }
        match self.beside(&Diagram::of(b), line.to_vec(), at) {
            Ok(w) => Keeps::Yes(Box::new(w)),
            Err(Fault::Cook { ply, check, .. }) => Keeps::Cook(ply, check),
            Err(_) => Keeps::Open,
        }
    }
}

/// What a line given beforehand is to a diagram.
pub enum Keeps {
    Yes(Box<Work>),
    /// It cannot be played, or a defence breaks it.
    Broken,
    Cook(usize, Move),
    Open,
}

/// The positions along a line, if every move of it is legal.
pub fn follow(b: &Board, line: &[Move]) -> Option<Vec<Board>> {
    let mut at = vec![b.clone()];
    for (i, m) in line.iter().enumerate() {
        let b = &at[i];
        let moves = if i % 2 == 0 {
            checking_moves(b)
        } else {
            legal_moves(b)
        };
        if !moves.contains(m) {
            return None;
        }
        at.push(at[i].apply(*m));
    }
    Some(at)
}
