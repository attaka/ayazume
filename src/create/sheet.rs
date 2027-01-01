//! A work written out for people: the solution, what else the defender can
//! do, which wrong checks are hard to see through, and all of it as a KIF
//! file that shogi programs open.
use super::{
    diagram::{base, kind, theirs, Diagram},
    judge::{Judge, Try, Work},
    motif::Charm,
    notation::{japanese, line, name, square, DIGITS, RANKS},
    score::mover,
};
use rust_tsume::{
    board::{file_of, rank_of, Board, Move, Square},
    movegen::legal_moves,
    piece::{Color, PieceKind},
};
use std::{collections::HashSet, fmt::Write};

/// Another defence, and the mate after it.
pub struct Variation {
    pub ply: usize,
    /// The defence first.
    pub line: Vec<Move>,
    /// Pieces the attacker has left.
    pub left: usize,
}

/// A check that fails, with up to three replies that save the king.
pub struct Temptation {
    pub ply: usize,
    pub check: Move,
    pub replies: Vec<Move>,
    /// Is every other reply known to be mated?
    pub sure: bool,
    pub effort: u64,
}

pub struct Sheet {
    pub variations: Vec<Variation>,
    pub temptations: Vec<Temptation>,
}

impl Temptation {
    fn new(judge: &mut Judge, b: &Board, t: &Try) -> Self {
        let after = b.apply(t.check);
        let (mut replies, mut sure) = (vec![], true);
        for reply in legal_moves(&after) {
            match judge.wins(&after.apply(reply)) {
                Some((mates, _)) if mates => {}
                Some(_) => replies.push(reply),
                None => sure = false,
            }
            if replies.len() == SHOWN {
                sure = false;
                break;
            }
        }
        Self {
            ply: t.ply,
            check: t.check,
            replies,
            sure,
            effort: t.effort,
        }
    }
}

/// Variations shown per move, and replies to a wrong check.
const SHOWN: usize = 3;
/// Wrong checks per move to choose from, the hardest to refute.
const WEIGHED: usize = 8;

impl Sheet {
    pub fn new(judge: &mut Judge, w: &Work) -> Self {
        let (mut variations, mut temptations) = (vec![], vec![]);
        let n = w.plies();
        for ply in (1..n).step_by(2) {
            let b = &w.at[ply];
            let mut here = vec![];
            for reply in legal_moves(b).into_iter().filter(|m| *m != w.line[ply]) {
                // A longer one is a block that the rules for counting skip.
                let Some(rest) = judge.shortest(&b.apply(reply), (n - ply - 1) as u16) else {
                    continue;
                };
                let end = rest.iter().fold(b.apply(reply), |b, &m| b.apply(m));
                let mut line = vec![reply];
                line.extend(rest);
                here.push(Variation {
                    ply,
                    line,
                    left: end.hand_black.iter().map(|&n| n as usize).sum(),
                });
            }
            here.sort_by_key(|v| {
                let king = v.line[0].from == b.king_sq(Color::White);
                (
                    std::cmp::Reverse(v.line.len()),
                    !king,
                    v.line[0].drop_kind.is_some(),
                )
            });
            here.truncate(SHOWN);
            variations.append(&mut here);
        }
        // A wrong last move is plain to see.
        for ply in (0..n.saturating_sub(1)).step_by(2) {
            let mut tries: Vec<_> = w.tries.iter().filter(|t| t.ply == ply).collect();
            // Where promoting fails as well, it stands for both.
            let promoted: HashSet<_> = tries
                .iter()
                .filter(|t| t.check.promote)
                .map(|t| (t.check.from, t.check.to))
                .collect();
            tries.retain(|t| t.check.promote || !promoted.contains(&(t.check.from, t.check.to)));
            tries.sort_by_key(|t| std::cmp::Reverse(t.effort));
            let mut here: Vec<_> = tries
                .into_iter()
                .take(WEIGHED)
                .map(|t| Temptation::new(judge, &w.at[ply], t))
                .collect();
            // One that only a reply or two refute is easy to fall for.
            here.sort_by_key(|t| (t.replies.len(), std::cmp::Reverse(t.effort)));
            let close = here.iter().filter(|t| t.replies.len() < SHOWN).count();
            here.truncate(close.clamp(1, 2));
            temptations.append(&mut here);
        }
        Self {
            variations,
            temptations,
        }
    }

