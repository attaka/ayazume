//! What spoils a diagram that is not a complete work, and how badly.
use super::{
    diagram::Diagram,
    judge::{follow, Answer, Fault, Flaws, Judge, Try, Work},
};
use rust_tsume::{board::Move, movegen::checking_moves};

/// Another check that mates, by what it does to the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rival {
    /// It mates in a way of its own.
    Cook,
    /// It mates only by coming back to the line, by a detour or by the same
    /// checks in another order.
    Detour,
    /// The same piece could as well go elsewhere, or promote or not, and the
    /// rest of the line stays as it is.
    Loose,
    /// It mates as well in place of the last move.
    Last,
}

impl Rival {
    pub fn name(self) -> &'static str {
        match self {
            Rival::Cook => "余詰",
            Rival::Detour => "迂回・手順前後",
            Rival::Loose => "非限定",
            Rival::Last => "最終手余詰",
        }
    }
}

pub struct Report {
    /// The best line, with the checks that fail and those that also mate on
    /// the last move. It is a complete work only if `is_complete`.
    pub work: Work,
    pub rivals: Vec<(usize, Move, Rival)>,
    /// Checks that the budget left open.
    pub open: Vec<(usize, Move)>,
    /// None if the budget ran out.
    pub flaws: Option<Flaws>,
}

impl Report {
    pub fn is_complete(&self) -> bool {
        self.open.is_empty() && self.rivals.iter().all(|r| r.2 == Rival::Last)
    }
}

/// Could the piece that moves go elsewhere without any change to what
/// follows?
fn is_loose(judge: &mut Judge, w: &Work, ply: usize, check: Move) -> bool {
    let own = w.line[ply];
    if check.from != own.from || check.drop_kind != own.drop_kind {
        return false;
    }
    let mut line = vec![check];
    let mut moved = check.to;
    for m in &w.line[ply + 1..] {
        let mut m = *m;
        if m.to == own.to && line.len() == 1 {
            // Taken where it stands.
            m.to = check.to;
        }
        if line.len() % 2 == 0 && m.from == Some(own.to) && moved == check.to {
            m.from = Some(check.to);
            moved = m.to;
        }
        line.push(m);
    }
    follow(&w.at[ply], &line).is_some_and(|at| judge.is_mate(&at[line.len()]))
}

/// Look at every check beside the best line, whatever becomes of it.
pub fn inspect(judge: &mut Judge, d: &Diagram, most: u16) -> Result<Report, Fault> {
    let (line, at) = judge.solve(d, 1, most, 9)?;
    let n = line.len();
    let mut w = Work {
        diagram: d.clone(),
        line,
        at,
        tries: vec![],
        last: vec![],
    };
    let (mut rivals, mut open, mut saviours) = (vec![], vec![], vec![]);
    for ply in (0..n).step_by(2).rev() {
        for check in checking_moves(&w.at[ply]) {
            if check == w.line[ply] {
                continue;
            }
            let b = w.at[ply].apply(check);
            match judge.answer(&b, &mut saviours) {
                Answer::Refuted { reply, effort } => w.tries.push(Try {
                    ply,
                    check,
                    reply,
                    effort,
                }),
                Answer::Open => open.push((ply, check)),
                Answer::Mates if ply + 1 == n => {
                    w.last.push(check);
                    rivals.push((ply, check, Rival::Last));
                }
                Answer::Mates => {
                    let rival = if is_loose(judge, &w, ply, check) {
                        Rival::Loose
                    } else {
                        match judge.mates_without(&b, &w.at) {
                            Some(true) => Rival::Cook,
                            Some(false) => Rival::Detour,
                            None => {
                                open.push((ply, check));
                                continue;
                            }
                        }
                    };
                    rivals.push((ply, check, rival));
                }
            }
        }
    }
    rivals.sort_by_key(|r| r.0);
    open.sort_by_key(|o| o.0);
    w.tries.sort_by_key(|t| t.ply);
    let flaws = judge.flaws(&w);
    Ok(Report {
        work: w,
        rivals,
        open,
        flaws,
    })
}
