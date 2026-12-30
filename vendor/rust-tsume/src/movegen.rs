use crate::board::{file_of, make_sq, rank_of, Board, Move, Square};
use crate::piece::{Color, HandKind, Piece, PieceKind};

const STEP_PAWN_B: &[(i32, i32)] = &[(0, -1)];
const STEP_PAWN_W: &[(i32, i32)] = &[(0, 1)];
const STEP_KNIGHT_B: &[(i32, i32)] = &[(-1, -2), (1, -2)];
const STEP_KNIGHT_W: &[(i32, i32)] = &[(-1, 2), (1, 2)];
const STEP_SILVER_B: &[(i32, i32)] = &[(0, -1), (-1, -1), (1, -1), (-1, 1), (1, 1)];
const STEP_SILVER_W: &[(i32, i32)] = &[(0, 1), (-1, 1), (1, 1), (-1, -1), (1, -1)];
const STEP_GOLD_B: &[(i32, i32)] = &[(0, -1), (-1, -1), (1, -1), (-1, 0), (1, 0), (0, 1)];
const STEP_GOLD_W: &[(i32, i32)] = &[(0, 1), (-1, 1), (1, 1), (-1, 0), (1, 0), (0, -1)];
const STEP_KING: &[(i32, i32)] = &[
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];
const STEP_HORSE: &[(i32, i32)] = &[(-1, 0), (1, 0), (0, -1), (0, 1)];
const STEP_DRAGON: &[(i32, i32)] = &[(-1, -1), (1, -1), (-1, 1), (1, 1)];

const SLIDE_LANCE_B: &[(i32, i32)] = &[(0, -1)];
const SLIDE_LANCE_W: &[(i32, i32)] = &[(0, 1)];
const SLIDE_BISHOP: &[(i32, i32)] = &[(-1, -1), (1, -1), (-1, 1), (1, 1)];
const SLIDE_ROOK: &[(i32, i32)] = &[(-1, 0), (1, 0), (0, -1), (0, 1)];

#[inline]
fn step_offsets(kind: PieceKind, color: Color) -> &'static [(i32, i32)] {
    let black = color == Color::Black;
    match kind {
        PieceKind::Pawn => {
            if black {
                STEP_PAWN_B
            } else {
                STEP_PAWN_W
            }
        }
        PieceKind::Knight => {
            if black {
                STEP_KNIGHT_B
            } else {
                STEP_KNIGHT_W
            }
        }
        PieceKind::Silver => {
            if black {
                STEP_SILVER_B
            } else {
                STEP_SILVER_W
            }
        }
        k if k.is_gold_like() => {
            if black {
                STEP_GOLD_B
            } else {
                STEP_GOLD_W
            }
        }
        PieceKind::King => STEP_KING,
        PieceKind::Horse => STEP_HORSE,
        PieceKind::Dragon => STEP_DRAGON,
        _ => &[],
    }
}

#[inline]
fn slide_dirs(kind: PieceKind, color: Color) -> &'static [(i32, i32)] {
    match kind {
        PieceKind::Lance => {
            if color == Color::Black {
                SLIDE_LANCE_B
            } else {
                SLIDE_LANCE_W
            }
        }
        PieceKind::Bishop | PieceKind::Horse => SLIDE_BISHOP,
        PieceKind::Rook | PieceKind::Dragon => SLIDE_ROOK,
        _ => &[],
    }
}

#[inline]
fn for_each_piece_dest(board: &Board, sq: Square, piece: Piece, mut f: impl FnMut(Square)) {
    let (f0, r0) = (file_of(sq), rank_of(sq));
    for &(df, dr) in step_offsets(piece.kind, piece.color) {
        if let Some(to) = make_sq(f0 + df, r0 + dr) {
            if !board.squares[to as usize].is_some_and(|p| p.color == piece.color) {
                f(to);
            }
        }
    }
    for &(df, dr) in slide_dirs(piece.kind, piece.color) {
        let (mut cf, mut cr) = (f0, r0);
        loop {
            cf += df;
            cr += dr;
            let Some(to) = make_sq(cf, cr) else { break };
            match board.squares[to as usize] {
                None => f(to),
                Some(p) => {
                    if p.color != piece.color {
                        f(to);
                    }
                    break;
                }
            }
        }
    }
}

/// All squares a piece on `sq` attacks / can move to, ignoring promotion,
/// own-king safety, and the prohibition on capturing a king is NOT applied
/// here (attack detection needs to include the king square).
pub fn piece_destinations(board: &Board, sq: Square, piece: Piece) -> Vec<Square> {
    let mut out = Vec::new();
    for_each_piece_dest(board, sq, piece, |to| out.push(to));
    out
}

/// Reference implementation (allocates); kept for equivalence tests.
pub fn is_attacked_bruteforce(board: &Board, target: Square, by: Color) -> bool {
    for sq in 0..81u8 {
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && piece_destinations(board, sq, p).contains(&target) {
                return true;
            }
        }
    }
    false
}

fn is_step_attack(kind: PieceKind, color: Color, df: i32, dr: i32) -> bool {
    let f = color.forward();
    match kind {
        PieceKind::Pawn => df == 0 && dr == f,
        PieceKind::Knight => dr == 2 * f && df.abs() == 1,
        PieceKind::Silver => (dr == f && df.abs() <= 1) || (dr == -f && df.abs() == 1),
        k if k.is_gold_like() => {
            (dr == f && df.abs() <= 1) || (dr == 0 && df.abs() == 1) || (dr == -f && df == 0)
        }
        PieceKind::King => df.abs().max(dr.abs()) == 1,
        PieceKind::Horse => (dr == 0 && df.abs() == 1) || (df == 0 && dr.abs() == 1),
        PieceKind::Dragon => df.abs() == 1 && dr.abs() == 1,
        _ => false,
    }
}

/// Does the piece on `from` attack `target`? Allocation-free.
pub fn piece_attacks_square(board: &Board, from: Square, piece: Piece, target: Square) -> bool {
    if from == target {
        return false;
    }
    let t = bb_tables();
    if t.step_attack[piece.kind as usize][piece.color as usize][from as usize] & bb_bit(target) != 0
    {
        return true;
    }
    let df = file_of(target) - file_of(from);
    let dr = rank_of(target) - rank_of(from);
    let occ_all = board.occ(Color::Black) | board.occ(Color::White);
    let clear = t.between[from as usize][target as usize] & occ_all == 0;
    match piece.kind {
        PieceKind::Lance => df == 0 && dr.signum() == piece.color.forward() && clear,
        PieceKind::Bishop | PieceKind::Horse => df.abs() == dr.abs() && clear,
        PieceKind::Rook | PieceKind::Dragon => (df == 0 || dr == 0) && clear,
        _ => false,
    }
}

