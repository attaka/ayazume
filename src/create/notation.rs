//! Moves the way problem magazines and KIF files write them.
use super::score::mover;
use rust_tsume::{
    board::{file_of, rank_of, Board, Move, Square},
    movegen::legal_moves,
    piece::{Color, PieceKind},
};

pub const DIGITS: [char; 9] = ['１', '２', '３', '４', '５', '６', '７', '８', '９'];
pub const RANKS: [char; 9] = ['一', '二', '三', '四', '五', '六', '七', '八', '九'];

pub fn name(k: PieceKind) -> &'static str {
    match k {
        PieceKind::Pawn => "歩",
        PieceKind::Lance => "香",
        PieceKind::Knight => "桂",
        PieceKind::Silver => "銀",
        PieceKind::Gold => "金",
        PieceKind::Bishop => "角",
        PieceKind::Rook => "飛",
        PieceKind::King => "玉",
        PieceKind::Tokin => "と",
        PieceKind::PromotedLance => "成香",
        PieceKind::PromotedKnight => "成桂",
        PieceKind::PromotedSilver => "成銀",
        PieceKind::Horse => "馬",
        PieceKind::Dragon => "龍",
    }
}

pub fn square(s: Square) -> String {
    format!(
        "{}{}",
        DIGITS[8 - file_of(s) as usize],
        RANKS[rank_of(s) as usize]
    )
}

fn promotes(k: PieceKind) -> bool {
    !k.is_promoted() && !matches!(k, PieceKind::Gold | PieceKind::King)
}

/// Ranks a piece goes forward, for the side to move.
fn forward(b: &Board, from: Square, to: Square) -> i32 {
    let up = rank_of(from) - rank_of(to);
    if b.turn == Color::Black {
        up
    } else {
        -up
    }
}

/// Which of several pieces of a kind moves: where it stands or how it goes.
fn which(b: &Board, m: &Move, from: Square, rivals: &[Square]) -> String {
    let way = |s: Square| match forward(b, s, m.to).signum() {
        1 => "上",
        0 => "寄",
        _ => "引",
    };
    let own = way(from);
    let same: Vec<Square> = rivals.iter().copied().filter(|&s| way(s) == own).collect();
    if same.is_empty() {
        return own.into();
    }
    let kind = mover(b, m);
    let ahead = file_of(from) == file_of(m.to) && forward(b, from, m.to) == 1;
    if ahead && !matches!(kind, PieceKind::Horse | PieceKind::Dragon) {
        return "直".into();
    }
    let right = |s: Square| {
        if b.turn == Color::Black {
            file_of(s)
        } else {
            -file_of(s)
        }
    };
    let side = |all: &[Square]| {
        if all.iter().all(|&s| right(s) < right(from)) {
            Some("右")
        } else if all.iter().all(|&s| right(s) > right(from)) {
            Some("左")
        } else {
            None
        }
    };
    match (side(rivals), side(&same)) {
        (Some(s), _) => s.into(),
        (None, Some(s)) => format!("{s}{own}"),
        _ => own.into(),
    }
}

/// A move in Japanese, without the mark of the side: 同 for the square of the
/// move before, 不成 where a promotion is declined, 打 and the like only
/// where the move would be unclear without.
pub fn japanese(b: &Board, m: &Move, before: Option<Square>) -> String {
    let kind = mover(b, m);
    let place = if before == Some(m.to) {
        "同".into()
    } else {
        square(m.to)
    };
    // Other pieces of the kind on the board that can come here.
    let mut rivals: Vec<Square> = legal_moves(b)
        .iter()
        .filter(|x| x.to == m.to && x.from.is_some() && x.from != m.from)
        .filter(|x| mover(b, x) == kind)
        .filter_map(|x| x.from)
        .collect();
    rivals.sort();
    rivals.dedup();
    let detail = match m.from {
        None if rivals.is_empty() => String::new(),
        None => "打".into(),
        Some(_) if rivals.is_empty() => String::new(),
        Some(s) => which(b, m, s, &rivals),
    };
    let zone = |s: Square| {
        if b.turn == Color::Black {
            rank_of(s) < 3
        } else {
            rank_of(s) > 5
        }
    };
    let promotion = match m.from {
        Some(s) if promotes(kind) && (zone(s) || zone(m.to)) => {
            if m.promote {
                "成"
            } else {
                "不成"
            }
        }
        _ => "",
    };
    format!("{place}{}{detail}{promotion}", name(kind))
}

/// A line in Japanese with the marks of both sides.
pub fn line(start: &Board, moves: &[Move], before: Option<Square>) -> String {
    let (mut b, mut before) = (start.clone(), before);
    let mut out = vec![];
    for m in moves {
        let mark = if b.turn == Color::Black { "▲" } else { "△" };
        out.push(format!("{mark}{}", japanese(&b, m, before)));
        before = Some(m.to);
        b = b.apply(*m);
    }
    out.join(" ")
}
