use super::{legal_moves, Board, Seed};
use crate::{checking_moves, PieceKind};
use std::collections::BTreeSet;

// Compare every changed check up to transposition. Even a subset of
// evasions does not establish that the continuation wins against them.
fn change(seed: &Seed, i: usize) -> Option<Vec<String>> {
    let m = seed.moves[i];
    let kind = seed.boards[i].squares[m.from? as usize]?.kind;
    let silver = kind == PieceKind::Silver;
    let promotable = matches!(
        kind,
        PieceKind::Pawn
            | PieceKind::Lance
            | PieceKind::Knight
            | PieceKind::Silver
            | PieceKind::Bishop
            | PieceKind::Rook
    );
    if !promotable || (m.promote && !silver) {
        return None;
    }
    let mut board = seed.boards[i].clone();
    let mut line = seed.prefix.clone();
    let mut square = m.to;
    for (j, word) in line
        .iter_mut()
        .enumerate()
        .skip(i)
        .take(if silver { 2 } else { 5 })
    {
        let mut mv = seed.moves[j];
        if j == i {
            mv.promote = !mv.promote;
        } else if j % 2 == 0 && mv.from == Some(square) {
            mv.promote = false;
            square = mv.to;
        }
        if j % 2 == 0 && !checking_moves(&board).contains(&mv) {
            return None;
        }
        board = board.try_apply(mv)?;
        *word = mv.to_usi();
        let old = &seed.boards[j + 1];
        if board == *old {
            return Some(line);
        }
        if j % 2 == 0 {
            let replies = legal_moves(&board);
            let before = legal_moves(old);
            if i + 1 == seed.moves.len() && !silver && replies.is_empty() && before.is_empty() {
                return Some(line);
            }
            if replies.iter().any(|r| !before.contains(r)) {
                return None;
            }
        }
    }
    None
}

// Defender promotion toggles that rejoin the original line after a capture.
// Only promote a move that was not promoted in the input; the opposite
// direction is never preferred by the presentation order.
fn change_defense(seed: &Seed, i: usize) -> Option<Vec<String>> {
    let m = seed.moves[i];
    if m.promote {
        return None;
    }
    let kind = seed.boards[i].squares[m.from? as usize]?.kind;
    if !matches!(
        kind,
        PieceKind::Pawn
            | PieceKind::Lance
            | PieceKind::Knight
            | PieceKind::Silver
            | PieceKind::Bishop
            | PieceKind::Rook
    ) {
        return None;
    }
    let mut board = seed.boards[i].clone();
    let mut line = seed.prefix.clone();
    let mut square = m.to;
    for (j, word) in line.iter_mut().enumerate().skip(i).take(5) {
        let mut mv = seed.moves[j];
        if j == i {
            mv.promote = true;
        } else if j % 2 == 1 && mv.from == Some(square) {
            mv.promote = false;
            square = mv.to;
        }
        if j % 2 == 0 {
            if !checking_moves(&board).contains(&mv) {
                return None;
            }
        } else if !legal_moves(&board).contains(&mv) {
            return None;
        }
        board = board.try_apply(mv)?;
        *word = mv.to_usi();
        let old = &seed.boards[j + 1];
        if board == *old {
            return Some(line);
        }
        if j % 2 == 0 {
            let replies = legal_moves(&board);
            let before = legal_moves(old);
            if replies.iter().any(|r| !before.contains(r)) {
                return None;
            }
        }
    }
    None
}

pub(super) fn defender_promotion_seeds(
    root: &Board,
    seq: &str,
) -> Result<BTreeSet<Vec<String>>, String> {
    let seed = Seed::replay(root, seq)?;
    let mut result = BTreeSet::new();
    if seed.set.lines.is_empty() {
        return Ok(result);
    }
    let mut stack = vec![(seed, 1usize)];
    while let Some((s, start)) = stack.pop() {
        for i in (start..s.moves.len()).step_by(2) {
            let Some(line) = change_defense(&s, i) else {
                continue;
            };
            if result.contains(&line) {
                continue;
            }
            let Ok(next) = Seed::replay(root, &line.join(" ")) else {
                continue;
            };
            if next.set.lines.is_empty() {
                continue;
            }
            result.insert(line);
            if result.len() == 16 {
                return Ok(result);
            }
            stack.push((next, i + 2));
        }
    }
    Ok(result)
}

/// Distinct replayed attack seeds, never defence variations of the input.
/// Try early major-piece promotions and immediately recaptured silvers.
/// Limit combinatorial growth. No claim of exhaustive attack search.
pub fn promotion_seeds(root: &Board, seq: &str) -> Result<BTreeSet<Vec<String>>, String> {
    let seed = Seed::replay(root, seq)?;
    let mut result = BTreeSet::new();
    if seed.set.lines.is_empty() {
        return Ok(result);
    }
    let mut stack = vec![(seed, 0)];
    while let Some((s, start)) = stack.pop() {
        for i in (start..s.moves.len()).step_by(2) {
            let Some(line) = change(&s, i) else { continue };
            if result.contains(&line) {
                continue;
            }
            let Ok(next) = Seed::replay(root, &line.join(" ")) else {
                continue;
            };
            if next.set.lines.is_empty() {
                continue;
            }
            result.insert(line);
            if result.len() == 16 {
                return Ok(result);
            }
            stack.push((next, i + 2));
        }
    }
    Ok(result)
}