/// Core of the fast attack queries (ported from PR #35): walk
/// outward from `target` instead of testing every `by` piece.
/// Step attackers can only sit on the 8 neighbouring squares or the
/// 4 knight squares; sliding attackers are the first occupied square
/// on one of the 8 rays. Semantically identical to testing
/// `piece_attacks_square` for every `by` piece (the differential
/// tests against `is_attacked_bruteforce` pin this down). When `out`
/// is given, collects every attacker; otherwise stops at the first.
fn attackers_impl(
    board: &Board,
    target: Square,
    by: Color,
    mut out: Option<&mut Vec<Square>>,
) -> bool {
    let (tf, tr) = (file_of(target), rank_of(target));
    let mut found = false;
    // Step attackers: (df, dr) is the attacker -> target direction.
    const STEP_DIRS: [(i32, i32); 12] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (-1, -2),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    for (df, dr) in STEP_DIRS {
        let Some(sq) = make_sq(tf - df, tr - dr) else {
            continue;
        };
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && is_step_attack(p.kind, by, df, dr) {
                found = true;
                match out.as_deref_mut() {
                    Some(v) => v.push(sq),
                    None => return true,
                }
            }
        }
    }
    // Sliding attackers on diagonal rays: Bishop / Horse.
    for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by && matches!(p.kind, PieceKind::Bishop | PieceKind::Horse) {
                    found = true;
                    match out.as_deref_mut() {
                        Some(v) => v.push(sq),
                        None => return true,
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    // Sliding attackers on orthogonal rays: Rook / Dragon, plus the
    // Lance on the file ray it faces along. Walking from the target
    // in direction (df, dr), a Lance found there attacks the target
    // exactly when its forward is (-df, -dr).
    for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by
                    && (matches!(p.kind, PieceKind::Rook | PieceKind::Dragon)
                        || (p.kind == PieceKind::Lance && df == 0 && -dr == by.forward()))
                {
                    found = true;
                    match out.as_deref_mut() {
                        Some(v) => v.push(sq),
                        None => return true,
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    found
}

/// `by` pieces whose step attacks reach `target`.
#[inline]
fn step_attackers(board: &Board, t: &BbTables, target: Square, by: Color) -> Bb {
    // The union of reverse step-attack sets is a superset of the
    // attackers; verify each occupied candidate's actual kind.
    let mut cand = t.step_attack_all[by.opp() as usize][target as usize] & board.occ(by);
    let mut found: Bb = 0;
    while cand != 0 {
        let sq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        let p = board.squares[sq as usize].unwrap();
        if t.step_attack[p.kind as usize][by as usize][sq as usize] & bb_bit(target) != 0 {
            found |= bb_bit(sq);
        }
    }
    found
}

/// `by` sliders aligned with `target` so that they attack it once the
/// squares in between are empty.
#[inline]
fn aligned_sliders(board: &Board, t: &BbTables, target: Square, by: Color) -> Bb {
    let [diag, ortho] = t.slide_lines[target as usize];
    let lance = t.ray[target as usize][lance_dir(by)];
    ((diag & board.diag_sliders()) | (ortho & board.ortho_sliders()) | (lance & board.lances()))
        & board.occ(by)
}

/// Direction from an attacked square towards a `by` lance attacking it.
#[inline]
fn lance_dir(by: Color) -> usize {
    if by == Color::Black {
        7
    } else {
        6
    }
}

/// `by` sliders attacking `target` under occupancy `occ`.
#[inline]
fn slide_attackers(board: &Board, t: &BbTables, target: Square, by: Color, occ: Bb) -> Bb {
    let mut cand = aligned_sliders(board, t, target, by);
    let mut found: Bb = 0;
    while cand != 0 {
        let sq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        if t.between[target as usize][sq as usize] & occ == 0 {
            found |= bb_bit(sq);
        }
    }
    found
}

/// Is `target` attacked by a `by` piece under occupancy `occ`? A piece on
/// `target` itself never counts. King moves pass `occ` without the king's
/// origin, so sliders reach through the square it leaves.
#[inline]
fn attacked_under(board: &Board, t: &BbTables, target: Square, by: Color, occ: Bb) -> bool {
    let mut cand = aligned_sliders(board, t, target, by);
    while cand != 0 {
        let sq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        if t.between[target as usize][sq as usize] & occ == 0 {
            return true;
        }
    }
    let mut cand = t.step_attack_all[by.opp() as usize][target as usize] & board.occ(by);
    while cand != 0 {
        let sq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        let p = board.squares[sq as usize].unwrap();
        if t.step_attack[p.kind as usize][by as usize][sq as usize] & bb_bit(target) != 0 {
            return true;
        }
    }
    false
}

/// [`attacked_under`], not counting the piece on `except`.
#[inline]
fn attacked_under_without(
    board: &Board,
    t: &BbTables,
    target: Square,
    by: Color,
    occ: Bb,
    except: Square,
) -> bool {
    (step_attackers(board, t, target, by) | slide_attackers(board, t, target, by, occ))
        & !bb_bit(except)
        != 0
}

/// All `by` pieces attacking `target`.
#[inline]
fn attackers_bb(board: &Board, t: &BbTables, target: Square, by: Color) -> Bb {
    step_attackers(board, t, target, by) | slide_attackers(board, t, target, by, board.occ_all())
}

/// When `from` -> `to` answers the only check on `ksq` by capturing the
/// checker or blocking its ray, does it leave the king safe? Every step
/// attacker is gone by then, so only a slider opened by leaving `from`
/// can still give check.
#[inline]
fn stays_safe(
    board: &Board,
    t: &BbTables,
    ksq: Square,
    from: Square,
    to: Square,
    opp: Color,
) -> bool {
    let occ = (board.occ_all() & !bb_bit(from)) | bb_bit(to);
    let mut cand = aligned_sliders(board, t, ksq, opp) & !bb_bit(to);
    while cand != 0 {
        let sq = cand.trailing_zeros() as Square;
        cand &= cand - 1;
        if t.between[ksq as usize][sq as usize] & occ == 0 {
            return false;
        }
    }
    true
}

/// Squares attacked by the piece on `sq`, up to and including the first
/// occupied square on each ray. Empty if `sq` is vacant.
#[inline]
pub(crate) fn attack_set(board: &Board, sq: Square) -> u128 {
    board.squares[sq as usize].map_or(0, |p| {
        attacks_from(bb_tables(), p.kind, p.color, sq, board.occ_all())
    })
}

/// The up to eight squares adjacent to `sq`.
#[inline]
pub(crate) fn adjacent_squares(sq: Square) -> u128 {
    bb_tables().step_attack[PieceKind::King as usize][0][sq as usize]
}

/// Number of Black and White pieces attacking `target`. Computes both
/// colours in one pass.
#[inline]
pub(crate) fn count_attackers_both(board: &Board, target: Square) -> [u32; 2] {
    let t = bb_tables();
    let occ_all = board.occ_all();
    let mut counts = [0u32; 2];
    for by in [Color::Black, Color::White] {
        let mut cand = t.step_attack_all[by.opp() as usize][target as usize] & board.occ(by);
        while cand != 0 {
            let sq = cand.trailing_zeros() as Square;
            cand &= cand - 1;
            let p = board.squares[sq as usize].unwrap();
            if t.step_attack[p.kind as usize][by as usize][sq as usize] & bb_bit(target) != 0 {
                counts[by as usize] += 1;
            }
        }
        let mut cand = aligned_sliders(board, t, target, by);
        while cand != 0 {
            let sq = cand.trailing_zeros() as Square;
            cand &= cand - 1;
            if t.between[target as usize][sq as usize] & occ_all == 0 {
                counts[by as usize] += 1;
            }
        }
    }
    counts
}

pub fn is_attacked(board: &Board, target: Square, by: Color) -> bool {
    // Match the reference semantics: a square occupied by the attacker's
    // own piece is never a "destination", hence never attacked. (For the
    // actual uses -- king squares, which belong to the opponent -- the two
    // semantics coincide.)
    if board.occ(by) & bb_bit(target) != 0 {
        return false;
    }
    attacked_under(board, bb_tables(), target, by, board.occ_all())
}

pub fn in_check(board: &Board, color: Color) -> bool {
    match board.king_sq(color) {
        Some(ksq) => is_attacked(board, ksq, color.opp()),
        None => false,
    }
}

fn in_promotion_zone(color: Color, rank: i32) -> bool {
    match color {
        Color::Black => rank <= 2,
        Color::White => rank >= 6,
    }
}
fn is_dead_rank(color: Color, kind: PieceKind, rank: i32) -> bool {
    match color {
        Color::Black => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 0,
            PieceKind::Knight => rank <= 1,
            _ => false,
        },
        Color::White => match kind {
            PieceKind::Pawn | PieceKind::Lance => rank == 8,
            PieceKind::Knight => rank >= 7,
            _ => false,
        },
    }
}

/// Stack-allocated promotion variants (at most 2 moves, zero heap allocation).
#[inline]
fn move_variants_stack(from: Square, to: Square, piece: Piece) -> ([Move; 2], usize) {
    let dummy = Move {
        from: Some(from),
        to,
        promote: false,
        drop_kind: None,
    };
    let mover = piece.color;
    let can_promote = piece.kind.promoted().is_some();
    let zone = in_promotion_zone(mover, rank_of(from)) || in_promotion_zone(mover, rank_of(to));
    if can_promote && zone {
        if is_dead_rank(mover, piece.kind, rank_of(to)) {
            (
                [
                    Move {
                        from: Some(from),
                        to,
                        promote: true,
                        drop_kind: None,
                    },
                    dummy,
                ],
                1,
            )
        } else {
            (
                [
                    dummy,
                    Move {
                        from: Some(from),
                        to,
                        promote: true,
                        drop_kind: None,
                    },
                ],
                2,
            )
        }
    } else {
        ([dummy, dummy], 1)
    }
}

/// Promotion variants for a board move, mirroring the rules used by
/// the original generator: both choices inside the promotion zone,
/// promotion only when the piece would otherwise have no move.
fn push_move_variants(out: &mut Vec<Move>, from: Square, to: Square, piece: Piece) {
    let (mvs, len) = move_variants_stack(from, to, piece);
    out.extend_from_slice(&mvs[..len]);
}

/// Basic drop legality on an empty square: dead rank and nifu
/// (own-king safety can never be harmed by a drop).
fn drop_square_ok(board: &Board, mover: Color, hk: HandKind, to: Square) -> bool {
    let kind = hk.to_piece_kind();
    if is_dead_rank(mover, kind, rank_of(to)) {
        return false;
    }
    // Nifu: bits 0, 9, .., 72 shifted to the file.
    const FILE: Bb = {
        let mut m = 0;
        let mut rank = 0;
        while rank < 9 {
            m |= 1u128 << (rank * 9);
            rank += 1;
        }
        m
    };
    hk != HandKind::Pawn || board.pawns() & board.occ(mover) & (FILE << file_of(to)) == 0
}

/// Pseudo-legal board moves for the side to move (before own-king
/// safety filter), excluding captures of the opponent king.
fn pseudo_legal_board_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    let mut bb = board.occ(mover);
    while bb != 0 {
        let sq = bb.trailing_zeros() as Square;
        bb &= bb - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        for_each_piece_dest(board, sq, piece, |to| {
            if let Some(dest) = board.squares[to as usize] {
                if dest.kind == PieceKind::King {
                    return; // cannot capture the king
                }
            }
            push_move_variants(&mut out, sq, to, piece);
        });
    }
    out
}

/// Pseudo-legal drops for the side to move.
fn pseudo_legal_drops(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    for hk in HandKind::ALL {
        if board.hand(mover)[hk as usize] == 0 {
            continue;
        }
        let kind = hk.to_piece_kind();
        for to in 0..81u8 {
            if board.squares[to as usize].is_some() {
                continue;
            }
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            out.push(Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            });
        }
    }
    out
}

/// Pseudo-legal moves for the side to move (before own-king safety
/// filter), excluding captures of the opponent king.
fn pseudo_legal_moves(board: &Board) -> Vec<Move> {
    let mut out = pseudo_legal_board_moves(board);
    out.extend(pseudo_legal_drops(board));
    out
}

/// Squares of `by`-coloured pieces that attack `target`, in
/// ascending square order (the order a full-board scan produced, so
/// downstream move ordering is unchanged).
pub fn attackers_of(board: &Board, target: Square, by: Color) -> Vec<Square> {
    let mut out = Vec::new();
    attackers_impl(board, target, by, Some(&mut out));
    out.sort_unstable();
    out
}

// ---------------------------------------------------------------------
// Bitboard internals (foundation v2). Squares map to bits 0..81 of a
// u128. The tables are built once from the same primitives the scalar
// code uses (`is_step_attack`, ray walks), so the sets they produce
// are exactly the scalar attack sets; the differential dump/perft
// checks pin this down. Used by `checking_moves` and `evasion_moves`
// to replace per-square walks with set algebra. Public signatures
// and move ordering are unchanged.
// ---------------------------------------------------------------------

type Bb = u128;

const fn bb_bit(sq: Square) -> Bb {
    1u128 << sq
}

/// The 8 ray directions, in an order whose index step in square
/// space is `DIR_STEP`: negative-step directions extract their first
/// blocker as the highest set bit, positive-step as the lowest.
const DIR_DF: [i32; 8] = [-1, 1, -1, 1, -1, 1, 0, 0];
const DIR_DR: [i32; 8] = [-1, -1, 1, 1, 0, 0, -1, 1];
const DIR_STEP: [i32; 8] = [-10, -8, 8, 10, -1, 1, -9, 9];
const DIAG_DIRS: [usize; 4] = [0, 1, 2, 3];
const ORTHO_DIRS: [usize; 4] = [4, 5, 6, 7];

struct BbTables {
    /// Step-attack sets: [kind][color][square].
    step_attack: [[[Bb; 81]; 2]; 14],
    /// Union of step-attack sets over all kinds: [color][square].
    step_attack_all: [[Bb; 81]; 2],
    /// Ray squares (excluding the origin): [square][dir].
    ray: [[Bb; 8]; 81],
    /// Union of the four diagonal and of the four orthogonal rays:
    /// [square][0 = diagonal, 1 = orthogonal].
    slide_lines: [[Bb; 2]; 81],
    /// Squares strictly between two aligned squares: [a][b].
    between: [[Bb; 81]; 81],
}

static BB_TABLES: std::sync::OnceLock<BbTables> = std::sync::OnceLock::new();

fn bb_tables() -> &'static BbTables {
    BB_TABLES.get_or_init(|| {
        const KINDS: [PieceKind; 14] = [
            PieceKind::Pawn,
            PieceKind::Lance,
            PieceKind::Knight,
            PieceKind::Silver,
            PieceKind::Gold,
            PieceKind::Bishop,
            PieceKind::Rook,
            PieceKind::King,
            PieceKind::Tokin,
            PieceKind::PromotedLance,
            PieceKind::PromotedKnight,
            PieceKind::PromotedSilver,
            PieceKind::Horse,
            PieceKind::Dragon,
        ];
        let mut step_attack = [[[0 as Bb; 81]; 2]; 14];
        for kind_idx in 0..14usize {
            let kind = KINDS[kind_idx];
            for color in [Color::Black, Color::White] {
                for sq in 0..81u8 {
                    let (f, r) = (file_of(sq), rank_of(sq));
                    let mut set: Bb = 0;
                    for (df, dr) in [
                        (-1, -1),
                        (0, -1),
                        (1, -1),
                        (-1, 0),
                        (1, 0),
                        (-1, 1),
                        (0, 1),
                        (1, 1),
                        (-1, -2),
                        (1, -2),
                        (-1, 2),
                        (1, 2),
                    ] {
                        if is_step_attack(kind, color, df, dr) {
                            if let Some(to) = make_sq(f + df, r + dr) {
                                set |= bb_bit(to);
                            }
                        }
                    }
                    step_attack[kind_idx][color as usize][sq as usize] = set;
                }
            }
        }
        let mut step_attack_all = [[0 as Bb; 81]; 2];
        for color in [Color::Black, Color::White] {
            for sq in 0..81u8 {
                let mut all = 0 as Bb;
                for kind_idx in 0..14usize {
                    all |= step_attack[kind_idx][color as usize][sq as usize];
                }
                step_attack_all[color as usize][sq as usize] = all;
            }
        }
        let mut ray = [[0 as Bb; 8]; 81];
        for sq in 0..81u8 {
            for dir in 0..8 {
                let (mut f, mut r) = (file_of(sq), rank_of(sq));
                let mut set: Bb = 0;
                loop {
                    f += DIR_DF[dir];
                    r += DIR_DR[dir];
                    let Some(to) = make_sq(f, r) else { break };
                    set |= bb_bit(to);
                }
                ray[sq as usize][dir] = set;
            }
        }
        let mut slide_lines = [[0 as Bb; 2]; 81];
        for (lines, rays) in slide_lines.iter_mut().zip(&ray) {
            for d in 0..4 {
                lines[0] |= rays[DIAG_DIRS[d]];
                lines[1] |= rays[ORTHO_DIRS[d]];
            }
        }
        let mut between = [[0 as Bb; 81]; 81];
        for a in 0..81u8 {
            for b in 0..81u8 {
                if a == b {
                    continue;
                }
                let (dfa, dra) = (file_of(b) - file_of(a), rank_of(b) - rank_of(a));
                if !(dfa == 0 || dra == 0 || dfa.abs() == dra.abs()) {
                    continue;
                }
                let (sf, sr) = (dfa.signum(), dra.signum());
                let (mut f, mut r) = (file_of(a) + sf, rank_of(a) + sr);
                let mut set: Bb = 0;
                while let Some(sq) = make_sq(f, r) {
                    if sq == b {
                        break;
                    }
                    set |= bb_bit(sq);
                    f += sf;
                    r += sr;
                }
                between[a as usize][b as usize] = set;
            }
        }
        BbTables {
            step_attack,
            step_attack_all,
            ray,
            slide_lines,
            between,
        }
    })
}

