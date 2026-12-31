//! Memory of winning checks.
//!
//! Positions that differ only far from the king are usually won by the same
//! check. Whenever the proof search wins a position it records the check here
//! under what stood around the king, and positions with the same surroundings
//! try that check first. A recalled check is only a suggestion: a mate built
//! from it answers every reply like any other.

use crate::board::{piece_key, Board, Move};
use crate::movegen::adjacent_squares;
use crate::piece::PieceKind;
use crate::tt_dfpn::prefetch;

/// Checks kept for each kind of surroundings.
const KEPT: usize = 4;
const MAX_BITS: u32 = 18;

/// A check without its origin: target square, piece, promotion, drop. Zero
/// stands for none.
type Check = u16;

/// Where the checks of one position are kept, from the closest match to the
/// loosest: 5x5 squares with the kinds in hand, 5x5 squares, 3x3 squares with
/// the kinds in hand.
pub(crate) type Surroundings = [u32; 3];

pub(crate) struct CheckMemory {
    /// The latest checks first.
    slots: Vec<[Check; KEPT]>,
    shift: u32,
}

/// The checks worth trying in a position, the likeliest first.
#[derive(Clone, Copy, Default)]
pub(crate) struct Recalled {
    checks: [Check; KEPT],
    len: usize,
    /// Some check won in the closest surroundings.
    pub(crate) close: bool,
}

impl Recalled {
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn checks(&self) -> &[Check] {
        &self.checks[..self.len]
    }

    #[inline]
    pub(crate) fn contains(&self, board: &Board, mv: Move) -> bool {
        self.len != 0 && self.checks().contains(&check_code(board, mv))
    }
}

/// The squares at most two files and two ranks away, and the square itself.
static WITHIN_TWO: [u128; 81] = {
    let mut table = [0u128; 81];
    let mut a = 0usize;
    while a < 81 {
        let mut b = 0usize;
        while b < 81 {
            if (a % 9).abs_diff(b % 9) <= 2 && (a / 9).abs_diff(b / 9) <= 2 {
                table[a] |= 1 << b;
            }
            b += 1;
        }
        a += 1;
    }
    table
};

/// The code of the check `mv` in `board`.
#[inline]
pub(crate) fn check_code(board: &Board, mv: Move) -> Check {
    let moved = mv
        .from
        .and_then(|from| board.squares[from as usize])
        .map(|p| p.kind);
    let kind = mv.drop_kind.or(moved).unwrap_or(PieceKind::King);
    1 << 15
        | u16::from(mv.from.is_none()) << 12
        | u16::from(mv.promote) << 11
        | (kind as u16) << 7
        | u16::from(mv.to)
}

