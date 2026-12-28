//! Compare every legal reply to a fixed check. Exact lengths include the prefix.
use super::*;
use rust_tsume::{
    board::{file_of, rank_of, Square},
    movegen::{is_uchifuzume, piece_attacks_square},
};
use std::fmt::Write;

fn square(s: Square) -> String {
    format!(
        "{}{}",
        9 - file_of(s),
        "一二三四五六七八九"
            .chars()
            .nth(rank_of(s) as usize)
            .unwrap()
    )
}
fn name(k: PieceKind) -> &'static str {
    use PieceKind::*;
    match k {
        Pawn => "歩",
        Lance => "香",
        Knight => "桂",
        Silver => "銀",
        Gold => "金",
        Bishop => "角",
        Rook => "飛",
        King => "玉",
        Tokin => "と",
        PromotedLance => "成香",
        PromotedKnight => "成桂",
        PromotedSilver => "成銀",
        Horse => "馬",
        Dragon => "龍",
    }
}
fn notation(b: &Board, m: Move) -> String {
    let k = m
        .drop_kind
        .unwrap_or_else(|| b.squares[m.from.unwrap() as usize].unwrap().kind);
    format!(
        "{}{}{}{}",
        if b.turn == Color::Black { "▲" } else { "△" },
        square(m.to),
        name(k),
        if m.promote {
            "成"
        } else if m.from.is_none() {
            "打"
        } else {
            ""
        }
    )
}

// Look for a direct drop followed by a legal checking pawn drop. Compare
// the same pair after an interposed piece is taken by a non-pawn: neither
// the pawn file restriction nor pawn availability changes against the pawn drop.
fn pawn_trap(b: &Board, block: Move, replies: &[Move]) -> Option<String> {
    block.drop_kind?;
    let after = b.apply(block);
    for take in checking_moves(&after)
        .into_iter()
        .filter(|m| m.to == block.to && m.from.is_some())
    {
        let drawn = after.apply(take);
        let piece = drawn.squares[block.to as usize]?;
        if piece.kind == PieceKind::Pawn {
            continue;
        }
        for d in legal_moves(&drawn)
            .into_iter()
            .filter(|m| m.drop_kind.is_some() && replies.contains(m))
        {
            let direct = b.apply(d);
            let indirect = drawn.apply(d);
            for p in checking_moves(&direct)
                .into_iter()
                .filter(|m| m.drop_kind == Some(PieceKind::Pawn))
            {
                if indirect.squares[p.to as usize].is_some()
                    || in_check(&indirect.apply(p), indirect.turn)
                    || !is_uchifuzume(&indirect, p)
                {
                    continue;
                }
                let escape = legal_moves(&direct.apply(p));
                if escape.len() != 1
                    || escape[0].from != b.king_sq(b.turn)
                    || !piece_attacks_square(&indirect, block.to, piece, escape[0].to)
                {
                    continue;
                }
                return Some(format!("すぐ{}なら{}に{}と逃げられるため、歩を打てます。{}に{}と取らせてから{}なら、{}の{}が{}にも利きます。今度は{}に合法応手がなく、打歩詰で禁手です。",
                    notation(b,d),notation(&direct,p),notation(&direct.apply(p),escape[0]),notation(b,block),notation(&after,take),notation(&drawn,d),square(block.to),name(piece.kind),square(escape[0].to),notation(&indirect,p)));
            }
        }
    }
    None
}