/// Squares a slider on `sq` attacks along `dir` given occupancy
/// `occ`: the whole ray, cut at (and including) the first blocker.
fn ray_attacks(t: &BbTables, sq: Square, dir: usize, occ: Bb) -> Bb {
    let ray = t.ray[sq as usize][dir];
    let blocked = ray & occ;
    if blocked == 0 {
        return ray;
    }
    let bsq = if DIR_STEP[dir] > 0 {
        blocked.trailing_zeros()
    } else {
        127 - blocked.leading_zeros()
    } as Square;
    ray ^ t.ray[bsq as usize][dir]
}

/// All squares a piece of `kind`/`color` on `sq` attacks under
/// occupancy `occ` (the piece's own square may be set in `occ`; it
/// is not part of any ray from itself).
fn attacks_from(t: &BbTables, kind: PieceKind, color: Color, sq: Square, occ: Bb) -> Bb {
    let mut a = t.step_attack[kind as usize][color as usize][sq as usize];
    match kind {
        PieceKind::Lance => {
            let dir = if color == Color::Black { 6 } else { 7 };
            a |= ray_attacks(t, sq, dir, occ);
        }
        PieceKind::Bishop | PieceKind::Horse => {
            for dir in DIAG_DIRS {
                a |= ray_attacks(t, sq, dir, occ);
            }
        }
        PieceKind::Rook | PieceKind::Dragon => {
            for dir in ORTHO_DIRS {
                a |= ray_attacks(t, sq, dir, occ);
            }
        }
        _ => {}
    }
    a
}

/// All squares from which a piece of `kind`/`color` would attack
/// `ksq` under occupancy `occ`. Step attacks are symmetric under
/// colour swap (the negated step table of a colour is the other
/// colour's table, for every step kind), and slider attacks are
/// symmetric along their rays; only the Lance's one-way ray flips.
fn attacks_to(t: &BbTables, kind: PieceKind, color: Color, ksq: Square, occ: Bb) -> Bb {
    let mut a = t.step_attack[kind as usize][color.opp() as usize][ksq as usize];
    match kind {
        PieceKind::Lance => {
            let dir = if color == Color::Black { 7 } else { 6 };
            a |= ray_attacks(t, ksq, dir, occ);
        }
        PieceKind::Bishop | PieceKind::Horse => {
            for dir in DIAG_DIRS {
                a |= ray_attacks(t, ksq, dir, occ);
            }
        }
        PieceKind::Rook | PieceKind::Dragon => {
            for dir in ORTHO_DIRS {
                a |= ray_attacks(t, ksq, dir, occ);
            }
        }
        _ => {}
    }
    a
}

/// Evasion moves for the side to move, which must be in check (every
/// defender node in tsume search is). Returns `(real, interpositions)`:
/// real defences are king moves and captures of the checking piece;
/// interpositions are moves and drops landing on the ray between a
/// sliding checker and the king. Their union is exactly the legal
/// move set of an in-check position, but generated directly instead
/// of filtering the full pseudo-legal list (which is dominated by
/// drops on irrelevant squares). When the side to move is not in
/// check, falls back to `(legal_moves, [])`.
pub fn evasion_moves(board: &Board) -> (Vec<Move>, Vec<Move>) {
    let mut real = Vec::new();
    let mut inter = Vec::new();
    evasion_moves_into(board, &mut real, &mut inter);
    (real, inter)
}

/// Allocation-reusing variant of [`evasion_moves`]. Clears `real` and `inter`
/// and fills them with the exact same move sets in the exact same order.
pub fn evasion_moves_into(board: &Board, real: &mut Vec<Move>, inter: &mut Vec<Move>) {
    real.clear();
    inter.clear();
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return;
    };
    let t = bb_tables();
    let opp = mover.opp();
    let checkers = attackers_bb(board, t, ksq, opp);
    if checkers == 0 {
        *real = legal_moves(board);
        return;
    }
    // King moves (real defences), in the original destination order.
    let occ_xray = board.occ_all() & !bb_bit(ksq);
    let own = board.occ(mover);
    for &(df, dr) in STEP_KING {
        let Some(to) = make_sq(file_of(ksq) + df, rank_of(ksq) + dr) else {
            continue;
        };
        if own & bb_bit(to) != 0
            || board.squares[to as usize].is_some_and(|p| p.kind == PieceKind::King)
        {
            continue;
        }
        if !attacked_under(board, t, to, opp, occ_xray) {
            real.push(Move {
                from: Some(ksq),
                to,
                promote: false,
                drop_kind: None,
            });
        }
    }
    if checkers & (checkers - 1) != 0 {
        return;
    }
    let csq = checkers.trailing_zeros() as Square;
    // Moves of the other pieces that end on `to`, by ascending origin.
    let push_board_moves = |to: Square, out: &mut Vec<Move>| {
        let mut froms = attackers_bb(board, t, to, mover) & !bb_bit(ksq);
        while froms != 0 {
            let sq = froms.trailing_zeros() as Square;
            froms &= froms - 1;
            if stays_safe(board, t, ksq, sq, to, opp) {
                push_move_variants(out, sq, to, board.squares[sq as usize].unwrap());
            }
        }
    };
    // Captures of the checking piece (real defences).
    push_board_moves(csq, real);
    // Interpositions, from the checker towards the king. Only a slider
    // checks from a square that is aligned with the king and not adjacent.
    let mut blocks = t.between[csq as usize][ksq as usize];
    if blocks == 0 {
        return;
    }
    let has_opp_king = board.king_sq(opp).is_some();
    let hand = *board.hand(mover);
    while blocks != 0 {
        let bsq = if csq < ksq {
            blocks.trailing_zeros()
        } else {
            127 - blocks.leading_zeros()
        } as Square;
        blocks ^= bb_bit(bsq);
        push_board_moves(bsq, inter);
        for hk in HandKind::ALL {
            if hand[hk as usize] == 0 || !drop_square_ok(board, mover, hk, bsq) {
                continue;
            }
            // A drop can never expose the own king, and only a pawn drop
            // when the opponent has a king can commit uchifuzume.
            let mv = Move {
                from: None,
                to: bsq,
                promote: false,
                drop_kind: Some(hk.to_piece_kind()),
            };
            if hk != HandKind::Pawn || !has_opp_king || !is_uchifuzume(board, mv) {
                inter.push(mv);
            }
        }
    }
}

/// The size of the reply set of a side in check, without generating it:
/// king moves plus pieces that can capture the checker, and the squares on
/// which some move interposes. `(0, 0)` iff the side to move is mated.
pub fn count_evasions(board: &Board) -> (u32, u32) {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return (0, 0);
    };
    let t = bb_tables();
    let opp = mover.opp();
    let checkers = attackers_bb(board, t, ksq, opp);
    if checkers == 0 {
        return (legal_moves(board).len() as u32, 0);
    }
    let mut real = 0;
    let occ_xray = board.occ_all() & !bb_bit(ksq);
    let mut dests =
        t.step_attack[PieceKind::King as usize][mover as usize][ksq as usize] & !board.occ(mover);
    while dests != 0 {
        let to = dests.trailing_zeros() as Square;
        dests &= dests - 1;
        real += u32::from(
            board.squares[to as usize].is_none_or(|p| p.kind != PieceKind::King)
                && !attacked_under(board, t, to, opp, occ_xray),
        );
    }
    if checkers & (checkers - 1) != 0 {
        return (real, 0);
    }
    let csq = checkers.trailing_zeros() as Square;
    let movers_to = |to: Square| -> u32 {
        let mut froms = attackers_bb(board, t, to, mover) & !bb_bit(ksq);
        let mut n = 0;
        while froms != 0 {
            let sq = froms.trailing_zeros() as Square;
            froms &= froms - 1;
            n += u32::from(stays_safe(board, t, ksq, sq, to, opp));
        }
        n
    };
    real += movers_to(csq);
    let mut rest = t.between[csq as usize][ksq as usize];
    if rest == 0 {
        return (real, 0);
    }
    let hand = *board.hand(mover);
    if hand[HandKind::Silver as usize..].iter().any(|&n| n != 0) {
        return (real, rest.count_ones());
    }
    let has_opp_king = board.king_sq(opp).is_some();
    let mut squares = 0;
    while rest != 0 {
        let to = rest.trailing_zeros() as Square;
        rest &= rest - 1;
        let drop = [HandKind::Pawn, HandKind::Lance, HandKind::Knight]
            .into_iter()
            .any(|hk| {
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(hk.to_piece_kind()),
                };
                hand[hk as usize] != 0
                    && drop_square_ok(board, mover, hk, to)
                    && (hk != HandKind::Pawn || !has_opp_king || !is_uchifuzume(board, mv))
            });
        squares += u32::from(drop || movers_to(to) > 0);
    }
    (real, squares)
}