impl CheckMemory {
    /// A memory in proportion to a table of `mb` megabytes, 2 MB at most.
    pub(crate) fn with_mb(mb: usize) -> Self {
        let bits = mb.clamp(1, 64).ilog2() + 12;
        debug_assert!(bits <= MAX_BITS);
        Self {
            slots: vec![[0; KEPT]; 1 << bits],
            shift: 64 - bits,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.slots.fill([0; KEPT]);
    }

    /// The surroundings of the king the side to move attacks.
    #[inline]
    pub(crate) fn surroundings(&self, board: &Board) -> Option<Surroundings> {
        let king = board.king_sq(board.turn.opp())?;
        let near = adjacent_squares(king) | 1 << king;
        let (mut wide_key, mut near_key) = (0, 0);
        let mut squares = board.occ_all() & WITHIN_TWO[king as usize];
        while squares != 0 {
            let sq = squares.trailing_zeros() as u8;
            squares &= squares - 1;
            if let Some(piece) = board.squares[sq as usize] {
                let key = piece_key(piece, sq);
                wide_key ^= key;
                if near >> sq & 1 != 0 {
                    near_key ^= key;
                }
            }
        }
        let kinds = board
            .hand(board.turn)
            .iter()
            .fold(1u64, |bits, &n| bits << 1 | u64::from(n > 0));
        let slot = |key: u64| (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as u32;
        Some([
            slot(wide_key ^ kinds << 32),
            slot(wide_key),
            slot(near_key ^ kinds << 32 ^ 1),
        ])
    }

    pub(crate) fn remember(&mut self, at: &Surroundings, check: Check) {
        for &slot in at {
            let kept = &mut self.slots[slot as usize];
            let old = kept.iter().position(|&c| c == check).unwrap_or(KEPT - 1);
            kept.copy_within(..old, 1);
            kept[0] = check;
        }
    }

    /// Hint what [`Self::recall`] reads into the cache.
    #[inline]
    pub(crate) fn prefetch(&self, at: &Surroundings) {
        for &slot in at {
            prefetch((&raw const self.slots[slot as usize]).cast());
        }
    }

    #[inline]
    pub(crate) fn recall(&self, at: &Surroundings) -> Recalled {
        let mut out = Recalled::default();
        for (i, &slot) in at.iter().enumerate() {
            if out.len == KEPT {
                break;
            }
            let kept = &self.slots[slot as usize];
            out.close |= i == 0 && kept[0] != 0;
            for &check in kept {
                if check == 0 || out.len == KEPT {
                    break;
                }
                if !out.checks().contains(&check) {
                    out.checks[out.len] = check;
                    out.len += 1;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(memory: &CheckMemory, sfen: &str) -> Surroundings {
        memory
            .surroundings(&Board::from_sfen(sfen).unwrap())
            .unwrap()
    }

    #[test]
    fn far_pieces_do_not_matter_and_near_ones_do() {
        let memory = CheckMemory::with_mb(64);
        let base = at(&memory, "4k4/9/4G4/9/9/9/9/9/9 b GP 1");
        let far = at(&memory, "4k4/9/4G4/9/9/9/9/9/R8 b GP 1");
        assert_eq!(base, far);

        // Two ranks away the wide surroundings change, the near ones do not.
        let two = at(&memory, "4k4/9/3PG4/9/9/9/9/9/9 b GP 1");
        assert_ne!(base[..2], two[..2]);
        assert_eq!(base[2], two[2]);

        // Another pawn is the same kinds in hand, no gold is not.
        let more = at(&memory, "4k4/9/4G4/9/9/9/9/9/9 b G2P 1");
        assert_eq!(base, more);
        let fewer = at(&memory, "4k4/9/4G4/9/9/9/9/9/9 b P 1");
        assert_ne!(base[0], fewer[0]);
        assert_eq!(base[1], fewer[1]);
        assert_ne!(base[2], fewer[2]);
    }

    #[test]
    fn surroundings_stop_at_the_edge() {
        let memory = CheckMemory::with_mb(64);
        // 1a: two files and two ranks towards the middle, nothing beyond.
        let corner = at(&memory, "8k/9/9/9/9/9/9/9/9 b G 1");
        let wrapped = at(&memory, "8k/G8/G8/9/9/9/9/9/9 b G 1");
        assert_eq!(corner, wrapped);
    }

    #[test]
    fn the_latest_checks_come_first_without_repeats() {
        let mut memory = CheckMemory::with_mb(1);
        let board = Board::from_sfen("4k4/9/4G4/9/9/9/9/9/9 b G2P 1").unwrap();
        let at = memory.surroundings(&board).unwrap();
        assert!(memory.recall(&at).is_empty());
        for check in [11, 12, 13, 14, 15, 12] {
            memory.remember(&at, check);
        }
        let recalled = memory.recall(&at);
        assert_eq!(recalled.checks(), [12, 15, 14, 13]);
        assert!(recalled.close);

        memory.clear();
        assert!(memory.recall(&at).is_empty());
    }

    #[test]
    fn codes_tell_drops_promotions_and_pieces_apart() {
        let board = Board::from_sfen("4k4/9/3SG4/9/9/9/9/9/9 b GS 1").unwrap();
        let codes: Vec<Check> = ["G*5b", "S*5b", "5c5b", "6c5b", "6c5b+"]
            .iter()
            .map(|m| check_code(&board, Move::from_usi(m).unwrap()))
            .collect();
        for (i, a) in codes.iter().enumerate() {
            assert_ne!(*a, 0);
            assert!(!codes[..i].contains(a));
        }
    }
}