pub fn explain(
    root: &Board,
    prefix: &str,
    selected: &str,
    max: u16,
    nodes: u64,
) -> Result<String, String> {
    if !(1..=127).contains(&max) {
        return Err("max must be in 1..=127".into());
    }
    let search = || Search::new(root, Profile::TailV1, Generator::Staged, nodes);
    let mut replay = search();
    let (b, path) = replay.play_prefix(root, prefix, max)?;
    if b.turn == root.turn || path.len() + 2 > max as usize {
        return Err("王手までの手順と、応手後の王手まで含む --max を指定してください".into());
    }
    let mut replies = legal_moves(&b);
    replies.sort_by_cached_key(Move::to_usi);
    let chosen = *replies
        .iter()
        .find(|m| m.to_usi() == selected)
        .ok_or("指定された手は合法応手ではありません")?;
    let mut out = format!(
        "{}手目の{}を含む合法応手は{}通り。初手から数えて{}手まで比較します（TailV1）。\n",
        path.len() + 1,
        notation(&b, chosen),
        replies.len(),
        max
    );
    let mut bound = None;
    let mut others = Some(0);
    for &m in &replies {
        let child = b.apply(m);
        if replay.path.contains(&child) {
            writeln!(
                out,
                "{} ({}) 反復のため比較対象外",
                notation(&b, m),
                m.to_usi()
            )
            .unwrap();
            others = None;
            continue;
        }
        let (answer, _, _) =
            search()
                .with_cache(true)
                .after(root, &format!("{prefix} {}", m.to_usi()), max)?;
        let (distance, reason) = match &answer {
            Outcome::Found(s) => {
                let mut pos = child;
                let mut example = String::new();
                for token in &s.lines[0].moves[path.len() + 1..] {
                    let mv = Move::from_usi(token).unwrap();
                    example.push_str(&notation(&pos, mv));
                    pos = pos.apply(mv);
                }
                (Some(s.length), format!("{}手詰の一例　{example}", s.length))
            }
            Outcome::Beyond(_) => (None, format!("{max}手以内には詰まない")),
            Outcome::Interrupted {
                exact_length: Some(n),
            } => (Some(*n), format!("{n}手詰（手順列挙は未完）")),
            Outcome::Interrupted { exact_length: None } => (None, "未確定（探索予算切れ）".into()),
        };
        if m == chosen {
            bound = if matches!(answer, Outcome::Beyond(_)) {
                Some(max + 1)
            } else {
                distance
            };
        } else {
            others = others.zip(distance).map(|(a, b)| a.max(b));
        }
        writeln!(out, "{} ({})　{reason}", notation(&b, m), m.to_usi()).unwrap();
    }
    if replies.len() == 1 {
        out.push_str("唯一の合法応手です。\n");
    } else if let (Some(n), Some(k)) = (bound, others) {
        let verdict = match n.cmp(&k) {
            std::cmp::Ordering::Greater => format!(
                "ほかの応手はすべて{k}手以内に詰みます。{}手以内の詰みを防ぐ唯一の応手は{}です。",
                k,
                notation(&b, chosen)
            ),
            std::cmp::Ordering::Equal => format!("同じ{n}手まで抵抗する別の応手があります。"),
            std::cmp::Ordering::Less => format!("別の応手なら{k}手まで抵抗できます。"),
        };
        writeln!(out, "{verdict}").unwrap();
    } else {
        out.push_str("この探索では最長の応手が一つかどうかは未確定です。\n");
    }
    if let Some(note) = pawn_trap(&b, chosen, &replies) {
        writeln!(out, "{note}").unwrap();
    }
    if let Some(note) = gift(&b, chosen, &replies) {
        writeln!(out, "{note}").unwrap();
    }
    Ok(out)
}

// Hold the recapture fixed and vary just the piece interposed. Verify
// the immediate drop against *every* reply, not merely the sample PV.
fn gift(b: &Board, selected: Move, replies: &[Move]) -> Option<String> {
    let kind = selected.drop_kind?;
    let after = b.apply(selected);
    for take in checking_moves(&after)
        .into_iter()
        .filter(|m| m.to == selected.to && m.from.is_some())
    {
        let check = after.apply(take);
        let answers = legal_moves(&check);
        if answers.is_empty()
            || answers
                .iter()
                .any(|&m| !mating_drops(&check.apply(m), kind).is_empty())
        {
            continue;
        }
        let mut examples = vec![];
        for &other in replies
            .iter()
            .filter(|m| m.to == selected.to && **m != selected && m.drop_kind.is_some())
        {
            let alt = b.apply(other);
            if !checking_moves(&alt).contains(&take) {
                continue;
            }
            let q = alt.apply(take);
            let ds = legal_moves(&q);
            let mut drops = ds
                .iter()
                .map(|&m| mating_drops(&q.apply(m), other.drop_kind.unwrap()));
            let Some(mut common) = drops.next() else {
                continue;
            };
            for list in drops {
                common.retain(|m| list.contains(m));
            }
            if let Some(&mv) = common.first() {
                examples.push(format!(
                    "{}なら{}",
                    notation(b, other),
                    notation(&q.apply(ds[0]), mv)
                ));
            }
        }
        if !examples.is_empty() {
            return Some(format!("{}と取らせると、{}で、どの応手にも取った駒を打って詰みます。{}なら、同じ取り方の後の{}通りの応手のいずれにも、{}を打つ一手詰はありません。",notation(&after,take),examples.join("、"),notation(b,selected),answers.len(),name(kind)));
        }
    }
    None
}

fn mating_drops(b: &Board, kind: PieceKind) -> Vec<Move> {
    checking_moves(b)
        .into_iter()
        .filter(|m| m.drop_kind == Some(kind) && rust_tsume::movegen::is_mated(&b.apply(*m)))
        .collect()
}