/// A move that mates at once with a check from next to the king or by a
/// knight, if there is one. Checks from further away and pawn drops are not
/// tried.
pub fn contact_mate(board: &mut Board) -> Option<Move> {
    let us = board.turn;
    let them = us.opp();
    let ksq = board.king_sq(them)?;
    let t = bb_tables();
    let near = adjacent_squares(ksq);
    let jumps = t.step_attack[PieceKind::Knight as usize][them as usize][ksq as usize];
    let occ = board.occ_all();
    // With the king lifted: which squares around it do we attack, and to
    // which of the others could it move?
    let mut held: Bb = 0;
    let mut rest = near;
    while rest != 0 {
        let sq = rest.trailing_zeros() as Square;
        rest &= rest - 1;
        if attacked_under(board, t, sq, us, occ & !bb_bit(ksq)) {
            held |= bb_bit(sq);
        }
    }
    let flights = near & !held & !board.occ(them);
    // The squares a piece may attack from `sq`, ignoring what is in between.
    let reach = |kind: PieceKind, sq: Square| -> Bb {
        let [diag, ortho] = t.slide_lines[sq as usize];
        t.step_attack[kind as usize][us as usize][sq as usize]
            | match kind {
                PieceKind::Bishop | PieceKind::Horse => diag,
                PieceKind::Rook | PieceKind::Dragon => ortho,
                PieceKind::Lance => t.ray[sq as usize][lance_dir(them)],
                _ => 0,
            }
    };
    // Does `kind` on `to` check, and could it hold every flight?
    let fits = |kind: PieceKind, to: Square| {
        let r = reach(kind, to);
        r & bb_bit(ksq) != 0 && flights & !bb_bit(to) & !r == 0
    };
    let mates = |board: &mut Board, mv: Move| {
        let undo = board.make_move(mv);
        let mate = in_check(board, them) && !in_check(board, us) && !any_evasion(board);
        board.unmake_move(mv, undo);
        mate
    };

    let hand = *board.hand(us);
    for hk in HandKind::ALL {
        if hk == HandKind::Pawn || hand[hk as usize] == 0 {
            continue;
        }
        let kind = hk.to_piece_kind();
        // A piece dropped next to the king needs support.
        let mut dests = !occ
            & if kind == PieceKind::Knight {
                jumps
            } else {
                held
            };
        while dests != 0 {
            let to = dests.trailing_zeros() as Square;
            dests &= dests - 1;
            let mv = Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            };
            if fits(kind, to) && mates(board, mv) {
                return Some(mv);
            }
        }
    }

    let mut dests = (near | jumps) & !board.occ(us);
    while dests != 0 {
        let to = dests.trailing_zeros() as Square;
        dests &= dests - 1;
        let mut froms = attackers_bb(board, t, to, us);
        while froms != 0 {
            let from = froms.trailing_zeros() as Square;
            froms &= froms - 1;
            let piece = board.squares[from as usize].unwrap();
            // Leaving `from` may open a line, which `fits` does not see.
            let opens = slide_attackers(board, t, from, us, occ) != 0;
            // The king takes a piece next to it that nothing else supports.
            if !opens
                && near & bb_bit(to) != 0
                && !attacked_under_without(
                    board,
                    t,
                    to,
                    us,
                    occ & !bb_bit(ksq) & !bb_bit(from),
                    from,
                )
            {
                continue;
            }
            let (moves, n) = move_variants_stack(from, to, piece);
            for &mv in &moves[..n] {
                let kind = if mv.promote {
                    piece.kind.promoted().unwrap()
                } else {
                    piece.kind
                };
                if (opens || fits(kind, to)) && mates(board, mv) {
                    return Some(mv);
                }
            }
        }
    }
    None
}

/// Legal captures by the side to move of the piece on `target`
/// (board moves only; drops never capture). Generated directly from
/// the attackers of `target` instead of filtering the full legal
/// move list, which is dominated by drops on irrelevant squares.
pub fn captures_on(board: &Board, target: Square) -> Vec<Move> {
    let mover = board.turn;
    let mut out = Vec::new();
    for sq in attackers_of(board, target, mover) {
        let piece = board.squares[sq as usize].unwrap();
        let mut cands = Vec::new();
        push_move_variants(&mut cands, sq, target, piece);
        for mv in cands {
            let next = board.apply(mv);
            if !in_check(&next, mover) {
                out.push(mv);
            }
        }
    }
    out
}

/// Does the side to move (in check) have any evasion?
/// Short-circuits on the first legal evasion instead of allocating all
/// interpositions and captures.
pub fn any_evasion(board: &Board) -> bool {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return false;
    };
    let t = bb_tables();
    let opp = mover.opp();
    let checkers = attackers_bb(board, t, ksq, opp);
    if checkers == 0 {
        return !legal_moves(board).is_empty();
    }
    let occ_xray = board.occ_all() & !bb_bit(ksq);
    let mut dests =
        t.step_attack[PieceKind::King as usize][mover as usize][ksq as usize] & !board.occ(mover);
    while dests != 0 {
        let to = dests.trailing_zeros() as Square;
        dests &= dests - 1;
        if board.squares[to as usize].is_none_or(|p| p.kind != PieceKind::King)
            && !attacked_under(board, t, to, opp, occ_xray)
        {
            return true;
        }
    }
    if checkers & (checkers - 1) != 0 {
        return false;
    }
    let csq = checkers.trailing_zeros() as Square;
    let board_move_to = |to: Square| -> bool {
        let mut froms = attackers_bb(board, t, to, mover) & !bb_bit(ksq);
        while froms != 0 {
            let sq = froms.trailing_zeros() as Square;
            froms &= froms - 1;
            if stays_safe(board, t, ksq, sq, to, opp) {
                return true;
            }
        }
        false
    };
    if board_move_to(csq) {
        return true;
    }
    // Only a slider checks from a square that is aligned with the king and
    // not adjacent.
    let blocks = t.between[csq as usize][ksq as usize];
    if blocks == 0 {
        return false;
    }
    let hand = *board.hand(mover);
    // These kinds may be dropped on any empty square.
    if [
        HandKind::Silver,
        HandKind::Gold,
        HandKind::Bishop,
        HandKind::Rook,
    ]
    .iter()
    .any(|&hk| hand[hk as usize] != 0)
    {
        return true;
    }
    let has_opp_king = board.king_sq(opp).is_some();
    let mut rest = blocks;
    while rest != 0 {
        let bsq = rest.trailing_zeros() as Square;
        rest &= rest - 1;
        for hk in [HandKind::Pawn, HandKind::Lance, HandKind::Knight] {
            if hand[hk as usize] == 0 || !drop_square_ok(board, mover, hk, bsq) {
                continue;
            }
            // Only a pawn drop can be uchifuzume.
            let mv = Move {
                from: None,
                to: bsq,
                promote: false,
                drop_kind: Some(hk.to_piece_kind()),
            };
            if hk != HandKind::Pawn || !has_opp_king || !is_uchifuzume(board, mv) {
                return true;
            }
        }
        if board_move_to(bsq) {
            return true;
        }
    }
    false
}

/// Like [`any_evasion`], returns `None` iff `board` has no legal evasion
/// (mated). When a legal evasion exists, returns `Some(None)` if a non-drop
/// evasion (king move, capture, or board-piece interposition) exists, or
/// `Some(Some(hk))` if only a drop interposition of `hk` is available.
/// Used for sound upward `def_need` generalization on disproof leaves.
/// Zero-allocation checker finder: returns up to 2 attackers of `target` by
/// `by` (`n == 0`: not in check, `n == 1`: single checker at `out[0]`,
/// `n == 2`: double check, short-circuits immediately).
#[inline]
fn checkers_up_to_two(board: &Board, target: Square, by: Color) -> ([Square; 2], usize) {
    let mut out = [0u8; 2];
    let mut n = 0usize;
    let (tf, tr) = (file_of(target), rank_of(target));
    const STEP_DIRS: [(i32, i32); 12] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (-1, -2),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    for (df, dr) in STEP_DIRS {
        let Some(sq) = make_sq(tf - df, tr - dr) else {
            continue;
        };
        if let Some(p) = board.squares[sq as usize] {
            if p.color == by && is_step_attack(p.kind, by, df, dr) {
                out[n] = sq;
                n += 1;
                if n == 2 {
                    return (out, n);
                }
            }
        }
    }
    for (df, dr) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by && matches!(p.kind, PieceKind::Bishop | PieceKind::Horse) {
                    out[n] = sq;
                    n += 1;
                    if n == 2 {
                        return (out, n);
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    for (df, dr) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (mut f, mut r) = (tf + df, tr + dr);
        while let Some(sq) = make_sq(f, r) {
            if let Some(p) = board.squares[sq as usize] {
                if p.color == by
                    && (matches!(p.kind, PieceKind::Rook | PieceKind::Dragon)
                        || (p.kind == PieceKind::Lance && df == 0 && -dr == by.forward()))
                {
                    out[n] = sq;
                    n += 1;
                    if n == 2 {
                        return (out, n);
                    }
                }
                break;
            }
            f += df;
            r += dr;
        }
    }
    (out, n)
}

/// Like [`any_evasion`], returns `None` iff `board` has no legal evasion
/// (mated). When a legal evasion exists, returns `Some(None)` if a non-drop
/// evasion (king move, capture, or board-piece interposition) exists, or
/// `Some(Some(hk))` if only a drop interposition of `hk` is available.
/// Used for sound upward `def_need` generalization on disproof leaves.
pub fn evasion_needed_hand(board: &Board) -> Option<Option<HandKind>> {
    let mut work = board.clone();
    evasion_needed_hand_mut(&mut work)
}

/// Zero-allocation in-place variant of [`evasion_needed_hand`]: mutates `board`
/// via `make_move`/`unmake_move` and restores it identically before returning.
pub fn evasion_needed_hand_mut(board: &mut Board) -> Option<Option<HandKind>> {
    let mover = board.turn;
    let ksq = board.king_sq(mover)?;
    let (checkers, n_checkers) = checkers_up_to_two(board, ksq, mover.opp());
    if n_checkers == 0 {
        let mut first_drop = None;
        for mv in legal_moves(board) {
            if mv.from.is_some() {
                return Some(None);
            }
            if first_drop.is_none() {
                first_drop = mv.drop_kind.and_then(|k| k.as_hand_kind());
            }
        }
        return first_drop.map(Some);
    }
    let has_opp_king = board.king_sq(mover.opp()).is_some();
    let king_piece = board.squares[ksq as usize].unwrap();
    for &(df, dr) in step_offsets(king_piece.kind, king_piece.color) {
        let Some(to) = make_sq(file_of(ksq) + df, rank_of(ksq) + dr) else {
            continue;
        };
        if let Some(dest) = board.squares[to as usize] {
            if dest.color == mover || dest.kind == PieceKind::King {
                continue;
            }
        }
        let mv = Move {
            from: Some(ksq),
            to,
            promote: false,
            drop_kind: None,
        };
        let u = board.make_move(mv);
        let ok = !in_check(board, mover);
        board.unmake_move(mv, u);
        if ok {
            return Some(None);
        }
    }
    if n_checkers == 1 {
        let csq = checkers[0];
        let cpiece = board.squares[csq as usize].unwrap();
        let occ_mover = board.occ(mover) & !(1u128 << ksq);
        let mut bb = occ_mover;
        while bb != 0 {
            let sq = bb.trailing_zeros() as Square;
            bb &= bb - 1;
            let Some(p) = board.squares[sq as usize] else {
                continue;
            };
            if piece_attacks_square(board, sq, p, csq) {
                // Own-king safety depends only on `(from, to)`, not promotion.
                let promote =
                    p.kind.promoted().is_some() && is_dead_rank(mover, p.kind, rank_of(csq));
                let mv = Move {
                    from: Some(sq),
                    to: csq,
                    promote,
                    drop_kind: None,
                };
                let u = board.make_move(mv);
                let ok = !in_check(board, mover);
                board.unmake_move(mv, u);
                if ok {
                    return Some(None);
                }
            }
        }
        if matches!(
            cpiece.kind,
            PieceKind::Lance
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            let df = (file_of(ksq) - file_of(csq)).signum();
            let dr = (rank_of(ksq) - rank_of(csq)).signum();
            let (mut f, mut r) = (file_of(csq) + df, rank_of(csq) + dr);
            let mut drop_hk: Option<HandKind> = None;
            while let Some(bsq) = make_sq(f, r) {
                if bsq == ksq {
                    break;
                }
                // Check board-piece interpositions first so non-drop evasions
                // yield `def_need = [0; 7]` (`Some(None)`).
                let mut bb = occ_mover;
                while bb != 0 {
                    let sq = bb.trailing_zeros() as Square;
                    bb &= bb - 1;
                    let Some(p) = board.squares[sq as usize] else {
                        continue;
                    };
                    if piece_attacks_square(board, sq, p, bsq) {
                        let promote = p.kind.promoted().is_some()
                            && is_dead_rank(mover, p.kind, rank_of(bsq));
                        let mv = Move {
                            from: Some(sq),
                            to: bsq,
                            promote,
                            drop_kind: None,
                        };
                        let u = board.make_move(mv);
                        let ok = !in_check(board, mover);
                        board.unmake_move(mv, u);
                        if ok {
                            return Some(None);
                        }
                    }
                }
                if drop_hk.is_none() {
                    for hk in HandKind::ALL {
                        if board.hand(mover)[hk as usize] == 0 {
                            continue;
                        }
                        if !drop_square_ok(board, mover, hk, bsq) {
                            continue;
                        }
                        if hk != HandKind::Pawn || !has_opp_king {
                            drop_hk = Some(hk);
                            break;
                        }
                        let mv = Move {
                            from: None,
                            to: bsq,
                            promote: false,
                            drop_kind: Some(PieceKind::Pawn),
                        };
                        if !is_uchifuzume(board, mv) {
                            drop_hk = Some(hk);
                            break;
                        }
                    }
                }
                f += df;
                r += dr;
            }
            if let Some(hk) = drop_hk {
                return Some(Some(hk));
            }
        }
    }
    None
}

/// Is `mv` a pawn-drop mate (打ち歩詰め)? Only a pawn drop can be:
/// it is illegal exactly when the drop gives check and the opponent
/// is mated. This is the single definition every generation entry
/// point applies -- attacker and defender alike (a defender pawn
/// drop that mates the attacker's king by reverse check is equally
/// illegal). `legal_moves` inlines the same test against its
/// already-applied board; `checking_moves` applies it in its own
/// drop loop. (Review round 2, P0-2, 2026-12-01: the rule used to
/// exist only in `checking_moves`.)
pub fn is_uchifuzume(board: &Board, mv: Move) -> bool {
    if mv.from.is_some() || mv.drop_kind != Some(PieceKind::Pawn) {
        return false;
    }
    let next = board.apply(mv);
    in_check(&next, board.turn.opp()) && is_mated(&next)
}

/// Fully legal moves for the side to move.
pub fn legal_moves(board: &Board) -> Vec<Move> {
    let mover = board.turn;
    pseudo_legal_moves(board)
        .into_iter()
        .filter(|mv| {
            let next = board.apply(*mv);
            if in_check(&next, mover) {
                return false;
            }
            // Uchifuzume (see `is_uchifuzume`), inlined against the
            // board already applied for the king-safety test.
            if mv.from.is_none()
                && mv.drop_kind == Some(PieceKind::Pawn)
                && in_check(&next, mover.opp())
                && is_mated(&next)
            {
                return false;
            }
            true
        })
        .collect()
}

/// Is the side to move checkmated?
pub fn is_mated(board: &Board) -> bool {
    in_check(board, board.turn) && !any_evasion(board)
}

/// Squares from which a dropped `kind` piece of `mover` would attack
/// the king on `ksq` (path to the king clear by construction).
fn drop_check_squares(
    board: &Board,
    kind: PieceKind,
    ksq: Square,
    mover: Color,
) -> ([Square; 16], usize) {
    let mut out = [0u8; 16];
    let mut len = 0usize;
    let (kf, kr) = (file_of(ksq), rank_of(ksq));
    match kind {
        PieceKind::Pawn | PieceKind::Knight | PieceKind::Silver | PieceKind::Gold => {
            for &(df, dr) in step_offsets(kind, mover) {
                if let Some(s) = make_sq(kf - df, kr - dr) {
                    if board.squares[s as usize].is_none() {
                        out[len] = s;
                        len += 1;
                    }
                }
            }
        }
        PieceKind::Lance => {
            let f = mover.forward();
            let mut rank = kr - f;
            while let Some(s) = make_sq(kf, rank) {
                if board.squares[s as usize].is_some() {
                    break;
                }
                out[len] = s;
                len += 1;
                rank -= f;
            }
        }
        PieceKind::Bishop => {
            for &(df, dr) in SLIDE_BISHOP {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out[len] = s;
                    len += 1;
                    f += df;
                    r += dr;
                }
            }
        }
        PieceKind::Rook => {
            for &(df, dr) in SLIDE_ROOK {
                let (mut f, mut r) = (kf + df, kr + dr);
                while let Some(s) = make_sq(f, r) {
                    if board.squares[s as usize].is_some() {
                        break;
                    }
                    out[len] = s;
                    len += 1;
                    f += df;
                    r += dr;
                }
            }
        }
        _ => {}
    }
    (out, len)
}