    /// The comments of the KIF file, which also serve as the text to send.
    pub fn text(&self, w: &Work, charm: &Charm) -> String {
        let before = |ply: usize| ply.checked_sub(1).map(|i| w.line[i].to);
        let mut out = format!(
            "作意 {} まで{}手詰\n",
            line(&w.at[0], &w.line, None),
            w.plies()
        );
        let mut points: Vec<&str> = vec![];
        for m in &charm.motifs {
            if !points.contains(&m.kind.name()) {
                points.push(m.kind.name());
            }
        }
        if !points.is_empty() {
            let _ = writeln!(out, "手筋 {}", points.join("、"));
        }
        for v in &self.variations {
            let shown = line(&w.at[v.ply], &v.line, before(v.ply));
            let left = if v.left > 0 { "、駒余り" } else { "" };
            let _ = writeln!(
                out,
                "変化 {}手目 {shown} まで{}手{left}",
                v.ply + 1,
                v.ply + v.line.len()
            );
        }
        for t in &self.temptations {
            let b = &w.at[t.ply];
            let after = b.apply(t.check);
            let replies: Vec<String> = t
                .replies
                .iter()
                .map(|m| format!("△{}", japanese(&after, m, Some(t.check.to))))
                .collect();
            let only = match replies.len() {
                1 if t.sure => "で逃れ(ほかの応手なら詰む)",
                2 if t.sure => "で逃れ",
                _ => "などで逃れ",
            };
            let _ = writeln!(
                out,
                "紛れ {}手目 ▲{} は {}{only}",
                t.ply + 1,
                japanese(b, &t.check, before(t.ply)),
                replies.join("、")
            );
        }
        out
    }

    pub fn kif(&self, w: &Work, charm: &Charm) -> String {
        let mut out = board(&w.diagram);
        for l in self.text(w, charm).lines() {
            let _ = writeln!(out, "*{l}");
        }
        for (ply, m) in w.line.iter().enumerate() {
            let before = ply.checked_sub(1).map(|i| w.line[i].to);
            numbered(&mut out, ply, &w.at[ply], m, before);
        }
        let _ = writeln!(out, "{:4} 詰み", w.plies() + 1);
        // The last ones first, as the format asks for.
        for v in self.variations.iter().rev() {
            let _ = writeln!(out, "\n変化：{}手", v.ply + 1);
            let (mut b, mut before) = (w.at[v.ply].clone(), Some(w.line[v.ply - 1].to));
            for (i, m) in v.line.iter().enumerate() {
                numbered(&mut out, v.ply + i, &b, m, before);
                before = Some(m.to);
                b = b.apply(*m);
            }
            let _ = writeln!(out, "{:4} 詰み", v.ply + v.line.len() + 1);
        }
        out
    }
}

fn numbered(out: &mut String, ply: usize, b: &Board, m: &Move, before: Option<Square>) {
    let place = if before == Some(m.to) {
        "同　".into()
    } else {
        square(m.to)
    };
    let from = m.from.map_or("打".into(), |s| {
        let plus = if m.promote { "成" } else { "" };
        format!("{plus}({}{})", 9 - file_of(s), rank_of(s) + 1)
    });
    let piece = name(mover(b, m));
    let _ = writeln!(out, "{:4} {place}{piece}{from}", ply + 1);
}

/// What a side holds, as KIF files put it.
fn held(hand: &[usize; 7]) -> String {
    const COUNT: [&str; 10] = ["", "二", "三", "四", "五", "六", "七", "八", "九", "十"];
    let kinds = [
        PieceKind::Rook,
        PieceKind::Bishop,
        PieceKind::Gold,
        PieceKind::Silver,
        PieceKind::Knight,
        PieceKind::Lance,
        PieceKind::Pawn,
    ];
    let mut out = vec![];
    for k in kinds {
        let n = hand[k.index()];
        if n > 0 {
            let tens = if n > 10 { "十" } else { "" };
            let rest = if n > 10 {
                ["一", "二", "三", "四", "五", "六", "七", "八"][n - 11]
            } else {
                COUNT[n - 1]
            };
            out.push(format!("{}{tens}{rest}", name(k)));
        }
    }
    if out.is_empty() {
        "なし".into()
    } else {
        out.join("　")
    }
}

/// The diagram in the header of a KIF file.
pub fn board(d: &Diagram) -> String {
    let ours = d.hand.map(|n| n as usize);
    let mut rest = rust_tsume::board::STANDARD_PIECE_TOTALS.map(|n| n as usize);
    for c in d.squares.iter().filter(|&&c| c != 0 && base(c) < 7) {
        rest[base(*c)] -= 1;
    }
    for (r, n) in rest.iter_mut().zip(&ours) {
        *r -= n;
    }
    let mut out = format!("後手の持駒：{}\n", held(&rest));
    let files: Vec<String> = DIGITS.iter().rev().map(|c| c.to_string()).collect();
    let _ = writeln!(out, "  {}", files.join(" "));
    out.push_str("+---------------------------+\n");
    for (rank, row) in d.squares.chunks(9).enumerate() {
        out.push('|');
        for &c in row {
            if c == 0 {
                out.push_str(" ・");
                continue;
            }
            out.push(if theirs(c) { 'v' } else { ' ' });
            // One letter for each piece.
            out.push_str(match super::diagram::KINDS[kind(c)] {
                PieceKind::PromotedLance => "杏",
                PieceKind::PromotedKnight => "圭",
                PieceKind::PromotedSilver => "全",
                k => name(k),
            });
        }
        let _ = writeln!(out, "|{}", RANKS[rank]);
    }
    out.push_str("+---------------------------+\n");
    let _ = writeln!(out, "先手の持駒：{}", held(&ours));
    out.push_str("先手：攻方\n後手：玉方\n手数----指手---------消費時間--\n");
    out
}