/// Squares on which a drop by the defender (`board.turn`) would block the
/// only check. Empty unless a single slider checks from a distance.
fn block_squares(board: &Board) -> Bb {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover) else {
        return 0;
    };
    let t = bb_tables();
    let checkers = attackers_bb(board, t, ksq, mover.opp());
    if checkers == 0 || checkers & (checkers - 1) != 0 {
        return 0;
    }
    t.between[checkers.trailing_zeros() as usize][ksq as usize]
}

/// Can `mover` legally drop `hk` on one of the empty squares `targets`?
fn can_drop_on_any(board: &Board, mover: Color, hk: HandKind, mut targets: Bb) -> bool {
    while targets != 0 {
        let to = targets.trailing_zeros() as Square;
        targets &= targets - 1;
        if drop_square_ok(board, mover, hk, to) {
            return true;
        }
    }
    false
}

/// True if defender (`board.turn`, in check) could legally interpose with a
/// dropped piece of kind `hk` (ignoring whether `hk` is currently in hand).
pub(crate) fn can_drop_interposition_of_kind(board: &Board, hk: HandKind) -> bool {
    can_drop_on_any(board, board.turn, hk, block_squares(board))
}

/// [`can_drop_interposition_of_kind`] for every kind: bit `hk as usize`.
pub(crate) fn interposition_drop_kinds(board: &Board) -> u8 {
    let blocks = block_squares(board);
    if blocks == 0 {
        return 0;
    }
    HandKind::ALL.iter().fold(0, |kinds, &hk| {
        kinds | u8::from(can_drop_on_any(board, board.turn, hk, blocks)) << hk as usize
    })
}

/// True if attacker (`board.turn`) could legally deliver check by dropping a
/// piece of kind `hk` (ignoring whether `hk` is currently in hand).
pub(crate) fn can_drop_check_of_kind(board: &Board, hk: HandKind) -> bool {
    let mover = board.turn;
    let Some(ksq) = board.king_sq(mover.opp()) else {
        return false;
    };
    let occ = board.occ_all();
    let targets = attacks_to(bb_tables(), hk.to_piece_kind(), mover, ksq, occ) & !occ;
    can_drop_on_any(board, mover, hk, targets)
}

/// [`can_drop_check_of_kind`] for every kind: bit `hk as usize`.
pub(crate) fn check_drop_kinds(board: &Board) -> u8 {
    HandKind::ALL.iter().fold(0, |kinds, &hk| {
        kinds | u8::from(can_drop_check_of_kind(board, hk)) << hk as usize
    })
}

/// Squares holding a `mover` piece that stands as the *only* piece
/// between a friendly slider and the opponent king on `ksq`: if such
/// a piece moves, the slider behind it gives discovered check, so
/// every destination of a blocker piece is a checking-move
/// candidate. With two or more pieces in between, the next occupied
/// square beyond the nearest one is another blocker rather than the
/// slider, so nothing is marked -- correct, because no single move
/// can open such a ray.
fn discovered_check_blockers(
    board: &Board,
    ksq: Square,
    mover: Color,
    t: &BbTables,
    occ: Bb,
) -> (Bb, [(Square, Square); 8], usize) {
    let mut blockers: Bb = 0;
    let mut slider_sq = [(0 as Square, 0 as Square); 8];
    let mut len = 0usize;
    let mut sliders = aligned_sliders(board, t, ksq, mover);
    while sliders != 0 {
        let ssq = sliders.trailing_zeros() as Square;
        sliders &= sliders - 1;
        let between = t.between[ksq as usize][ssq as usize] & occ;
        if between != 0 && between & (between - 1) == 0 && between & board.occ(mover) != 0 {
            blockers |= between;
            slider_sq[len] = (between.trailing_zeros() as Square, ssq);
            len += 1;
        }
    }
    (blockers, slider_sq, len)
}

/// For each `mover` piece, the squares it may move to without
/// exposing its own king: a piece is *pinned* when it is the only
/// piece between its king and an opponent slider on one ray; it may
/// then only move along that ray (up to and including capturing
/// the slider). Unpinned pieces get 0 (no restriction). Indexed by
/// square; meaningful only where a `mover` piece stands.
fn pinned_lines(
    board: &Board,
    own_ksq: Square,
    mover: Color,
    t: &BbTables,
    occ: Bb,
) -> ([(Square, Bb); 8], usize) {
    let mut pin = [(0 as Square, 0 as Bb); 8];
    let mut len = 0usize;
    let mut sliders = aligned_sliders(board, t, own_ksq, mover.opp());
    while sliders != 0 {
        let ssq = sliders.trailing_zeros() as Square;
        sliders &= sliders - 1;
        let line = t.between[own_ksq as usize][ssq as usize];
        let between = line & occ;
        if between != 0 && between & (between - 1) == 0 && between & board.occ(mover) != 0 {
            // Ray squares from the king up to and including the pinning
            // slider.
            pin[len] = (between.trailing_zeros() as Square, line | bb_bit(ssq));
            len += 1;
        }
    }
    (pin, len)
}

/// Checking moves for the attacker (side to move), with uchifuzume
/// removed: a pawn drop that delivers immediate mate is illegal and
/// excluded. Same result set as filtering all legal moves, but board
/// moves are pre-filtered to the only ones that can possibly give
/// check (the moved piece attacks the king after the move, or it
/// uncovers a friendly slider), and drops are only generated on
/// squares that attack the opponent king. The pre-filter is computed
/// with bitboard attack sets (`attacks_to` for each kind the piece can
/// be after the move). Candidates whose check and
/// own-king safety are both proven by the bitboard analysis (direct
/// attack membership or a discovered-check blocker leaving its ray;
/// unpinned piece or a move along its pin ray) skip the apply-and-
/// test verification; all other candidates are verified exactly, so
/// the result is identical to the reference filter.
pub fn checking_moves(board: &Board) -> Vec<Move> {
    let mut out = Vec::new();
    checking_moves_into(board, &mut out);
    out
}

/// Allocation-reusing variant of [`checking_moves`]. Clears `out` and fills
/// it with the exact same legal checking moves (with uchifuzume excluded).
pub fn checking_moves_into(board: &Board, out: &mut Vec<Move>) {
    out.clear();
    let mover = board.turn;
    let opp = mover.opp();
    let Some(ksq) = board.king_sq(opp) else {
        // With no opponent king, `in_check(_, opp)` is always false,
        // so the reference filter over all moves returns nothing.
        return;
    };
    let t = bb_tables();
    let occ_all: Bb = board.occ(Color::Black) | board.occ(Color::White);
    let (blockers, blocker_slider, blocker_len) =
        discovered_check_blockers(board, ksq, mover, t, occ_all);
    // On a (game-illegal) root where the opponent is *already* in
    // check, the reference filter also returns moves that merely
    // preserve the existing check; the candidate filter below only
    // finds moves that create one. Fall back to the full filter for
    // board moves in that case (drops are unaffected: the reference
    // generates them directly either way).
    let root_in_check = in_check(board, opp);
    // The verification skips below rest on two proofs: the move
    // certainly gives check (direct attack set membership, or a
    // discovered-check blocker leaving its ray for good), and the
    // mover's own king certainly stays safe (the moving piece is
    // not the king and is either unpinned or stays on its pin ray).
    // When the mover is itself in check, a candidate must also
    // resolve that check, which the proofs do not cover, so the
    // skips are disabled then.
    let mover_in_check = !root_in_check && in_check(board, mover);
    let (pins, pin_len) = if !root_in_check && !mover_in_check {
        match board.king_sq(mover) {
            Some(own_ksq) => pinned_lines(board, own_ksq, mover, t, occ_all),
            None => ([(0 as Square, 0 as Bb); 8], 0),
        }
    } else {
        ([(0 as Square, 0 as Bb); 8], 0)
    };
    // Process one candidate destination of the piece on `sq`
    // (`is_blocker`, `b_between`, `b_slider`, `pin_bb` are the
    // per-piece values from the enclosing loop).
    macro_rules! visit_to {
        ($sq:expr, $piece:expr, $to:expr, $cand_keep:expr, $cand_prom:expr, $is_blocker:expr, $b_between:expr, $b_slider:expr, $pin_bb:expr) => {{
            let to = $to;
            let (cands, cands_len) = move_variants_stack($sq, to, $piece);
            for &mv in &cands[..cands_len] {
                if root_in_check {
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    if !in_check(&next, opp) {
                        continue;
                    }
                    out.push(mv);
                    continue;
                }
                // The attack test uses the piece as it will be
                // *after* the move: promotion changes the attack
                // set (a pawn checking as a tokin, a silver losing
                // its backward diagonals, ...).
                let direct = (if mv.promote { $cand_prom } else { $cand_keep }) & bb_bit(to) != 0;
                let gives =
                    direct || ($is_blocker && to != $b_slider && $b_between & bb_bit(to) == 0);
                if !gives {
                    continue;
                }
                let safe = !mover_in_check
                    && $piece.kind != PieceKind::King
                    && ($pin_bb == 0 || $pin_bb & bb_bit(to) != 0);
                if safe {
                    out.push(mv);
                    continue;
                }
                let next = board.apply(mv);
                if in_check(&next, mover) {
                    continue;
                }
                if !in_check(&next, opp) {
                    continue;
                }
                out.push(mv);
            }
        }};
    }
    // Squares from which a `mover` piece of a kind attacks the king. The
    // moving piece's origin counts as occupied. Vacating it would only
    // extend a ray it stands on first, where a kind sliding along that ray
    // would already be giving check; that case takes `root_in_check`.
    let slide = |dirs: [usize; 4]| {
        dirs.iter()
            .fold(0, |a, &d| a | ray_attacks(t, ksq, d, occ_all))
    };
    let (diag, ortho) = (slide(DIAG_DIRS), slide(ORTHO_DIRS));
    let lance = ray_attacks(t, ksq, lance_dir(mover), occ_all);
    let check_from = |kind: PieceKind| -> Bb {
        t.step_attack[kind as usize][opp as usize][ksq as usize]
            | match kind {
                PieceKind::Bishop | PieceKind::Horse => diag,
                PieceKind::Rook | PieceKind::Dragon => ortho,
                PieceKind::Lance => lance,
                _ => 0,
            }
    };
    let mut mine = board.occ(mover);
    while mine != 0 {
        let sq = mine.trailing_zeros() as Square;
        mine &= mine - 1;
        let Some(piece) = board.squares[sq as usize] else {
            continue;
        };
        let is_blocker = blockers & bb_bit(sq) != 0;
        let (b_between, b_slider) = if is_blocker {
            let s = blocker_slider[..blocker_len]
                .iter()
                .find(|x| x.0 == sq)
                .map_or(0, |x| x.1);
            (t.between[s as usize][ksq as usize], s)
        } else {
            (0, 0)
        };
        let pin_bb = pins[..pin_len]
            .iter()
            .find(|x| x.0 == sq)
            .map_or(0, |x| x.1);
        let (cand_keep, cand_prom) = if root_in_check {
            (!0, !0)
        } else {
            let keep = check_from(piece.kind);
            let prom = piece.kind.promoted().map_or(0, check_from);
            if !is_blocker {
                // Everything the piece could reach on an empty board.
                let [diag, ortho] = t.slide_lines[sq as usize];
                let reach = t.step_attack[piece.kind as usize][mover as usize][sq as usize]
                    | match piece.kind {
                        PieceKind::Bishop | PieceKind::Horse => diag,
                        PieceKind::Rook | PieceKind::Dragon => ortho,
                        PieceKind::Lance => t.ray[sq as usize][lance_dir(opp)],
                        _ => 0,
                    };
                if reach & (keep | prom) == 0 {
                    continue;
                }
            }
            (keep, prom)
        };
        // Enumerate destinations in exactly the order
        // `for_each_piece_dest` produces (step table first, then
        // slide rays near to far), testing candidate membership.
        // When the move can neither give direct check nor uncover a
        // discovered check, `visit_to!` would reject every variant, so
        // skip the call (and its variant construction) up front.
        let cand_any = cand_keep | cand_prom;
        let (f0, r0) = (file_of(sq), rank_of(sq));
        for &(df, dr) in step_offsets(piece.kind, piece.color) {
            let Some(to) = make_sq(f0 + df, r0 + dr) else {
                continue;
            };
            match board.squares[to as usize] {
                Some(p) if p.color == mover || p.kind == PieceKind::King => continue,
                _ => {}
            }
            if root_in_check || is_blocker || cand_any & bb_bit(to) != 0 {
                visit_to!(
                    sq, piece, to, cand_keep, cand_prom, is_blocker, b_between, b_slider, pin_bb
                );
            }
        }
        for &(df, dr) in slide_dirs(piece.kind, piece.color) {
            let (mut f, mut r) = (f0, r0);
            if !is_blocker {
                let dir = (0..8)
                    .find(|&d| DIR_DF[d] == df && DIR_DR[d] == dr)
                    .unwrap();
                if t.ray[sq as usize][dir] & cand_any == 0 {
                    continue;
                }
            }
            loop {
                f += df;
                r += dr;
                let Some(to) = make_sq(f, r) else { break };
                match board.squares[to as usize] {
                    None => {
                        if root_in_check || is_blocker || cand_any & bb_bit(to) != 0 {
                            visit_to!(
                                sq, piece, to, cand_keep, cand_prom, is_blocker, b_between,
                                b_slider, pin_bb
                            );
                        }
                    }
                    Some(p) => {
                        if p.color != mover
                            && p.kind != PieceKind::King
                            && (root_in_check || is_blocker || cand_any & bb_bit(to) != 0)
                        {
                            visit_to!(
                                sq, piece, to, cand_keep, cand_prom, is_blocker, b_between,
                                b_slider, pin_bb
                            );
                        }
                        break;
                    }
                }
            }
        }
    }
    {
        // Drop candidates: the squares from which the dropped kind
        // attacks the king (the `drop_check_squares` set, which is
        // exactly `attacks_to(..) & empty`), enumerated in the order
        // `drop_check_squares` produces so the output order matches
        // the integrated main's.
        for hk in HandKind::ALL {
            if board.hand(mover)[hk as usize] == 0 {
                continue;
            }
            let kind = hk.to_piece_kind();
            let (squares, len) = drop_check_squares(board, kind, ksq, mover);
            for &to in &squares[..len] {
                if !drop_square_ok(board, mover, hk, to) {
                    continue;
                }
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(kind),
                };
                if kind == PieceKind::Pawn {
                    // The drop certainly gives check (its square is
                    // in the kind's attack set for this king); only
                    // the uchifuzume test needs the applied board.
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    // uchifuzume: pawn-drop mate is forbidden
                    if is_mated(&next) {
                        continue;
                    }
                    out.push(mv);
                } else if !root_in_check && !mover_in_check {
                    // A non-pawn drop on an attacking square always
                    // gives check and can never expose the own king.
                    out.push(mv);
                } else {
                    let next = board.apply(mv);
                    if in_check(&next, mover) {
                        continue;
                    }
                    if !in_check(&next, opp) {
                        continue;
                    }
                    out.push(mv);
                }
            }
        }
    }
}

/// Precomputed king-escape summary for fast, 100%-sound 1-ply mate
/// pre-filtering at an attacker-to-move position (`board.turn == attacker`),
/// such as ply 2 inside `check_three_ply_mate`.
///
/// Soundness contract:
/// - `safe_bb` contains only squares adjacent to the defender's king `ksq`
///   that are neither occupied by a defender piece nor by the attacker's king,
///   and are NOT attacked by any attacker piece under `occ_xray = occ_all & !bit(ksq)`
///   (removing `ksq` so slider X-rays through `ksq` are properly treated as
///   attacking the far side of the king).
/// - Both [`drop_has_king_escape`] and [`board_move_has_king_escape`] return
///   `true` ONLY when they prove that at least one square in `safe_bb` remains
///   a legal king move after the checking move `cmv`. Therefore, `true` implies
///   `evasion_needed_hand_mut(after_cmv) == Some(None)` (not a 1-ply mate, and
///   requires zero defender hand pieces to evade).
pub(crate) struct KingEscapeInfo {
    attacker: Color,
    safe_bb: Bb,
    occ_xray: Bb,
    atk_diag: Bb,
    atk_ortho: Bb,
    atk_lance: Bb,
    atk_lance_dir: usize,
}

impl KingEscapeInfo {
    /// Build a king-escape summary for `board` (`board.turn` is the attacker).
    /// Returns `None` if the defender has no king on the board.
    #[inline]
    pub(crate) fn build(board: &Board) -> Option<Self> {
        let attacker = board.turn;
        let defender = attacker.opp();
        let ksq = board.king_sq(defender)?;
        let t = bb_tables();
        let occ_xray = board.occ_all() & !bb_bit(ksq);
        let atk_king = board.king_sq(attacker).map_or(0, bb_bit);
        let mut safe_bb: Bb = 0;
        let mut rem = t.step_attack[PieceKind::King as usize][defender as usize][ksq as usize]
            & !board.occ(defender)
            & !atk_king;
        while rem != 0 {
            let sq = rem.trailing_zeros() as Square;
            rem &= rem - 1;
            if !attacked_under(board, t, sq, attacker, occ_xray) {
                safe_bb |= bb_bit(sq);
            }
        }
        let mine = board.occ(attacker);
        let atk_diag = board.diag_sliders() & mine;
        let atk_ortho = board.ortho_sliders() & mine;
        let atk_lance = board.lances() & mine;
        let atk_lance_dir = lance_dir(attacker);
        Some(Self {
            attacker,
            safe_bb,
            occ_xray,
            atk_diag,
            atk_ortho,
            atk_lance,
            atk_lance_dir,
        })
    }

    /// Sound O(1) sufficient condition proving that dropping `pk` on empty
    /// square `to` cannot be a 1-ply mate AND leaves a non-drop king evasion
    /// (`evasion_needed_hand_mut == Some(None)`).
    ///
    /// Note: if `to` itself is in `safe_bb`, `to` is not in `drop_atk` (a piece
    /// does not attack its own square) and no existing attacker piece defends
    /// `to` under `occ_xray` (adding a piece on `to` can only block rays, never
    /// open them), so the defender king can legally capture on `to`.
    #[inline]
    pub(crate) fn drop_has_king_escape(&self, pk: PieceKind, to: Square) -> bool {
        if self.safe_bb == 0 {
            return false;
        }
        let t = bb_tables();
        let occ_after = self.occ_xray | bb_bit(to);
        let drop_atk = attacks_from(t, pk, self.attacker, to, occ_after);
        (self.safe_bb & !drop_atk) != 0
    }

    /// Sound O(1) sufficient condition proving that moving an attacker piece
    /// from `from_sq` to `to` (resulting in piece kind `new_pk`) cannot be a
    /// 1-ply mate AND leaves a non-drop king evasion
    /// (`evasion_needed_hand_mut == Some(None)`).
    #[inline]
    pub(crate) fn board_move_has_king_escape(
        &self,
        from_sq: Square,
        to: Square,
        new_pk: PieceKind,
    ) -> bool {
        if self.safe_bb == 0 {
            return false;
        }
        let t = bb_tables();
        let occ_after = (self.occ_xray & !bb_bit(from_sq)) | bb_bit(to);
        let moved_atk = attacks_from(t, new_pk, self.attacker, to, occ_after);
        // Defender king may never capture the attacker's king if it moved into `safe_bb`.
        let king_mask = if new_pk == PieceKind::King {
            bb_bit(to)
        } else {
            0
        };
        let mut cand = self.safe_bb & !moved_atk & !king_mask;
        if cand == 0 {
            return false;
        }
        let excl = bb_bit(from_sq) | bb_bit(to);
        let diag = self.atk_diag & !excl;
        let ortho = self.atk_ortho & !excl;
        let lance = self.atk_lance & !excl;
        let (ff, fr) = (file_of(from_sq), rank_of(from_sq));
        while cand != 0 {
            let sq = cand.trailing_zeros() as Square;
            cand &= cand - 1;
            if sq == from_sq {
                // `from_sq` was already unattacked by every other attacker piece
                // (since `from_sq ∈ safe_bb`), and vacating `from_sq` cannot
                // uncover a slider ray onto `from_sq` itself.
                return true;
            }
            let df = ff - file_of(sq);
            let dr = fr - rank_of(sq);
            let dir_opt = if df == 0 {
                if dr < 0 {
                    Some(6)
                } else {
                    Some(7)
                }
            } else if dr == 0 {
                if df < 0 {
                    Some(4)
                } else {
                    Some(5)
                }
            } else if df.abs() == dr.abs() {
                match (df < 0, dr < 0) {
                    (true, true) => Some(0),
                    (false, true) => Some(1),
                    (true, false) => Some(2),
                    (false, false) => Some(3),
                }
            } else {
                None
            };
            let Some(dir) = dir_opt else {
                // Not aligned with `from_sq`, so vacating `from_sq` cannot
                // uncover any sliding attack onto `sq`.
                return true;
            };
            let ray = ray_attacks(t, sq, dir, occ_after);
            let discovered = if dir < 4 {
                (ray & diag) != 0
            } else {
                (ray & ortho) != 0 || (dir == self.atk_lance_dir && (ray & lance) != 0)
            };
            if !discovered {
                return true;
            }
        }
        false
    }

    /// Unified move check for a legal checking move `cmv` on `board`
    /// (`board.turn == attacker`).
    #[inline]
    pub(crate) fn move_has_king_escape(&self, board: &Board, cmv: Move) -> bool {
        if let Some(from_sq) = cmv.from {
            let Some(orig) = board.squares[from_sq as usize] else {
                return false;
            };
            let new_pk = if cmv.promote {
                orig.kind.promoted().unwrap_or(orig.kind)
            } else {
                orig.kind
            };
            self.board_move_has_king_escape(from_sq, cmv.to, new_pk)
        } else if let Some(pk) = cmv.drop_kind {
            self.drop_has_king_escape(pk, cmv.to)
        } else {
            false
        }
    }

    /// Sound O(1) test for ply-3 `atk_cap` widening: returns `false` ONLY when
    /// it proves that dropping a piece of kind `hk` on `board` (`board.turn == attacker`)
    /// can NEVER deliver a legal 1-ply mate AND can NEVER require a defender hand
    /// piece (`Some(Some(def_hk))`) to evade.
    ///
    /// - `HandKind::Pawn`: always `false`. By the uchifuzume (打ち歩詰め) rule, a
    ///   pawn drop that mates in 1 ply is illegal; and because a pawn is a step
    ///   piece (non-slider), any legal non-mating pawn drop has a non-drop
    ///   evasion (`Some(None)`), never an interposition-only evasion.
    /// - Non-pawn `hk`: returns `false` iff every legal drop-check square `to`
    ///   for `hk` satisfies [`drop_has_king_escape`], which proves a surviving
    ///   non-drop king move (`evasion_needed_hand_mut == Some(None)`).
    #[inline]
    pub(crate) fn can_drop_mate1_candidate(&self, board: &Board, hk: HandKind) -> bool {
        if hk == HandKind::Pawn {
            return false;
        }
        let mover = board.turn;
        let opp = mover.opp();
        let Some(ksq) = board.king_sq(opp) else {
            return false;
        };
        let kind = hk.to_piece_kind();
        let (squares, len) = drop_check_squares(board, kind, ksq, mover);
        for &to in &squares[..len] {
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            if !self.drop_has_king_escape(kind, to) {
                return true;
            }
        }
        false
    }

    /// Debug-only full parallel verification of `can_drop_mate1_candidate == false`:
    /// verifies every legal drop-check square of `hk` on `board` cannot mate in
    /// 1 ply and cannot require a defender hand piece (`Some(Some(_))`).
    #[cfg(debug_assertions)]
    pub(crate) fn debug_assert_no_drop_mate1(&self, board: &mut Board, hk: HandKind) {
        let mover = board.turn;
        let opp = mover.opp();
        let Some(ksq) = board.king_sq(opp) else {
            return;
        };
        if in_check(board, mover) {
            return;
        }
        let kind = hk.to_piece_kind();
        let (squares, len) = drop_check_squares(board, kind, ksq, mover);
        if len == 0 {
            return;
        }
        let hand_mut = match mover {
            Color::Black => &mut board.hand_black[hk as usize],
            Color::White => &mut board.hand_white[hk as usize],
        };
        *hand_mut += 1;
        for &to in &squares[..len] {
            if !drop_square_ok(board, mover, hk, to) {
                continue;
            }
            let mv = Move {
                from: None,
                to,
                promote: false,
                drop_kind: Some(kind),
            };
            let u = board.make_move(mv);
            let needed = evasion_needed_hand_mut(board);
            board.unmake_move(mv, u);
            if hk == HandKind::Pawn {
                // Pawn drop: either uchifuzume (None -> illegal) or non-drop evasion (Some(None)).
                // A step piece can NEVER require a drop interposition (Some(Some(_))).
                debug_assert!(
                    !matches!(needed, Some(Some(_))),
                    "Pawn drop unexpectedly required defender hand on {to}"
                );
            } else {
                debug_assert_eq!(
                    needed,
                    Some(None),
                    "can_drop_mate1_candidate false negative for {hk:?} on {to} (needed={needed:?})"
                );
            }
        }
        let hand_mut = match mover {
            Color::Black => &mut board.hand_black[hk as usize],
            Color::White => &mut board.hand_white[hk as usize],
        };
        *hand_mut -= 1;
    }
}

#[cfg(test)]
mod order_hash_test {
    use super::*;

    const WORKS: [&str; 8] = [
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
        "b1kgp4/p1p6/n4S3/1+R7/N+pS6/1N7/9/9/9 b Br3g2sn4l14p 1",
        "9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1",
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1",
        "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
    ];

    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn move_code(mv: Move) -> u64 {
        let from = mv.from.map_or(255u64, |s| s as u64);
        let drop = mv.drop_kind.map_or(255u64, |k| k as u64);
        from | ((mv.to as u64) << 8) | ((mv.promote as u64) << 16) | (drop << 24)
    }

    fn order_hash(count: usize) -> (u64, u64) {
        let mut rng = Rng::new(0x9e37_79b9_7f4a_7c15);
        let mut idx = 0usize;
        let mut board = Board::from_sfen(WORKS[0]).unwrap();
        let mut ply = 0usize;
        let mut h1 = 0xcbf2_9ce4_8422_2325u64;
        let mut h2 = 0x8422_2325_cbf2_9ce4u64;
        let mix = |h: &mut u64, v: u64| {
            *h ^= v;
            *h = h.wrapping_mul(0x100_0000_01b3);
        };
        for _ in 0..count {
            let checks = checking_moves(&board);
            mix(&mut h1, checks.len() as u64);
            mix(&mut h2, (checks.len() as u64) ^ 0x9e37_79b9_7f4a_7c15);
            for &mv in &checks {
                let c = move_code(mv);
                mix(&mut h1, c);
                mix(&mut h2, c.rotate_left(29));
            }
            let legal = legal_moves(&board);
            ply += 1;
            if legal.is_empty() || ply >= 80 {
                idx = (idx + 1) % WORKS.len();
                board = Board::from_sfen(WORKS[idx]).unwrap();
                ply = 0;
            } else {
                let mv = legal[rng.below(legal.len())];
                board = board.apply(mv);
            }
        }
        (h1, h2)
    }

    /// Order-sensitive hash of `evasion_moves` and `any_evasion` after every
    /// checking move of a deterministic walk, plus the number of replies.
    fn evasion_hash(count: usize) -> (u64, usize, usize) {
        let mut rng = Rng::new(0x9e37_79b9_7f4a_7c15);
        let (mut idx, mut ply) = (0usize, 0usize);
        let mut board = Board::from_sfen(WORKS[0]).unwrap();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| h = (h ^ v).wrapping_mul(0x100_0000_01b3);
        let (mut reals, mut inters) = (0, 0);
        for _ in 0..count {
            for mv in checking_moves(&board) {
                let next = board.apply(mv);
                let (real, inter) = evasion_moves(&next);
                mix(real.len() as u64 | (inter.len() as u64) << 16);
                mix(u64::from(any_evasion(&next)));
                for &mv in real.iter().chain(&inter) {
                    mix(move_code(mv));
                }
                reals += real.len();
                inters += inter.len();
            }
            let legal = legal_moves(&board);
            ply += 1;
            if legal.is_empty() || ply >= 80 {
                idx = (idx + 1) % WORKS.len();
                board = Board::from_sfen(WORKS[idx]).unwrap();
                ply = 0;
            } else {
                board = board.apply(legal[rng.below(legal.len())]);
            }
        }
        (h, reals, inters)
    }

    #[test]
    fn evasion_order_matches_origin_main() {
        // Computed from origin/main (014661f).
        assert_eq!(
            evasion_hash(100_000),
            (12_362_821_823_771_374_856, 790_134, 349_232)
        );
    }

    #[test]
    fn checking_moves_order_matches_origin_main_on_400k_positions() {
        let (h1, h2) = order_hash(400_000);
        // Computed from origin/main (50b2d6b) over the same deterministic
        // 400,000-position walk and checking_moves outputs.
        assert_eq!(
            (h1, h2),
            (0xade7_a1ff_4be1_a1c9u64, 0x5755_2773_7b3e_227cu64)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKS: [&str; 8] = [
        "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
        "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1",
        "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
        "b1kgp4/p1p6/n4S3/1+R7/N+pS6/1N7/9/9/9 b Br3g2sn4l14p 1",
        "9/9/9/6+P2/1R5+bn/6P2/4g1B2/6k2/4PL1Ls b R2Gg3s3n2l15p 1",
        "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
        "8+B/6l2/5p1p1/6k2/9/5PK2/9/6RLL/9 b Nrb4g4s3nl15p 1",
        "9/9/3n5/2+bl+P1p2/1spk1S3/n4N3/2r2+r3/1+B7/P2N5 b 3G2S2Lgl14p 1",
    ];

    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn walk_positions(seed: u64, max_plies: usize, count: usize, mut visit: impl FnMut(&Board)) {
        let mut rng = Rng::new(seed);
        let mut idx = 0usize;
        let mut board = Board::from_sfen(WORKS[0]).unwrap();
        let mut ply = 0usize;
        for _ in 0..count {
            visit(&board);
            let legal = legal_moves(&board);
            ply += 1;
            if legal.is_empty() || ply >= max_plies {
                idx = (idx + 1) % WORKS.len();
                board = Board::from_sfen(WORKS[idx]).unwrap();
                ply = 0;
            } else {
                let mv = legal[rng.below(legal.len())];
                board = board.apply(mv);
            }
        }
    }

    fn move_code(mv: Move) -> u64 {
        let from = mv.from.map_or(255u64, |s| s as u64);
        let drop = mv.drop_kind.map_or(255u64, |k| k as u64);
        from | ((mv.to as u64) << 8) | ((mv.promote as u64) << 16) | (drop << 24)
    }

    fn brute_counts(board: &Board, target: Square) -> [u32; 2] {
        let mut counts = [0u32; 2];
        for sq in 0..81u8 {
            if let Some(p) = board.squares[sq as usize] {
                if piece_attacks_square(board, sq, p, target) {
                    counts[p.color as usize] += 1;
                }
            }
        }
        counts
    }

    #[test]
    fn count_evasions_matches_the_generated_replies() {
        let mut checks = 0;
        walk_positions(0xC0DE, 40, 20_000, |b| {
            if b.king_sq(b.turn).is_none() || !in_check(b, b.turn) {
                return;
            }
            let (real, blocks) = evasion_moves(b);
            let mut squares: Vec<_> = blocks.iter().map(|m| m.to).collect();
            squares.sort_unstable();
            squares.dedup();
            let mut real: Vec<_> = real.iter().map(|m| (m.from, m.to)).collect();
            // Promotions are one reply.
            real.sort_unstable();
            real.dedup();
            assert_eq!(
                count_evasions(b),
                (real.len() as u32, squares.len() as u32),
                "{}",
                b.to_sfen()
            );
            checks += 1;
        });
        assert!(checks > 500, "{checks}");
    }

    #[test]
    fn count_attackers_both_matches_piece_attacks_square() {
        let mut positions = 0usize;
        walk_positions(0x1234_5678, 80, 400, |board| {
            positions += 1;
            for target in 0..81u8 {
                let got = count_attackers_both(board, target);
                let want = brute_counts(board, target);
                assert_eq!(got, want, "target={target} board={board:?}");
            }
        });
        assert_eq!(positions, 400);
    }

    #[derive(Default)]
    struct Flags {
        promotion: bool,
        discovered: bool,
        pin: bool,
        self_check: bool,
    }

    fn check_position(board: &Board, flags: &mut Flags) {
        let checks = checking_moves(board);
        let mut sorted = checks.clone();
        sorted.sort_by_key(|m| move_code(*m));
        let mut dedup = sorted.clone();
        dedup.dedup();
        assert_eq!(sorted.len(), dedup.len(), "duplicate checking moves");

        let mut legal_checks = Vec::new();
        for mv in legal_moves(board) {
            let next = board.apply(mv);
            if in_check(&next, next.turn) {
                legal_checks.push(mv);
            }
        }
        legal_checks.sort_by_key(|m| move_code(*m));
        legal_checks.dedup();
        assert_eq!(sorted, legal_checks, "checking_moves mismatch on {board:?}");

        let t = bb_tables();
        let occ_all = board.occ(Color::Black) | board.occ(Color::White);
        flags.self_check |= in_check(board, board.turn);
        flags.promotion |= checks.iter().any(|m| m.promote);
        if let Some(ksq) = board.king_sq(board.turn.opp()) {
            let (_, _, blen) = discovered_check_blockers(board, ksq, board.turn, t, occ_all);
            flags.discovered |= blen > 0;
        }
        if !in_check(board, board.turn) {
            if let Some(own_ksq) = board.king_sq(board.turn) {
                let (_, pin_len) = pinned_lines(board, own_ksq, board.turn, t, occ_all);
                flags.pin |= pin_len > 0;
            }
        }
    }

    #[test]
    fn checking_moves_match_legal_filter_and_cover_key_cases() {
        let crafted = [
            "4k4/4S4/4R4/9/9/9/9/9/K8 b - 1",
            "3k5/4P4/9/9/9/9/9/9/K8 b - 1",
            "r8/S8/K8/9/9/9/9/9/4k4 b - 1",
            "4r4/9/4K4/9/9/9/9/9/k8 b - 1",
        ];
        let mut flags = Flags::default();
        for sfen in crafted {
            let board = Board::from_sfen(sfen).unwrap();
            check_position(&board, &mut flags);
        }
        walk_positions(0xabcd_ef01, 100, 3000, |board| {
            check_position(board, &mut flags);
        });
        assert!(flags.promotion, "promotion check not covered");
        assert!(flags.discovered, "discovered check not covered");
        assert!(flags.pin, "pin position not covered");
        assert!(flags.self_check, "own-king-in-check position not covered");
    }

    #[test]
    fn attack_queries_match_the_square_walk() {
        walk_positions(0x5eed_1234, 80, 400, |board| {
            let t = bb_tables();
            for sq in 0..81u8 {
                for by in [Color::Black, Color::White] {
                    let mut want = attackers_of(board, sq, by);
                    want.sort_unstable();
                    let mut set = attackers_bb(board, t, sq, by);
                    let mut got = Vec::new();
                    while set != 0 {
                        got.push(set.trailing_zeros() as Square);
                        set &= set - 1;
                    }
                    assert_eq!(got, want, "sq={sq} by={by:?} {board:?}");
                    assert_eq!(
                        attacked_under(board, t, sq, by, board.occ_all()),
                        !want.is_empty()
                    );
                }
                let attacked = attack_set(board, sq);
                for to in 0..81u8 {
                    let want = board.squares[sq as usize]
                        .is_some_and(|p| piece_attacks_square(board, sq, p, to));
                    assert_eq!(attacked >> to & 1 != 0, want, "{sq}->{to} {board:?}");
                }
            }
        });
    }

    #[test]
    fn evasions_match_the_legal_filter() {
        let (mut mates, mut blocks) = (0, 0);
        walk_positions(0x0bad_cafe, 80, 3000, |board| {
            for mv in checking_moves(board) {
                let next = board.apply(mv);
                let (mut got, inter) = evasion_moves(&next);
                blocks += inter.len();
                got.extend(inter);
                got.sort_by_key(|&m| move_code(m));
                let mut want = legal_moves(&next);
                want.sort_by_key(|&m| move_code(m));
                assert_eq!(got, want, "{next:?}");
                assert_eq!(any_evasion(&next), !want.is_empty());
                mates += usize::from(want.is_empty());
            }
        });
        assert!(mates > 0 && blocks > 0, "mates={mates} blocks={blocks}");
    }

    #[test]
    fn contact_mate_finds_every_near_mate() {
        let (mut found, mut none) = (0, 0);
        let mut look = |board: &Board| {
            let Some(ksq) = board.king_sq(board.turn.opp()) else {
                return;
            };
            if in_check(board, board.turn.opp()) {
                return;
            }
            let near = |to: Square| {
                let df = (file_of(to) - file_of(ksq)).abs();
                let dr = rank_of(to) - rank_of(ksq);
                let jump = if board.turn == Color::Black { 2 } else { -2 };
                df.max(dr.abs()) == 1 || (df, dr) == (1, jump)
            };
            let mates: Vec<Move> = checking_moves(board)
                .into_iter()
                .filter(|&m| near(m.to) && m.drop_kind != Some(PieceKind::Pawn))
                .filter(|&m| !any_evasion(&board.apply(m)))
                .collect();
            let mut work = board.clone();
            let got = contact_mate(&mut work);
            assert_eq!(work.to_sfen(), board.to_sfen());
            match got {
                Some(m) => assert!(mates.contains(&m), "{m:?} {}", board.to_sfen()),
                None => assert!(mates.is_empty(), "{mates:?} {}", board.to_sfen()),
            }
            found += usize::from(got.is_some());
            none += usize::from(got.is_none());
        };
        walk_positions(0x1a7e_0001, 80, 60_000, |board| {
            look(board);
            // The same position with more to drop.
            let mut armed = board.clone();
            *armed.hand_mut(armed.turn) = [1; 7];
            look(&armed);
        });
        assert!(found > 1000 && none > 1000, "{found} {none}");
    }

    #[test]
    fn droppable_kinds_match_generated_drops() {
        // With one of every kind in hand, the kinds that could be dropped
        // are the kinds that are.
        let kinds = |moves: &[Move]| {
            moves
                .iter()
                .filter(|m| m.from.is_none())
                .fold(0u8, |k, m| k | 1 << m.drop_kind.unwrap() as usize)
        };
        const PAWN: u8 = 1;
        let mut seen = 0;
        walk_positions(0x00c0_ffee, 80, 2000, |board| {
            let mut armed = board.clone();
            *armed.hand_mut(armed.turn) = [1; 7];
            if in_check(&armed, armed.turn) {
                let got = interposition_drop_kinds(&armed);
                // Uchifuzume can still rule out the pawn.
                let made = kinds(&evasion_moves(&armed).1);
                assert_eq!(got & !PAWN, made & !PAWN, "{armed:?}");
                assert_eq!(made & !got, 0);
                seen += 1;
            } else if !in_check(&armed, armed.turn.opp()) {
                let got = check_drop_kinds(&armed);
                let made = kinds(&checking_moves(&armed));
                assert_eq!(got & !PAWN, made & !PAWN, "{armed:?}");
                assert_eq!(made & !got, 0);
            }
            for hk in HandKind::ALL {
                let bit = 1 << hk as usize;
                assert_eq!(
                    can_drop_interposition_of_kind(&armed, hk),
                    interposition_drop_kinds(&armed) & bit != 0
                );
                assert_eq!(
                    can_drop_check_of_kind(&armed, hk),
                    check_drop_kinds(&armed) & bit != 0
                );
            }
        });
        assert!(seen > 0);
    }

    #[test]
    fn move_ordering_matches_the_tuple_keys() {
        use crate::dfpn::{build_delayed_evasions, order_checking_moves};
        let far = |a: Square, b: Square| {
            (file_of(a) - file_of(b))
                .abs()
                .max((rank_of(a) - rank_of(b)).abs())
        };
        walk_positions(0x7e57_0001, 80, 2000, |board| {
            let Some(ksq) = board.king_sq(board.turn.opp()) else {
                return;
            };
            let mut got = checking_moves(board);
            let mut want = got.clone();
            order_checking_moves(board, &mut got);
            want.sort_by_key(|mv| {
                let drop = match mv.drop_kind {
                    None => 0,
                    Some(PieceKind::Gold | PieceKind::Silver) => 1,
                    Some(PieceKind::Rook | PieceKind::Bishop) => 2,
                    Some(_) => 3,
                };
                let dist = far(mv.to, ksq);
                let quiet = board.squares[mv.to as usize].is_none();
                (dist > 1, quiet, dist, !mv.promote, drop)
            });
            assert_eq!(got, want, "{board:?}");
            for mv in want {
                let next = board.apply(mv);
                let (real, mut inter) = evasion_moves(&next);
                let (got, awake) = build_delayed_evasions(&next, real.clone(), inter.clone());
                if inter.len() > 1 {
                    let own = next.king_sq(next.turn).unwrap();
                    inter.sort_by_key(|mv| {
                        // Hand kinds in order of value; board moves last.
                        let rank = mv
                            .drop_kind
                            .and_then(PieceKind::as_hand_kind)
                            .map_or(7, |hk| hk as usize);
                        (mv.from.is_none(), far(mv.to, own), mv.to, rank, !mv.promote)
                    });
                }
                let (mut first, mut later) = (real, Vec::new());
                let start = first.len();
                for mv in inter {
                    let repeated = first[start..]
                        .iter()
                        .any(|m| m.from == mv.from && m.to == mv.to);
                    if repeated {
                        later.push(mv);
                    } else {
                        first.push(mv);
                    }
                }
                assert_eq!(awake, first.len());
                first.extend(later);
                assert_eq!(got, first, "{next:?}");
            }
        });
    }
}
