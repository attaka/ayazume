//! Stack-based df-pn+ engine backed by a fixed-memory 8-way associative
//! transposition table (`TtTable`) with 128-bit board keys, bit-packed
//! bi-directional hand dominance (proof & disproof hands with `def_cap` /
//! `atk_cap` upward generalization), horizontal mirror symmetry pruning,
//! zero-clone `make_move`/`unmake_move` search, O(1) static df-pn+ + 1-ply
//! mate detection, and delayed interposition chains (Phase T-3 + T-4).
//!
//! Two things keep long mates within reach:
//!
//! - A check that won once is remembered with the surroundings of the king
//!   ([`CheckMemory`]). When one reply to a check has been refuted, the other
//!   replies are first met with remembered checks alone
//!   (`TtSolver::recall`), so only what is new about them is searched.
//! - A line that comes back to a board it has passed is settled at once
//!   (`TtSolver::circle`): it is lost if the attacker gained no piece on the
//!   way and won if they did. Such a result rests on the earlier position
//!   ([`Anchor`]) and enters the table only when that position is settled.

use crate::board::{Board, Move, Square};
use crate::check_memory::{check_code, CheckMemory, Recalled, Surroundings};
use crate::control::{Control, StopReason};
use crate::dfpn::{append_delayed_evasions, order_checking_moves, sat_add, INF};
use crate::movegen::{
    adjacent_squares, any_evasion, attack_set, can_drop_interposition_of_kind, check_drop_kinds,
    checking_moves, checking_moves_into, contact_mate, count_attackers_both, count_evasions,
    evasion_moves, evasion_moves_into, interposition_drop_kinds, is_mated, CheckView,
};
use crate::piece::{Color, HandKind, Piece, PieceKind};
use crate::proof::{
    hands_within_standard_bounds, BoardCoreKey, ExactBoardKey, KeyMap, KeySet, ProofDag, ProofId,
    StrictHandEnvelope,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

const EST_CLAMP: u32 = 1_000_000;
/// What one more unsettled child adds to a proof or disproof number. The
/// estimates of unseen positions differ by fractions of it.
const UNIT: u32 = 8;
/// Attacker nodes a first visit may spend on remembered checks.
const FIRST_RECALL: i64 = 19;
/// A refuted reply that took this many visits is worth trying its checks on
/// the other replies.
const RECALL_AFTER: u64 = 8;
/// The least number of attacker nodes for that, per reply.
const MIN_RECALL: i64 = 16;
pub(crate) const MAX_HAND: [u8; 7] = [18, 4, 4, 4, 4, 2, 2];

/// Visits a check of the first position may take before they count against
/// it. From then on, twice as many cost it as much as one more unsettled
/// reply. If the search has gone wrong at the first move, all its visits go
/// there otherwise: what it finds later fits in with what it has.
const FIRST_TURN: u64 = 1 << 17;
/// The least number of visits in one go.
const MIN_TURN: u64 = 32;

/// How far a threshold exceeds `value`, which it has to pass. The values of
/// moves that lead back to each other rise together for as long as nothing
/// else decides them. In steps of one size this would take forever.
#[inline]
fn step(value: u32) -> u32 {
    (UNIT / 2).max(value / 64)
}

/// Visits after which another check costs something, see [`fee`]. Searches
/// that are over by then seldom need it, and it slows them down.
const FEE_AFTER: u64 = 1 << 22;

/// What it costs to go on with another check at an attacker node: 1 at every
/// eighth position. A line of checks that leave one reply each would cost
/// nothing otherwise, and the search could follow it for thousands of plies.
#[inline]
fn fee(board_hash: u64) -> u32 {
    u32::from((board_hash >> 24).is_multiple_of(8))
}

/// Maximum recursion depth (in AND/OR node levels) for certificate
/// extraction (`extract_rec` / `extract_disproof_rec`). Extraction is
/// part of the certification boundary: it must fail (`None` / `false`,
/// which callers map to `Unknown`), never crash the process. Without
/// a cap, a strategy search on a position whose raw verdict was wrong
/// dives along simple paths longer than the thread stack holds
/// (adversarial review finding F1: stack overflow aborting the
/// process at a 600k step budget on a 4 MiB stack, and at 1M steps
/// on an 8 MiB stack). 2048 levels cover the 1525-ply Mikrokosmos
/// class of proofs with margin (depth counts plies from the root;
/// the deepest admitted frame is depth 2048). Measured post-fix
/// stack use for a capped dive is between 1 and 2 MiB (clean
/// failure at 2 MiB, overflow at 1 MiB), so extraction is safe on
/// standard Rust thread stacks (>= 2 MiB) but not on 1 MiB stacks.
/// Extraction failure only loses completeness; soundness is gated
/// by the independent verifiers, never by extraction success.
const MAX_EXTRACT_DEPTH: usize = 2048;
/// Visits one extraction may spend on finding again what the table lost, and
/// how many of them on one node.
const REPROVE_VISITS: (u64, u64) = (6_000_000, 2_000_000);

/// Default maximum recursion depth (in AND/OR node levels) for `TtSolver`
/// search (`search_node`), including combined `(extract_rec + search_node)`
/// depth during on-demand re-proving. Matches `MAX_EXTRACT_DEPTH` (2048) and
/// `MIN_DIST_MAX` (2047), covering 1525-ply Mikrokosmos-class proofs with
/// margin while preventing stack overflow on pathological deep dives.
/// Reaching this limit unconditionally sets `aborted` (and `depth_limited`)
/// and unwinds without TT writes so the verdict degrades safely to `Unknown`.
pub const DEFAULT_MAX_SEARCH_DEPTH: usize = 2048;

/// Hard upper bound enforced by [`TtSolver::set_max_search_depth`].
///
/// Matches [`DEFAULT_MAX_SEARCH_DEPTH`], `MAX_EXTRACT_DEPTH` (2048), and
/// `MIN_DIST_MAX` (2047): stack safety on 2 MiB worker threads and proof
/// extraction compatibility are only verified up to this bound, so callers
/// cannot raise the search depth limit above it (e.g. via `usize::MAX`) and
/// disable stack-overflow protection.
pub const MAX_SEARCH_DEPTH_CAP: usize = DEFAULT_MAX_SEARCH_DEPTH;

// Bit-packed hand layout inside `u32` (values 0..=MAX_HAND[k], separated by 1
// zero guard bit above each field so subtraction borrow propagation detects any
// componentwise `<` via `(a.wrapping_sub(b) & HAND_BORROW_MASK) != 0`).
const HAND_SHIFTS: [u32; 7] = [0, 6, 10, 14, 18, 22, 25];
const HAND_MASKS: [u8; 7] = [31, 7, 7, 7, 7, 3, 3];
const HAND_BORROW_MASK: u32 =
    (1 << 5) | (1 << 9) | (1 << 13) | (1 << 17) | (1 << 21) | (1 << 24) | (1 << 27);

/// Hint the cache line at `ptr` into the cache.
#[inline(always)]
pub fn prefetch(ptr: *const u8) {
    // SAFETY: a prefetch is only a hint; it reads and writes nothing.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!(
            "prfm pldl1keep, [{p}]",
            p = in(reg) ptr,
            options(nostack, readonly, preserves_flags),
        );
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!(
            "prefetcht0 [{p}]",
            p = in(reg) ptr,
            options(nostack, readonly, preserves_flags),
        );
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    let _ = ptr;
}

/// `len` times what `value` gives, to be read at random: on Linux the memory
/// asks for huge pages, which make such reads faster.
fn filled_with<T>(len: usize, value: impl FnMut() -> T) -> Vec<T> {
    let mut table = Vec::<T>::with_capacity(len);
    #[cfg(target_os = "linux")]
    {
        use std::ffi::{c_int, c_void};
        unsafe extern "C" {
            fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
        }
        const MADV_HUGEPAGE: c_int = 14;
        const HUGE_PAGE: usize = 2 << 20;
        let start = table.as_mut_ptr().cast::<u8>();
        let skipped = start.align_offset(HUGE_PAGE);
        let bytes = (len * size_of::<T>()).saturating_sub(skipped) / HUGE_PAGE * HUGE_PAGE;
        if bytes > 0 {
            // SAFETY: these bytes belong to the vector, and the advice changes
            // none of them. If the system refuses it, nothing is lost.
            unsafe { madvise(start.wrapping_add(skipped).cast(), bytes, MADV_HUGEPAGE) };
        }
    }
    table.resize_with(len, value);
    table
}

#[inline]
pub fn pack_hand(h: &[u8; 7]) -> u32 {
    let mut v = 0u32;
    let mut k = 0;
    while k < 7 {
        let clamped = if h[k] > HAND_MASKS[k] {
            HAND_MASKS[k]
        } else {
            h[k]
        };
        v |= u32::from(clamped) << HAND_SHIFTS[k];
        k += 1;
    }
    v
}

#[inline]
pub fn unpack_hand(v: u32) -> [u8; 7] {
    let mut out = [0u8; 7];
    let mut k = 0;
    while k < 7 {
        out[k] = ((v >> HAND_SHIFTS[k]) as u8) & HAND_MASKS[k];
        k += 1;
    }
    out
}

/// True iff `a[k] >= b[k]` for all 7 hand piece kinds in O(1).
#[inline]
pub fn hand_geq(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) & HAND_BORROW_MASK) == 0
}

/// Attacker and defender hand bounds, both packed.
type HandPair = (u32, u32);

const PACKED_NO_HAND: u32 = 0;
/// `pack_hand(&MAX_HAND)`.
const PACKED_MAX_HAND: u32 = {
    let mut v = 0;
    let mut k = 0;
    while k < 7 {
        v |= (MAX_HAND[k] as u32) << HAND_SHIFTS[k];
        k += 1;
    }
    v
};

/// All bits of the fields in which `a` is at least `b`.
#[inline]
fn packed_geq_fields(a: u32, b: u32) -> u32 {
    const FIVE: u32 = 1 << 5;
    const THREE: u32 = (1 << 9) | (1 << 13) | (1 << 17) | (1 << 21);
    const TWO: u32 = (1 << 24) | (1 << 27);
    // The guard bit above a field survives the subtraction iff a >= b
    // there. Subtracting the field's lowest bit from it fills the field.
    let guard = ((a | HAND_BORROW_MASK) - b) & HAND_BORROW_MASK;
    guard - (((guard & FIVE) >> 5) | ((guard & THREE) >> 3) | ((guard & TWO) >> 2))
}

/// How many pieces a hand has.
fn packed_count(bits: u32) -> u32 {
    unpack_hand(bits).iter().map(|&n| u32::from(n)).sum()
}

/// Componentwise maximum.
#[inline]
fn packed_max(a: u32, b: u32) -> u32 {
    let ge = packed_geq_fields(a, b);
    (a & ge) | (b & !ge)
}

/// Componentwise minimum.
#[inline]
fn packed_min(a: u32, b: u32) -> u32 {
    let ge = packed_geq_fields(a, b);
    (b & ge) | (a & !ge)
}

/// `bits`, with `if_open` in each field that is empty in `cur` and whose
/// kind is in `kinds` (bit `hk as usize`).
#[inline]
fn packed_set_open(bits: u32, cur: u32, kinds: u8, if_open: u32) -> u32 {
    let mut open = 0;
    for k in 0..7 {
        let field = u32::from(HAND_MASKS[k]) << HAND_SHIFTS[k];
        if kinds >> k & 1 != 0 && cur & field == 0 {
            open |= field;
        }
    }
    (bits & !open) | (if_open & open)
}

/// Packed form of [`adjust_atk_hand_back_or`] and
/// [`adjust_def_hand_back_and`], which are the same function.
#[inline]
fn adjust_packed_hand_back(bits: u32, mv: Move, captured: Option<Piece>) -> u32 {
    let kind = if mv.from.is_none() {
        mv.drop_kind
    } else {
        captured.map(|p| p.kind)
    };
    let Some(hk) = kind.and_then(PieceKind::as_hand_kind) else {
        return bits;
    };
    let k = hk as usize;
    let have = (bits >> HAND_SHIFTS[k]) & u32::from(HAND_MASKS[k]);
    let one = 1 << HAND_SHIFTS[k];
    if mv.from.is_none() {
        if have < u32::from(MAX_HAND[k]) {
            return bits + one;
        }
    } else if have > 0 {
        return bits - one;
    }
    bits
}

#[inline]
fn hand_kind_index(hk: HandKind) -> usize {
    hk as usize
}

/// Adjust a packed hand for the mover side after playing `mv`: a drop
/// decrements the dropped kind, a capture increments the captured kind.
/// Ported from the Stage 6 tt_dfpn for the BoundedTtDfpn table.
#[inline]
pub(crate) fn adjust_packed_hand_forward(bits: u32, mv: Move, captured: Option<Piece>) -> u32 {
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hk as usize;
            let shift = HAND_SHIFTS[idx];
            let mask = u32::from(HAND_MASKS[idx]);
            if ((bits >> shift) & mask) > 0 {
                return bits - (1u32 << shift);
            }
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hk as usize;
            let shift = HAND_SHIFTS[idx];
            let mask = u32::from(HAND_MASKS[idx]);
            if ((bits >> shift) & mask) < mask {
                return bits + (1u32 << shift);
            }
        }
    }
    bits
}

/// Pack a `Move` into `u16` (`0` means `None`).
/// Bits `0..7`: `to` (0..81), `7..14`: `from` (0..81) or `81 + drop_hk`,
/// `14`: promote, `15`: valid (`1`).
#[inline]
pub(crate) fn pack_move(mv: Option<Move>) -> u16 {
    let Some(m) = mv else {
        return 0;
    };
    let to = u16::from(m.to) & 0x7F;
    let from_field = match m.from {
        Some(f) => u16::from(f) & 0x7F,
        None => {
            let hk = m
                .drop_kind
                .and_then(|k| k.as_hand_kind())
                .map_or(0, hand_kind_index);
            81 + hk as u16
        }
    };
    let prom = u16::from(m.promote) << 14;
    (1u16 << 15) | prom | (from_field << 7) | to
}

#[inline]
pub(crate) fn unpack_move(raw: u16) -> Option<Move> {
    if (raw & (1u16 << 15)) == 0 {
        return None;
    }
    let to = (raw & 0x7F) as Square;
    if to >= 81 {
        return None;
    }
    let from_field = (raw >> 7) & 0x7F;
    let promote = ((raw >> 14) & 1) != 0;
    if from_field < 81 {
        Some(Move {
            from: Some(from_field as Square),
            to,
            promote,
            drop_kind: None,
        })
    } else {
        let idx = (from_field - 81) as usize;
        let hk = HandKind::ALL.get(idx)?;
        Some(Move {
            from: None,
            to,
            promote: false,
            drop_kind: Some(hk.to_piece_kind()),
        })
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct TtEntry {
    key_lo: u64,
    key_hi: u64,
    hand_atk: u32,
    hand_def: u32,
    pn: u32,
    dn: u32,
    amount: u32,
    meta: u32,
}

const META_VALID: u32 = 1;
const META_IS_OR: u32 = 1 << 1;
const META_GEN_SHIFT: u32 = 2;
const META_GEN_MASK: u32 = 0xFF << META_GEN_SHIFT;
const META_MV_SHIFT: u32 = 16;
/// `TtEntry::dn` of a proven entry holds the packed [`Plies`] of the proof.
/// Low 21 bits of `TtEntry::amount` store subtree visit count (clamped to
/// `AMOUNT_MASK` = 2,097,151); high 11 bits store Kishimoto TCA `min_dist`
/// (minimum distance from root, 0..=2047, covering 1525-ply Mikrokosmos).
const AMOUNT_MASK: u32 = (1 << 21) - 1;
const MIN_DIST_SHIFT: u32 = 21;
const MIN_DIST_MAX: u16 = 0x7FF;

pub(crate) fn env_flag_default_on(name: &str) -> bool {
    std::env::var(name)
        .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
        .unwrap_or(true)
}

impl TtEntry {
    #[inline]
    fn valid(self) -> bool {
        (self.meta & META_VALID) != 0
    }

    #[inline]
    fn is_or(self) -> bool {
        (self.meta & META_IS_OR) != 0
    }

    #[inline]
    fn generation(self) -> u8 {
        ((self.meta & META_GEN_MASK) >> META_GEN_SHIFT) as u8
    }

    #[inline]
    fn best_mv(self) -> Option<Move> {
        unpack_move((self.meta >> META_MV_SHIFT) as u16)
    }

    #[inline]
    fn amount_val(self) -> u32 {
        self.amount & AMOUNT_MASK
    }

    #[inline]
    fn min_dist(self) -> u16 {
        ((self.amount >> MIN_DIST_SHIFT) & u32::from(MIN_DIST_MAX)) as u16
    }

    /// The proof of a proven entry.
    #[inline]
    fn win(self) -> Win {
        Win {
            hands: (self.hand_atk, self.hand_def),
            plies: Plies::unpack(self.dn),
            open: 0,
        }
    }

    #[inline]
    fn pack_amount_dist(amount: u32, min_dist: u16) -> u32 {
        amount.min(AMOUNT_MASK) | (u32::from(min_dist.min(MIN_DIST_MAX)) << MIN_DIST_SHIFT)
    }

    fn pack_meta(is_or: bool, generation: u8, best_mv: Option<Move>) -> u32 {
        META_VALID
            | (u32::from(is_or) << 1)
            | (u32::from(generation) << META_GEN_SHIFT)
            | (u32::from(pack_move(best_mv)) << META_MV_SHIFT)
    }
}

/// The most plies a proof takes: `most` if the attacker holds no more than
/// it asks for, and `fewer` less for each piece beyond that.
///
/// This is a bound on the real number of moves, circles included. So it
/// falls with every move of a proof the table has in full, and following
/// the shortest proof never leads back to a position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Plies {
    most: u32,
    fewer: u32,
}

impl Plies {
    /// Also stands for any proof too long to count.
    const LONGEST: u32 = (1 << 20) - 1;
    const STEEPEST: u32 = (1 << 11) - 1;
    /// More pieces than anyone can win.
    const PIECES: u32 = 38;

    /// The plies of a proof whose first move leads to one of `most` plies.
    fn before(most: u32) -> Plies {
        Plies {
            most: (most + 1).min(Self::LONGEST),
            fewer: 0,
        }
    }

    /// As `dn` of a proven entry, never 0.
    fn pack(self) -> u32 {
        1 << 31 | self.fewer.min(Self::STEEPEST) << 20 | self.most.min(Self::LONGEST)
    }

    fn unpack(dn: u32) -> Plies {
        if dn >> 31 == 0 {
            return Plies {
                most: Self::LONGEST,
                fewer: 0,
            };
        }
        Plies {
            most: dn & Self::LONGEST,
            fewer: dn >> 20 & Self::STEEPEST,
        }
    }

    /// The plies with `extra` pieces more than the proof asks for.
    fn with(self, extra: u32) -> i64 {
        i64::from(self.most) - i64::from(self.fewer) * i64::from(extra)
    }

    /// Whether a proof that asks for the hand `need` takes no longer than
    /// `other`, which asks for `other_need`, with any hand from `from` on.
    fn within(self, need: u32, other: Plies, other_need: u32, from: u32) -> bool {
        if self.fewer == 0 && other.fewer == 0 {
            return self.most <= other.most;
        }
        let from = packed_count(from);
        let (extra, other_extra) = (from - packed_count(need), from - packed_count(other_need));
        [0, Self::PIECES]
            .into_iter()
            .all(|more| self.with(extra + more) <= other.with(other_extra + more))
    }
}

/// A proof as its parent sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Win {
    /// The least attacker's and the largest defender's hand it works with.
    hands: HandPair,
    /// Of a proof that goes back to the current line, only what its settled
    /// parts take: the largest `most` and the largest `fewer` among them.
    plies: Plies,
    /// Of such a proof, the plies to the farthest of its ends, which are
    /// settled positions and those that go back.
    open: u32,
}

impl Win {
    /// The most plies when the attacker holds `atk`.
    fn plies_with(&self, atk: u32) -> i64 {
        if self.plies.fewer == 0 {
            return i64::from(self.plies.most);
        }
        self.plies
            .with(packed_count(atk) - packed_count(self.hands.0))
    }
}

/// The plies of the positions of a proof that goes back to its root and to
/// others in it, once the root is won for good. Each time around, the
/// attacker wins a piece, which can happen [`Plies::PIECES`] times.
#[derive(Clone, Copy)]
struct Circles {
    /// The most plies from the root with the hand it was searched with.
    most: u32,
    fewer: u32,
    /// What the attacker may have less of than in the search, packed.
    spare: u32,
}

impl Circles {
    /// `win` is the root's, as if it still went back to the line, and `atk`
    /// and `def` are the hands it was searched with.
    fn new(win: &Win, atk: u32, def: u32) -> Self {
        // No way around is longer than `open`, so the plies saved by a piece
        // make up for starting anew.
        let fewer = win.open.max(win.plies.fewer).min(Plies::STEEPEST);
        Circles {
            most: Plies::PIECES * fewer + win.open + win.plies.most,
            fewer,
            spare: packed_min(atk - win.hands.0, win.hands.1 - def),
        }
    }

    /// The plies from a position `depth` moves below the root that asks for
    /// `less` pieces less than the attacker held there in the search.
    fn plies(&self, depth: u32, less: u32) -> Plies {
        Plies {
            most: (self.most + self.fewer * less - depth).min(Plies::LONGEST),
            fewer: self.fewer,
        }
    }
}

enum LookupHit {
    Proven {
        win: Win,
        best_mv: Option<Move>,
        via_dom: bool,
    },
    Disproven {
        atk_cap: u32,
        def_need: u32,
        via_dom: bool,
    },
    Exact {
        pn: u32,
        dn: u32,
        best_mv: Option<Move>,
        min_dist: u16,
        /// The most visits one search of the position has taken.
        amount: u32,
    },
    Miss {
        /// The largest proof number of the same board with at least the
        /// attacker's pieces. Fewer pieces do not make the mate easier.
        floor: u32,
    },
}

const CLUSTER_WAYS: usize = 8;
const RECENT_BASE: usize = 64;
type Cluster = [Way; CLUSTER_WAYS];

const TAG_VALID: u16 = 1 << 15;
const TAG_IS_OR: u16 = 1 << 14;
/// In the first tag of a cluster: some of what belongs here or before went on
/// to the next cluster. All positions of one board belong to one cluster, and
/// long mates meet the same board with dozens of hands.
const TAG_ON: u16 = 1 << 13;
/// How many clusters in a row may hold what belongs to the first of them.
const MOST_CLUSTERS: usize = 8;
/// Clusters that share a lock. Nothing goes on beyond them.
const REGION: usize = 64;
const LOCKS: usize = 1024;

/// Small per-way fingerprint stored in a side array so a lookup scans 16
/// bytes of tags before touching any 40-byte entry. A tag match is still
/// verified against the full key in the entry, so collisions only cost an
/// extra entry load.
#[inline(always)]
fn cluster_tag(key_lo: u64, key_hi: u64, is_or: bool) -> u16 {
    let fp = ((key_lo >> 32) ^ (key_hi >> 32) ^ (key_hi >> 16)) as u16 & 0x1FFF;
    TAG_VALID | if is_or { TAG_IS_OR } else { 0 } | fp
}

/// The tags of a cluster, four to a word. Whoever holds the region's lock
/// changes them, and anyone may read them at any time: a lookup that finds no
/// match needs no lock.
#[derive(Default)]
struct Tags([AtomicU64; CLUSTER_WAYS / 4]);

impl Tags {
    const EACH: u64 = 0x0001_0001_0001_0001;

    fn get(&self, way: usize) -> u16 {
        (self.0[way / 4].load(Ordering::Relaxed) >> (way % 4 * 16)) as u16
    }

    /// Only for the holder of the lock.
    fn set(&self, way: usize, tag: u16) {
        let (word, shift) = (&self.0[way / 4], way % 4 * 16);
        let others = word.load(Ordering::Relaxed) & !(0xFFFF << shift);
        word.store(others | u64::from(tag) << shift, Ordering::Relaxed);
    }

    /// Put `tag` on a way, or 0 to call it empty.
    fn put(&self, way: usize, tag: u16) {
        self.set(way, tag | self.get(way) & TAG_ON);
    }

    fn goes_on(&self) -> bool {
        self.0[0].load(Ordering::Relaxed) & u64::from(TAG_ON) != 0
    }

    fn set_goes_on(&self, on: bool) {
        self.set(0, self.get(0) & !TAG_ON | if on { TAG_ON } else { 0 });
    }

    /// Bit `i` is set when way `i` holds `tag`.
    #[inline(always)]
    fn matching(&self, tag: u16) -> u8 {
        let want = Self::EACH * u64::from(tag);
        let low = Self::EACH * 0x7FFF;
        let half = |word: &AtomicU64| {
            let differ = (word.load(Ordering::Relaxed) & !(Self::EACH * u64::from(TAG_ON))) ^ want;
            // The top bit of each part that is zero.
            let same = !(((differ & low) + low) | differ | low);
            ((same >> 15).wrapping_mul(0x0001_0002_0004_0008) >> 48) as u8 & 0xF
        };
        half(&self.0[0]) | half(&self.0[1]) << 4
    }
}

/// Room for one entry. Anyone may read it at any time, even while the holder
/// of its region's lock writes it: the second word is also a checksum of the
/// others, so that an entry caught halfway has the key of no position.
#[derive(Default)]
struct Way([AtomicU64; 5]);

impl Way {
    #[inline]
    fn get(&self) -> TtEntry {
        let [key_lo, sum, hands, numbers, rest] =
            std::array::from_fn(|i| self.0[i].load(Ordering::Relaxed));
        let halves = |word: u64| (word as u32, (word >> 32) as u32);
        let ((hand_atk, hand_def), (pn, dn)) = (halves(hands), halves(numbers));
        let (amount, meta) = halves(rest);
        TtEntry {
            key_lo,
            key_hi: sum ^ hands ^ numbers ^ rest,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            meta,
        }
    }

    /// Only for the holder of the lock.
    fn set(&self, e: TtEntry) {
        let word = |low: u32, high: u32| u64::from(low) | u64::from(high) << 32;
        let hands = word(e.hand_atk, e.hand_def);
        let numbers = word(e.pn, e.dn);
        let rest = word(e.amount, e.meta);
        let sum = e.key_hi ^ hands ^ numbers ^ rest;
        for (word, value) in self.0.iter().zip([e.key_lo, sum, hands, numbers, rest]) {
            word.store(value, Ordering::Relaxed);
        }
    }
}

/// On cache lines of its own, away from what others write.
#[derive(Default)]
#[repr(align(128))]
struct Apart<T>(T);

/// The memory of a [`TtTable`], which several searches may share.
struct Slots {
    clusters: Vec<Cluster>,
    tags: Vec<Tags>,
    /// Whoever changes a region holds its lock. Regions take turns with these.
    locks: Vec<Apart<AtomicBool>>,
    /// Several searches use this at the same time.
    shared: AtomicBool,
    gc_next_trigger: AtomicUsize,
    stored_entries: Apart<AtomicUsize>,
}

/// The right to change the clusters of a region.
struct Region<'a>(Option<&'a AtomicBool>);

impl Drop for Region<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Some(lock) = self.0 {
            lock.store(false, Ordering::Release);
        }
    }
}

impl Slots {
    fn new(num_clusters: usize) -> Self {
        let num_clusters = if num_clusters < REGION {
            num_clusters
        } else {
            num_clusters / REGION * REGION
        };
        Self {
            clusters: filled_with(num_clusters, Cluster::default),
            tags: filled_with(num_clusters, Tags::default),
            locks: (0..LOCKS).map(|_| Apart::default()).collect(),
            shared: AtomicBool::new(false),
            stored_entries: Apart::default(),
            gc_next_trigger: AtomicUsize::new(num_clusters * CLUSTER_WAYS * 3 / 4),
        }
    }

    /// Lock the region of the cluster `idx` if need be.
    #[inline]
    fn region(&self, idx: usize) -> Region<'_> {
        let lock =
            (self.shared.load(Ordering::Relaxed)).then(|| &self.locks[idx / REGION % LOCKS].0);
        if let Some(lock) = lock {
            let mut tries = 0u32;
            while lock.swap(true, Ordering::Acquire) {
                while lock.load(Ordering::Relaxed) {
                    tries += 1;
                    if tries.is_multiple_of(64) {
                        std::thread::yield_now();
                    } else {
                        std::hint::spin_loop();
                    }
                }
            }
        }
        Region(lock)
    }

    fn capacity(&self) -> usize {
        self.clusters.len() * CLUSTER_WAYS
    }

    #[inline]
    fn cluster_idx(&self, key_lo: u64) -> usize {
        // The tag takes the other half of the key.
        ((u64::from(key_lo as u32) * self.clusters.len() as u64) >> 32) as usize
    }

    /// The next cluster of the region, around and around.
    #[inline]
    fn after(&self, idx: usize) -> usize {
        let first = idx / REGION * REGION;
        let len = REGION.min(self.clusters.len());
        first + (idx - first + 1) % len
    }

    /// The cluster after `idx` if what belongs to `idx` goes on there.
    #[inline]
    fn next_cluster(&self, idx: usize) -> Option<usize> {
        self.tags[idx].goes_on().then(|| self.after(idx))
    }

    fn entries(&self) -> impl Iterator<Item = TtEntry> + '_ {
        self.clusters.iter().flatten().map(Way::get)
    }

    /// Small-Tree GC: sweep small-`amount` non-terminal entries when occupancy
    /// reaches `gc_next_trigger`, freeing space so hot clusters stop evicting
    /// large subtrees or terminal bounds. Terminal entries (`pn == 0 || dn == 0`)
    /// are NEVER deleted, preserving proof/disproof soundness and extraction.
    /// Nobody else may use the table meanwhile.
    #[cold]
    fn gc_small_trees(&self) {
        let cap = self.capacity();
        if cap == 0 {
            return;
        }
        let target_free = (cap / 4).max(1);
        let mut freed = 0usize;
        let mut level = 1u32;
        while freed < target_free && level <= 64 {
            for (tags, cluster) in self.tags.iter().zip(&self.clusters) {
                for (wi, way) in cluster.iter().enumerate() {
                    let e = way.get();
                    if e.valid() && e.pn != 0 && e.dn != 0 && e.amount_val() <= level {
                        way.set(TtEntry::default());
                        tags.put(wi, 0);
                        freed += 1;
                    }
                }
            }
            level <<= 1;
        }
        self.shorten_runs();
        let stored = (self.stored_entries.0.load(Ordering::Relaxed)).saturating_sub(freed);
        self.stored_entries.0.store(stored, Ordering::Relaxed);
        let min_step = (cap / 8).max(1);
        let next = if freed >= (cap / 16).max(1) {
            stored
                .saturating_add(cap / 4)
                .clamp((cap * 3) / 4, (cap * 7) / 8)
                .max(stored.saturating_add(min_step))
        } else {
            stored.saturating_add(min_step)
        };
        let next = next.min(cap.saturating_add(1));
        self.gc_next_trigger.store(next, Ordering::Relaxed);
    }

    /// Mark only those clusters as going on that still have to, after many
    /// entries have gone.
    fn shorten_runs(&self) {
        for tags in &self.tags {
            tags.set_goes_on(false);
        }
        for (at, cluster) in self.clusters.iter().enumerate() {
            for e in cluster.iter().map(Way::get) {
                let mut from = self.cluster_idx(e.key_lo);
                while e.valid() && from != at {
                    self.tags[from].set_goes_on(true);
                    from = self.after(from);
                }
            }
        }
    }

    fn clear(&self) {
        for (tags, cluster) in self.tags.iter().zip(&self.clusters) {
            for word in &tags.0 {
                word.store(0, Ordering::Relaxed);
            }
            for way in cluster {
                way.set(TtEntry::default());
            }
        }
        self.stored_entries.0.store(0, Ordering::Relaxed);
        (self.gc_next_trigger).store(self.capacity() * 3 / 4, Ordering::Relaxed);
    }
}

/// Fixed-memory transposition table of the unbounded TT engine.
///
/// This type is deliberately **private to this module**: `TtSolver` is its
/// sole owner, and no other search can name, hold, or share a `TtTable`.
/// In particular the depth-bounded search (`BoundedDfpn` in
/// `src/shortest.rs`) works on remaining-plies semantics that TT keys do
/// not encode; sharing a table between the two would be structurally
/// unsound, so the prohibition is enforced by visibility (type level),
/// not by convention.
struct TtTable {
    slots: Arc<Slots>,
    generation: u8,
    use_small_tree_gc: bool,
    gc_count: u64,
    /// Entries stored that the others do not know of.
    fresh: usize,
    hits: Cell<u64>,
    misses: Cell<u64>,
    stores: Cell<u64>,
    replacements: Cell<u64>,
}

impl TtTable {
    fn with_mb(mb: usize) -> Self {
        let bytes = size_of::<Cluster>() + size_of::<Tags>();
        let num_clusters = mb.saturating_mul(1024 * 1024) / bytes;
        Self::with_clusters(num_clusters.max(1024))
    }

    fn with_clusters(num_clusters: usize) -> Self {
        Self::on(Arc::new(Slots::new(num_clusters)))
    }

    /// Another way into the same memory, with its own counters.
    fn on(slots: Arc<Slots>) -> Self {
        Self {
            slots,
            generation: 0,
            use_small_tree_gc: env_flag_default_on("RT_SMALL_TREE_GC"),
            gc_count: 0,
            fresh: 0,
            hits: Cell::new(0),
            misses: Cell::new(0),
            stores: Cell::new(0),
            replacements: Cell::new(0),
        }
    }

    fn gc_small_trees(&mut self) {
        self.slots.gc_small_trees();
        self.gc_count += 1;
    }

    fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.slots.clear();
        self.gc_count = 0;
        self.hits.set(0);
        self.misses.set(0);
        self.stores.set(0);
        self.replacements.set(0);
    }

    fn hits(&self) -> u64 {
        self.hits.get()
    }
    fn misses(&self) -> u64 {
        self.misses.get()
    }
    fn stores(&self) -> u64 {
        self.stores.get()
    }
    fn replacements(&self) -> u64 {
        self.replacements.get()
    }

    fn stored_entries(&self) -> usize {
        self.slots.stored_entries.0.load(Ordering::Relaxed)
    }

    fn count_fresh(&mut self) {
        let fresh = std::mem::take(&mut self.fresh);
        (self.slots.stored_entries.0).fetch_add(fresh, Ordering::Relaxed);
    }

    /// Whether enough entries have come in for another sweep.
    fn is_crowded(&self) -> bool {
        self.use_small_tree_gc
            && self.stored_entries() >= self.slots.gc_next_trigger.load(Ordering::Relaxed)
    }

    /// Hint the tags `key_lo` maps to into the cache. A lookup reads them
    /// first, and most lookups end there.
    #[inline(always)]
    fn prefetch(&self, key_lo: u64) {
        prefetch((&raw const self.slots.tags[self.slots.cluster_idx(key_lo)]).cast());
    }

    #[inline]
    fn lookup(
        &self,
        board: &Board,
        attacker_color: Color,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        self.lookup_keys(
            board.board_hash,
            board.board_hash2,
            pack_hand(board.hand(attacker_color)),
            pack_hand(board.hand(attacker_color.opp())),
            is_or,
            use_dominance,
        )
    }

    fn lookup_keys(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let hit = self.lookup_keys_inner(key_lo, key_hi, cur_atk, cur_def, is_or, use_dominance);
        if matches!(&hit, LookupHit::Miss { .. }) {
            self.misses.set(self.misses.get() + 1);
        } else {
            self.hits.set(self.hits.get() + 1);
        }
        hit
    }

    fn lookup_keys_inner(
        &self,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let slots = &*self.slots;
        let mut idx = slots.cluster_idx(key_lo);
        let want = cluster_tag(key_lo, key_hi, is_or);
        let mut cand = slots.tags[idx].matching(want);
        let mut won: Option<(TtEntry, i64)> = None;
        let mut exact_slot: Option<TtEntry> = None;
        let mut floor = 0;
        let mut seen = 1;
        loop {
            if cand == 0 {
                match slots.next_cluster(idx) {
                    Some(next) if seen < MOST_CLUSTERS => idx = next,
                    _ => break,
                }
                seen += 1;
                cand = slots.tags[idx].matching(want);
                continue;
            }
            let i = cand.trailing_zeros() as usize;
            cand &= cand - 1;
            let e = slots.clusters[idx][i].get();
            if !e.valid() || e.key_lo != key_lo || e.key_hi != key_hi || e.is_or() != is_or {
                continue;
            }
            if use_dominance {
                if e.pn == 0 && hand_geq(cur_atk, e.hand_atk) && hand_geq(e.hand_def, cur_def) {
                    // Of several proofs the shortest one serves best.
                    let plies = e.win().plies_with(cur_atk);
                    if won.is_none_or(|(_, least)| plies < least) {
                        won = Some((e, plies));
                    }
                    continue;
                }
                if e.dn == 0 && hand_geq(e.hand_atk, cur_atk) && hand_geq(cur_def, e.hand_def) {
                    return LookupHit::Disproven {
                        atk_cap: e.hand_atk,
                        def_need: e.hand_def,
                        via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
                    };
                }
            }
            if e.hand_atk == cur_atk && e.hand_def == cur_def {
                exact_slot = Some(e);
            } else if use_dominance && e.pn != 0 && e.dn != 0 && hand_geq(e.hand_atk, cur_atk) {
                floor = floor.max(e.pn);
            }
        }

        if let Some(e) = won
            .map(|(e, _)| e)
            .or_else(|| exact_slot.filter(|e| e.pn == 0))
        {
            return LookupHit::Proven {
                win: e.win(),
                best_mv: e.best_mv(),
                via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
            };
        }
        if let Some(e) = exact_slot {
            if e.dn == 0 {
                return LookupHit::Disproven {
                    atk_cap: e.hand_atk,
                    def_need: e.hand_def,
                    via_dom: false,
                };
            }
            return LookupHit::Exact {
                pn: e.pn,
                dn: e.dn,
                best_mv: e.best_mv(),
                min_dist: e.min_dist(),
                amount: e.amount_val(),
            };
        }

        LookupHit::Miss { floor }
    }

    /// The reply recorded as refuting the defender node with these keys.
    fn refutation(
        &self,
        (key_lo, key_hi): (u64, u64),
        (atk, def): HandPair,
        use_dominance: bool,
    ) -> Option<Move> {
        let slots = &*self.slots;
        let home = slots.cluster_idx(key_lo);
        std::iter::successors(Some(home), |&idx| slots.next_cluster(idx))
            .take(MOST_CLUSTERS)
            .flat_map(|idx| &slots.clusters[idx])
            .map(Way::get)
            .filter(|e| e.valid() && !e.is_or() && e.dn == 0 && e.pn != 0)
            .filter(|e| e.key_lo == key_lo && e.key_hi == key_hi)
            .filter(|e| {
                (e.hand_atk, e.hand_def) == (atk, def)
                    || use_dominance && hand_geq(e.hand_atk, atk) && hand_geq(def, e.hand_def)
            })
            .find_map(|e| e.best_mv())
    }

    fn bytes(&self) -> usize {
        self.slots.clusters.len() * size_of::<Cluster>()
    }

    #[allow(clippy::too_many_arguments)]
    fn store(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        amount: u32,
        best_mv: Option<Move>,
        use_dominance: bool,
    ) {
        self.store_with_dist(
            key_lo,
            key_hi,
            is_or,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount,
            MIN_DIST_MAX,
            best_mv,
            use_dominance,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn store_with_dist(
        &mut self,
        key_lo: u64,
        key_hi: u64,
        is_or: bool,
        hand_atk: u32,
        hand_def: u32,
        pn: u32,
        dn: u32,
        amount: u32,
        min_dist: u16,
        best_mv: Option<Move>,
        use_dominance: bool,
    ) {
        // Searches that share the table sweep it together (`Team::gather`).
        if self.is_crowded() && !self.slots.shared.load(Ordering::Relaxed) {
            self.gc_small_trees();
        }
        self.stores.set(self.stores.get() + 1);
        let gen = self.generation;
        let slots = &*self.slots;
        let home = slots.cluster_idx(key_lo);
        let _region = slots.region(home);
        let tag = cluster_tag(key_lo, key_hi, is_or);
        let mut idx = home;
        let mut seen = 1;
        let mut room = None;
        // An entry for the same position always carries the same tag, so
        // only the matching ways can absorb the new value.
        let mut same = slots.tags[idx].matching(tag);
        loop {
            if same == 0 {
                if room.is_none() && slots.tags[idx].matching(0) != 0 {
                    room = Some(idx);
                }
                match slots.next_cluster(idx) {
                    Some(next) if seen < MOST_CLUSTERS => idx = next,
                    _ => break,
                }
                seen += 1;
                same = slots.tags[idx].matching(tag);
                continue;
            }
            let way = &slots.clusters[idx][same.trailing_zeros() as usize];
            let e = way.get();
            same &= same - 1;
            if e.key_lo == key_lo && e.key_hi == key_hi && e.is_or() == is_or {
                if e.hand_atk == hand_atk && e.hand_def == hand_def {
                    if (e.pn == 0 && pn > 0) || (e.dn == 0 && dn > 0) {
                        return;
                    }
                    if e.pn == 0 && pn == 0 && {
                        let (old, new) = (Plies::unpack(e.dn), Plies::unpack(dn));
                        !new.within(hand_atk, old, hand_atk, hand_atk)
                    } {
                        return;
                    }
                    let kept_dist = e.min_dist().min(min_dist);
                    let kept_mv = best_mv.or_else(|| e.best_mv());
                    let new_amt = if e.generation() == gen {
                        e.amount_val().max(amount)
                    } else {
                        amount
                    };
                    way.set(TtEntry {
                        pn,
                        dn,
                        amount: TtEntry::pack_amount_dist(new_amt, kept_dist),
                        meta: TtEntry::pack_meta(is_or, gen, kept_mv),
                        ..e
                    });
                    return;
                }
                if use_dominance {
                    // Of two proofs the longer one may go if it asks for as
                    // much as the other. A shorter one stays in any case:
                    // others were built on it.
                    if pn == 0 && e.pn == 0 {
                        let (old, new) = (Plies::unpack(e.dn), Plies::unpack(dn));
                        if hand_geq(hand_atk, e.hand_atk)
                            && hand_geq(e.hand_def, hand_def)
                            && old.within(e.hand_atk, new, hand_atk, hand_atk)
                        {
                            return;
                        }
                        if hand_geq(e.hand_atk, hand_atk)
                            && hand_geq(hand_def, e.hand_def)
                            && new.within(hand_atk, old, e.hand_atk, e.hand_atk)
                        {
                            way.set(TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: 0,
                                dn,
                                amount: TtEntry::pack_amount_dist(
                                    e.amount_val().max(amount),
                                    min_dist,
                                ),
                                meta: TtEntry::pack_meta(is_or, gen, best_mv),
                            });
                            return;
                        }
                    }
                    if dn == 0 && e.dn == 0 {
                        if hand_geq(e.hand_atk, hand_atk) && hand_geq(hand_def, e.hand_def) {
                            return;
                        }
                        if hand_geq(hand_atk, e.hand_atk) && hand_geq(e.hand_def, hand_def) {
                            let kept_dist = e.min_dist().min(min_dist);
                            way.set(TtEntry {
                                key_lo,
                                key_hi,
                                hand_atk,
                                hand_def,
                                pn: INF,
                                dn: 0,
                                amount: TtEntry::pack_amount_dist(
                                    e.amount_val().max(amount),
                                    kept_dist,
                                ),
                                meta: TtEntry::pack_meta(is_or, gen, best_mv),
                            });
                            return;
                        }
                    }
                }
            }
        }

        // Take the first empty way, going on to further clusters if need be.
        let most = MOST_CLUSTERS.min(slots.clusters.len());
        while room.is_none() && seen < most {
            slots.tags[idx].set_goes_on(true);
            idx = slots.after(idx);
            seen += 1;
            if slots.tags[idx].matching(0) != 0 {
                room = Some(idx);
            }
        }
        let (idx, target) = if let Some(idx) = room {
            if slots.shared.load(Ordering::Relaxed) {
                self.fresh += 1;
            } else {
                let stored = slots.stored_entries.0.load(Ordering::Relaxed);
                (slots.stored_entries.0).store(stored + 1, Ordering::Relaxed);
            }
            let empty = slots.tags[idx].matching(0);
            (idx, empty.trailing_zeros() as usize)
        } else {
            self.replacements.set(self.replacements.get() + 1);
            self.least_of(home, most)
        };
        slots.clusters[idx][target].set(TtEntry {
            key_lo,
            key_hi,
            hand_atk,
            hand_def,
            pn,
            dn,
            amount: TtEntry::pack_amount_dist(amount, min_dist),
            meta: TtEntry::pack_meta(is_or, gen, best_mv),
        });
        slots.tags[idx].put(target, tag);
    }

    /// The entry of least priority in `most` clusters from `home` on.
    #[cold]
    fn least_of(&self, home: usize, most: usize) -> (usize, usize) {
        let mut worst = (home, 0);
        let mut worst_prio = u64::MAX;
        let along = std::iter::successors(Some(home), |&idx| Some(self.slots.after(idx)));
        for idx in along.take(most) {
            for (way, e) in self.slots.clusters[idx].iter().map(Way::get).enumerate() {
                let is_term = u64::from(e.pn == 0 || e.dn == 0);
                let same_gen = u64::from(e.generation() == self.generation);
                // What it takes to find the entry again: the visits below
                // it, and at least a visit for each move of a short proof.
                let least = match e.pn {
                    0 => Plies::unpack(e.dn).most.min(1 << 10),
                    _ => 0,
                };
                let cost = e.amount_val().max(least);
                let prio = (is_term << 40) | (same_gen << 39) | u64::from(cost);
                if prio < worst_prio {
                    worst_prio = prio;
                    worst = (idx, way);
                }
            }
        }
        worst
    }
}

#[inline]
fn mirror_sq(sq: Square) -> Square {
    (sq / 9) * 9 + (8 - (sq % 9))
}

#[inline]
fn mirror_move(mv: Move) -> Move {
    Move {
        from: mv.from.map(mirror_sq),
        to: mirror_sq(mv.to),
        promote: mv.promote,
        drop_kind: mv.drop_kind,
    }
}

fn is_horizontally_symmetric(board: &Board) -> bool {
    if let Some(ksq) = board.king_sq(Color::White) {
        if ksq % 9 != 4 {
            return false;
        }
    }
    if let Some(ksq) = board.king_sq(Color::Black) {
        if ksq % 9 != 4 {
            return false;
        }
    }
    for rank in 0..9 {
        let base = rank * 9;
        for file in 0..4 {
            if board.squares[base + file] != board.squares[base + (8 - file)] {
                return false;
            }
        }
    }
    true
}

fn filter_mirror_duplicate_checks(moves: Vec<Move>) -> Vec<Move> {
    let mut kept = Vec::with_capacity(moves.len());
    for mv in moves {
        let mm = mirror_move(mv);
        if mv == mm || !kept.contains(&mm) {
            kept.push(mv);
        }
    }
    kept
}

/// Adjust a mover-hand bound (`atk_need` or `atk_cap`) backward across an OR
/// move `mv` played from `parent` (where `captured` is the piece originally at `mv.to`).
#[inline]
pub(crate) fn adjust_atk_hand_back_or(
    mv: Move,
    captured: Option<Piece>,
    child_atk: [u8; 7],
) -> [u8; 7] {
    let mut hand = child_atk;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_sub(1);
        }
    }
    hand
}

/// Adjust a defender-hand bound (`def_cap` or `def_need`) backward across an
/// AND evasion `mv` played from `parent` (where `captured` was at `mv.to`).
#[inline]
pub(crate) fn adjust_def_hand_back_and(
    mv: Move,
    captured: Option<Piece>,
    child_def: [u8; 7],
) -> [u8; 7] {
    let mut hand = child_def;
    if mv.from.is_none() {
        if let Some(hk) = mv.drop_kind.and_then(|k| k.as_hand_kind()) {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_add(1).min(MAX_HAND[idx]);
        }
    } else if let Some(cap) = captured {
        if let Some(hk) = cap.kind.as_hand_kind() {
            let idx = hand_kind_index(hk);
            hand[idx] = hand[idx].saturating_sub(1);
        }
    }
    hand
}

/// Upward-generalized defender proof cap at a checkmated AND leaf.
pub(crate) fn proof_def_cap_at_mated(board: &Board, cur_def: &[u8; 7]) -> [u8; 7] {
    let mut cap = [0u8; 7];
    for (k, &hk) in HandKind::ALL.iter().enumerate() {
        cap[k] = if cur_def[k] > 0 || !can_drop_interposition_of_kind(board, hk) {
            MAX_HAND[k]
        } else {
            0
        };
    }
    cap
}

/// Packed form of [`proof_def_cap_at_mated`].
#[inline]
fn packed_def_cap_at_mated(board: &Board, cur_def: u32) -> u32 {
    let kinds = interposition_drop_kinds(board);
    packed_set_open(PACKED_MAX_HAND, cur_def, kinds, PACKED_NO_HAND)
}

/// Initial `(pn, dn)` of the unseen position after a check that leaves
/// `moves` replies and `squares` to interpose on. More replies make it harder
/// to prove, and so does giving up the checking piece if it is not `backed` by
/// as many pieces as attack it. `captured` is what it took.
fn estimate_check(
    captured: Option<Piece>,
    (moves, squares): (u32, u32),
    backed: bool,
) -> (u32, u32) {
    let pn = UNIT + UNIT * moves + UNIT / 2 * squares.min(2);
    if backed {
        (pn, 2 * UNIT)
    } else if captured.is_some() {
        (pn + UNIT, UNIT)
    } else {
        (pn + 2 * UNIT, UNIT)
    }
}

/// O(1) static df-pn+ initial `(pn, dn)` for a newly created AND child
/// (`child` is post-move; `captured` is `undo.captured`) without cloning `parent`.
pub(crate) fn static_eval_and_post(
    child: &Board,
    mv: Move,
    captured: Option<Piece>,
    def_color: Color,
) -> (u32, u32) {
    const UNIT: u32 = 2;
    let atk_color = def_color.opp();
    let mut pn = UNIT;
    let mut dn = UNIT;
    let to = mv.to;
    let counts = count_attackers_both(child, to);
    let atk_sup = counts[atk_color as usize] + 1;
    let def_sup = counts[def_color as usize];
    if def_sup >= 2 {
        pn += UNIT;
    }
    if atk_sup > def_sup {
        dn += UNIT;
    } else if let Some(cap) = captured {
        if matches!(
            cap.kind,
            PieceKind::Gold
                | PieceKind::Silver
                | PieceKind::Tokin
                | PieceKind::PromotedLance
                | PieceKind::PromotedKnight
                | PieceKind::PromotedSilver
                | PieceKind::Bishop
                | PieceKind::Rook
                | PieceKind::Horse
                | PieceKind::Dragon
        ) {
            dn += UNIT;
        } else {
            pn += UNIT;
        }
    } else {
        pn += UNIT;
    }
    if let Some(ksq) = child.king_sq(def_color) {
        let attacked = attack_set(child, to);
        let adjacent = adjacent_squares(ksq);
        let escapes = (adjacent & !child.occ(def_color) & !attacked).count_ones();
        if escapes <= 1 {
            dn += UNIT;
        } else if escapes >= 4 {
            pn += UNIT;
        }
        if adjacent >> to & 1 == 0 && (mv.from.is_none() || attacked >> ksq & 1 != 0) {
            pn += UNIT;
        }
    }
    (pn, dn)
}

/// O(1) static df-pn+ initial `(pn, dn)` for a newly created OR child
/// (`child` is post-evasion; `captured` is `undo.captured`, `was_king_move` was
/// checked before `make_move`).
pub(crate) fn static_eval_or_post(
    child: &Board,
    mv: Move,
    captured: Option<Piece>,
    was_king_move: bool,
    def_color: Color,
) -> (u32, u32) {
    let atk_color = def_color.opp();
    if captured.is_some() {
        return (4, 2);
    }
    if was_king_move {
        let escapes = (adjacent_squares(mv.to) & !child.occ(def_color)).count_ones();
        return if escapes >= 4 {
            (4, 2)
        } else if escapes <= 1 {
            (2, 4)
        } else {
            (2, 2)
        };
    }
    let counts = count_attackers_both(child, mv.to);
    let atk_sup = counts[atk_color as usize];
    let def_sup = counts[def_color as usize] + 1;
    if atk_sup < def_sup {
        (4, 2)
    } else {
        (2, 4)
    }
}

/// The most threads of one search.
pub const MAX_THREADS: usize = 256;
/// The stack of each, enough for [`MAX_SEARCH_DEPTH_CAP`].
const THREAD_STACK: usize = if cfg!(debug_assertions) { 64 } else { 16 } << 20;
/// A child whose search takes this many visits is worth keeping to one
/// thread, and worth a look at what the others did meanwhile.
const LONG_VISIT: u64 = 256;

/// What the threads of one search share besides the table.
///
/// All of them search the first position. What one finds, the others find in
/// the table. They keep apart by taking a child that another one is at for
/// harder than it is.
struct Team {
    budget: u64,
    visits: Apart<AtomicU64>,
    done: AtomicBool,
    settled: Mutex<Option<SearchNodeOut>>,
    /// How many threads are at a child, by some bits of its hash.
    marks: Vec<AtomicU8>,
    sweep: Mutex<Sweep>,
    swept: Condvar,
}

/// The table can only be swept while all threads wait for it.
struct Sweep {
    members: usize,
    waiting: usize,
    /// How many there have been.
    count: u64,
}

impl Team {
    const MARKS: usize = 1 << 14;

    fn new(members: usize, budget: u64) -> Self {
        Self {
            budget,
            visits: Apart::default(),
            done: AtomicBool::new(false),
            settled: Mutex::new(None),
            marks: (0..Self::MARKS).map(|_| AtomicU8::new(0)).collect(),
            sweep: Mutex::new(Sweep {
                members,
                waiting: 0,
                count: 0,
            }),
            swept: Condvar::new(),
        }
    }

    fn settle(&self, out: SearchNodeOut) {
        let mut settled = self.settled.lock().expect("no thread has panicked");
        settled.get_or_insert(out);
        self.done.store(true, Ordering::Relaxed);
    }

    /// Where the threads at `child` are counted, if it is worth it.
    #[inline]
    fn mark(&self, child: &ChildState) -> Option<usize> {
        (u64::from(child.amount) >= LONG_VISIT).then(|| (child.hash >> 20) as usize % Self::MARKS)
    }

    /// Wait for all threads to come here. The last one sweeps the table.
    fn gather(&self, slots: &Slots) {
        let mut sweep = self.sweep.lock().expect("no thread has panicked");
        sweep.waiting += 1;
        let count = sweep.count;
        self.sweep_if_all_wait(&mut sweep, slots);
        while sweep.count == count {
            sweep = self.swept.wait(sweep).expect("no thread has panicked");
        }
    }

    /// Stop waiting for one thread.
    fn leave(&self, slots: &Slots) {
        if let Ok(mut sweep) = self.sweep.lock() {
            sweep.members -= 1;
            if sweep.waiting > 0 {
                self.sweep_if_all_wait(&mut sweep, slots);
            }
        }
    }

    fn sweep_if_all_wait(&self, sweep: &mut Sweep, slots: &Slots) {
        if sweep.waiting == sweep.members {
            slots.gc_small_trees();
            sweep.waiting = 0;
            sweep.count += 1;
            self.swept.notify_all();
        }
    }
}

/// A thread that the others wait for, until this is dropped.
struct Member<'a> {
    team: &'a Team,
    slots: Arc<Slots>,
}

impl Drop for Member<'_> {
    fn drop(&mut self) {
        self.team.leave(&self.slots);
    }
}

/// The number `value` of a child as the threads of `team` compare it. Each of
/// the others that is at it adds little, so that it decides between children
/// about as hard. More would send the threads off a long line with no other
/// way, and have them search everything next to it.
#[inline]
fn crowded(team: Option<&Team>, child: &ChildState, value: u32) -> u32 {
    let Some(team) = team else {
        return value;
    };
    let Some(mark) = team.mark(child) else {
        return value;
    };
    let others = u32::from(team.marks[mark].load(Ordering::Relaxed));
    if others == 0 || value >= EST_CLAMP {
        return value;
    }
    value + others * (UNIT / 4)
}

/// What a result rests on: the index of the highest position of the current
/// line that it goes back to. Below that position the result is as good as
/// any other. It holds everywhere once that position is settled, too.
type Anchor = i32;
/// Goes back to no position of the line.
const FREE: Anchor = i32::MAX;
/// No result at all: the search only ran out of moves it may try.
const STUCK: Anchor = -1;

/// A position on the current line of play.
struct Step {
    /// `Board::board_hash`: the board and the side to move.
    board: u64,
    /// `Board::board_hash2`.
    board2: u64,
    /// The attacker's hand. The defender holds the rest.
    atk: u32,
    def: u32,
    /// Hash of the whole line up to this position.
    line: u64,
}

/// A result that rests on the line it was found on.
#[derive(Clone, Copy, Default)]
struct LineResult {
    line: u64,
    anchor: Anchor,
    won: bool,
    /// Of a loss, only the hands count.
    win: Win,
    /// The move that decides the node, as `pack_move` gives it: the winning
    /// check of an attacker node or the refuting reply of a defender node.
    mv: u16,
}

#[derive(Clone)]
struct ChildState {
    mv: Move,
    captured: Option<Piece>,
    hash: u64,
    board_hash: u64,
    board_hash2: u64,
    atk_bits: u32,
    def_bits: u32,
    pn: u32,
    dn: u32,
    anchor: Anchor,
    /// The proof of a won child. Of a lost one, only the hands count, and not
    /// even these if it is `STUCK`.
    win: Win,
    min_dist: u16,
    /// The most visits one search of it has taken, as far as is known.
    amount: u32,
    /// Not to be searched (again) in this visit of the parent.
    blocked: bool,
}

/// A move of a node that was visited lately.
#[derive(Clone, Copy, Default)]
struct Look {
    mv: u16,
    /// The static estimate of the position after it, or zeros if it was not
    /// made.
    pn: u8,
    dn: u8,
}

/// The moves of a node that was visited lately. A visit often comes back soon,
/// and generating the moves and looking at each child is most of its work.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Recent {
    /// `Board::hash`, and some bits of `Board::board_hash2`.
    key: u64,
    check: u16,
    len: u8,
    /// How many of the moves start awake.
    awake: u8,
    looks: [Look; Self::MOST],
}

impl Recent {
    /// Nodes with more moves are not kept.
    const MOST: usize = 61;
    const NONE: Self = Self {
        key: 0,
        check: 0,
        len: 0,
        awake: 0,
        looks: [Look {
            mv: 0,
            pn: 0,
            dn: 0,
        }; Self::MOST],
    };
}

impl ChildState {
    fn win(&mut self, win: Win) {
        self.pn = 0;
        self.dn = INF;
        self.win = win;
    }

    fn lose(&mut self, hands: HandPair) {
        self.pn = INF;
        self.dn = 0;
        self.win.hands = hands;
    }

    /// Give the unseen child its static estimate, with a lower bound of `pn`.
    /// A `likely` one wins half as easily again.
    #[inline]
    fn open(&mut self, pn: u32, dn: u32, floor: u32, likely: bool) {
        let pn = pn.max(floor);
        let pn = if likely { (pn / 2).max(1) } else { pn };
        self.pn = pn.min(EST_CLAMP);
        self.dn = dn.min(EST_CLAMP);
    }
}

/// What the search of a node came to. The anchor only means something for a
/// settled node, whose proof or disproof hands are then in `TtSolver::win` as
/// in `ChildState::win`. (Most results are open, and these fit into registers.)
#[derive(Clone, Copy)]
struct SearchNodeOut {
    pn: u32,
    dn: u32,
    anchor: Anchor,
}

impl SearchNodeOut {
    fn open(pn: u32, dn: u32) -> Self {
        Self {
            pn,
            dn,
            anchor: FREE,
        }
    }
}

/// Raw outcome of the TT search, **unverified**. A raw `Mate` / `NoMate`
/// rests on TT entries and hand-dominance transfers whose internal
/// invariants are engineering claims, not proof; it must never be
/// presented to a consumer as a definite verdict. Use
/// [`TtSolver::solve_verified`] for verdicts that carry an independently
/// verified certificate ([`TtVerifiedVerdict`]).
///
/// Public-scope restriction (finding F5): in the default build no
/// public entry point returns this verdict as the outcome of a search.
/// It is reachable only as diagnostic data inside [`TtVerifiedStats`]
/// (what the raw search claimed, for downgrade accounting) and through
/// the feature-gated research entry point
/// `TtSolver::solve_unverified` (feature `research-tt-raw`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtRawVerdict {
    Mate,
    NoMate,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct TtSearchStats {
    pub verdict: TtRawVerdict,
    pub visits: u64,
    pub tt_entries: usize,
    pub max_depth: usize,
    pub depth_limited: bool,
    pub dom_proof_hits: u64,
    pub dom_disproof_hits: u64,
    pub proof_ms: u128,
    pub proof_us: u64,
    pub tt_hits: u64,
    pub tt_misses: u64,
    pub tt_stores: u64,
    pub tt_replacements: u64,
    pub depth_visits: Vec<u64>,
    pub est_calls: u64,
    pub est_ns: u64,
    pub est_calls_by_depth: Vec<u64>,
    pub est_ns_by_depth: Vec<u64>,
    pub pn_trace: Vec<(u64, u32, u32)>,
}

/// A positional defender strategy certifying `NoMate` under the engine
/// model (repetition = attacker failure): a set of positions closed under
/// every legal checking move at attacker (OR) nodes and under one chosen
/// legal evasion at defender (AND) nodes. Cycles are permitted: following
/// the recorded choices, the defender avoids mate forever or reaches an
/// OR position with no checking move. A move may also lead to a position
/// that one of the set covers (see [`ExactBoardKey::covers`]). Verify with
/// [`verify_disproof_certificate`]; the certificate is self-contained and
/// its verification never consults a transposition table.
#[derive(Clone)]
pub struct DisproofCertificate {
    attacker: Color,
    /// AND-node key -> chosen legal evasion.
    choices: HashMap<ExactBoardKey, Move>,
    /// All OR-node keys in the strategy.
    or_nodes: HashSet<ExactBoardKey>,
    /// All AND-node keys in the strategy.
    and_nodes: HashSet<ExactBoardKey>,
}

impl DisproofCertificate {
    pub fn attacker(&self) -> Color {
        self.attacker
    }

    /// Number of certified positions (OR + AND).
    pub fn len(&self) -> usize {
        self.or_nodes.len() + self.and_nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.or_nodes.is_empty() && self.and_nodes.is_empty()
    }
}

/// Approximate live byte footprint of a [`DisproofCertificate`]'s
/// collections. Used for shared memory-budget enforcement across TT
/// certification (issue #32 / finding F4): certificate extraction and
/// replay verification charge this metric against one shared `Control`.
fn disproof_cert_bytes(cert: &DisproofCertificate) -> usize {
    let key = std::mem::size_of::<ExactBoardKey>();
    cert.or_nodes
        .len()
        .saturating_mul(key)
        .saturating_add(cert.and_nodes.len().saturating_mul(key))
        .saturating_add(
            cert.choices
                .len()
                .saturating_mul(key.saturating_add(std::mem::size_of::<Move>())),
        )
}

/// A verdict of [`TtSolver::solve_verified`]. Definite variants carry the
/// certificate that an independent replay-based verifier accepted, so a
/// consumer never receives a bare definite claim from the TT engine.
#[derive(Clone)]
pub enum TtVerifiedVerdict {
    Mate(Arc<ProofDag>),
    NoMate(DisproofCertificate),
    Unknown,
}

#[derive(Clone)]
pub struct TtVerifiedStats {
    pub verdict: TtVerifiedVerdict,
    /// The underlying raw (unverified) search outcome and statistics.
    /// Diagnostic data only: it records what the raw search claimed
    /// (used for downgrade accounting and performance measurement) and
    /// is **not** a verdict; `verdict` is the only determination in
    /// this struct.
    pub raw: TtSearchStats,
    /// True if on-demand re-proving inside `extract_proof_dag` hit the
    /// recursion depth limit during certification. Diagnostic data only;
    /// it does not alter the verified verdict.
    pub reprove_depth_limited: bool,
    /// Single-pass strict verification witness (`upper_bound`, `pv`) produced
    /// during `certify_raw` for `TtVerifiedVerdict::Mate`, avoiding redundant
    /// re-traversal of the exact same `ProofDag` in `DfpnSolver::solve_inner_tt`.
    pub(crate) verified_proof: Option<crate::proof::VerifiedProof>,
}

/// Independently verify a [`DisproofCertificate`] for `root` by replaying
/// real board transitions. Uses no transposition table and no hash-only
/// identity: child positions are rebuilt with `Board::apply` and re-keyed
/// with `ExactBoardKey::from_board`.
///
/// Checks, for the strategy rooted at `root`:
/// - every OR position is attacker-to-move and every one of its legal
///   checking moves leads to an AND position in the certificate;
/// - every AND position is defender-to-move, has a recorded choice that
///   is a legal evasion, and that choice leads to an OR position in the
///   certificate (in particular a checkmated AND position, which has no
///   legal evasion, can never be certified);
/// - every certificate position is reachable from `root` this way.
///
/// A position that is not in the certificate may be covered by one that is.
/// This is sound: suppose the attacker could mate from a position that is
/// in the certificate or covered by one of it, and take the one with the
/// fewest moves to mate. The covering position is mated in as few moves, by
/// the same moves. So its first move leads to a position with fewer, which
/// is in the certificate or covered again.
pub fn verify_disproof_certificate(
    root: &Board,
    cert: &DisproofCertificate,
    ctl: &mut Control,
) -> Result<bool, StopReason> {
    if cert.attacker != root.turn {
        return Ok(false);
    }
    let root_key = ExactBoardKey::from_board(root);
    if !cert.or_nodes.contains(&root_key) {
        return Ok(false);
    }
    let mut same_board: HashMap<(u64, u64), Vec<ExactBoardKey>> = HashMap::new();
    for key in cert.or_nodes.iter().chain(&cert.and_nodes) {
        same_board.entry(key.board_hashes()).or_default().push(*key);
    }
    // The position of the certificate that stands for `child`.
    let find = |mut child: Board, nodes: &HashSet<ExactBoardKey>| {
        let key = ExactBoardKey::from_board(&child);
        if nodes.contains(&key) {
            return Some((key, child));
        }
        let covering = (same_board.get(&key.board_hashes())?.iter())
            .find(|other| nodes.contains(other) && other.covers(&key, cert.attacker))?;
        child.hand_black = *covering.hand_black();
        child.hand_white = *covering.hand_white();
        child.rehash();
        debug_assert!(ExactBoardKey::from_board(&child) == *covering);
        Some((*covering, child))
    };
    let mut boards: HashMap<ExactBoardKey, Board> = HashMap::new();
    boards.insert(root_key, root.clone());
    let mut seen: HashSet<ExactBoardKey> = HashSet::new();
    let mut stack: Vec<(ExactBoardKey, bool)> = vec![(root_key, true)];
    while let Some((key, is_or)) = stack.pop() {
        if !seen.insert(key) {
            continue;
        }
        ctl.step()?;
        let boards_bytes = boards
            .len()
            .saturating_mul(std::mem::size_of::<Board>() + std::mem::size_of::<ExactBoardKey>())
            .saturating_add(
                seen.len()
                    .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
            );
        ctl.check_memory(boards_bytes)?;
        let board = boards
            .get(&key)
            .expect("every queued key has a replayed board")
            .clone();
        if is_or {
            if board.turn != cert.attacker {
                return Ok(false);
            }
            for mv in checking_moves(&board) {
                let Some((ck, child)) = find(board.apply(mv), &cert.and_nodes) else {
                    return Ok(false);
                };
                boards.entry(ck).or_insert(child);
                stack.push((ck, false));
            }
        } else {
            if board.turn == cert.attacker {
                return Ok(false);
            }
            let Some(&mv) = cert.choices.get(&key) else {
                return Ok(false);
            };
            let (real, inter) = evasion_moves(&board);
            if !real.contains(&mv) && !inter.contains(&mv) {
                return Ok(false);
            }
            let Some((ck, child)) = find(board.apply(mv), &cert.or_nodes) else {
                return Ok(false);
            };
            boards.entry(ck).or_insert(child);
            stack.push((ck, true));
        }
    }
    Ok(seen.len() == cert.len())
}

/// A certified (terminal) disproof fact exported from the proof TT
/// (see [`TtSolver::export_disproof_facts`]). The hand bounds are
/// attacker-relative packed hands, verbatim from the TT entry: the
/// fact certifies "no forced mate" for every position with the same
/// board whose attacker hand is component-wise `<= hand_atk` and
/// whose defender hand is component-wise `>= hand_def` — exactly the
/// coverage rule of the proof TT's own dominance lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtDisproofFact {
    pub key_lo: u64,
    pub key_hi: u64,
    pub is_or: bool,
    pub hand_atk: u32,
    pub hand_def: u32,
    /// Certified subtree size recorded on the entry; used only to
    /// prioritize which facts are transferred under a count cap.
    pub amount: u32,
    /// Refuting defence move recorded on AND disproof entries (guidance
    /// hint for bounded disproof certificate extraction).
    pub best_mv: Option<Move>,
}

pub struct TtSolver {
    tt: TtTable,
    tt_mb: usize,
    attacker_color: Color,
    use_dominance: bool,
    delayed_interpositions: bool,
    /// Experiment (shtsume port, 2026-12-03): when true, the AND-node pn
    /// and OR-node dn aggregations use shtsume's `proof_number` /
    /// `disproof_number` form (max over children + number of unsettled
    /// children - 1) instead of the classical sum. Guidance only: the
    /// terminal conditions are preserved (AND pn == 0 iff every child
    /// is proven; OR dn == 0 iff every child is disproven; the min-based
    /// sides are untouched). Default on since the 50-work bench
    /// (Issue #25, configuration DA) verified it; `RT_AGG_MAXCOUNT=0`
    /// (or `false`) restores the classical sum.
    agg_maxcount: bool,
    pub(crate) wide_retry: bool,
    use_tca: bool,
    visit_budget: u64,
    max_search_depth: usize,
    depth_base: usize,
    stop: Option<Arc<AtomicBool>>,
    deadline: Option<Instant>,
    visits: u64,
    max_depth: usize,
    dom_proof_hits: u64,
    dom_disproof_hits: u64,
    aborted: bool,
    depth_limited: bool,
    reprove_depth_limited: bool,
    profile_est: bool,
    /// The current line of play, from the root to the node being searched.
    path: Vec<Step>,
    /// Positions on `path` by the low byte of their board hash.
    path_counts: [u16; 256],
    /// Results that rest on their line, by the hash of the line.
    line_results: Vec<LineResult>,
    /// Some bits of the line in each slot of `line_results`: most looks need
    /// not go beyond these.
    line_tags: Vec<u8>,
    /// How the node settled last was won or lost. See [`SearchNodeOut`].
    win: Win,
    /// By `Board::hash`.
    recent: Vec<Recent>,
    /// What the hashes of the current lines start from.
    line_start: u64,
    /// Hashes of the positions a proof searched for during extraction has to
    /// do without. Empty in the main search.
    barred: KeySet<u64>,
    memory: CheckMemory,
    child_arena: Vec<ChildState>,
    /// Visits spent on each check of the first position.
    efforts: Vec<u64>,
    /// The visits at which the search is to come back undecided, to give
    /// another check of the first position its turn.
    turn_ends: u64,
    /// [`FEE_AFTER`], unless a test asks for something else.
    fee_after: u64,
    threads: usize,
    /// The searches on other threads, while there are any.
    team: Option<Arc<Team>>,
    /// The first position of the current line that another thread has
    /// settled, or [`FREE`].
    overtaken: Anchor,
    /// Emptied move lists of finished nodes, kept for their allocations.
    move_buffers: Vec<Vec<Move>>,
    /// Scratch for generating a defender node's interpositions.
    interpositions: Vec<Move>,
    depth_visits: Vec<u64>,
    est_calls: u64,
    est_ns: u64,
    est_calls_by_depth: Vec<u64>,
    est_ns_by_depth: Vec<u64>,
    pn_trace: Vec<(u64, u32, u32)>,
    next_trace: u64,
    start: Instant,
}

impl TtSolver {
    pub fn new(tt_mb: usize) -> Self {
        Self::on(TtTable::with_mb(tt_mb), tt_mb)
    }

    /// A search on the table `tt` with what else goes with `tt_mb` megabytes.
    fn on(tt: TtTable, tt_mb: usize) -> Self {
        Self {
            tt,
            tt_mb,
            attacker_color: Color::Black,
            use_dominance: true,
            delayed_interpositions: true,
            wide_retry: false,
            agg_maxcount: env_flag_default_on("RT_AGG_MAXCOUNT"),
            use_tca: env_flag_default_on("RT_TCA"),
            visit_budget: 100_000_000,
            max_search_depth: DEFAULT_MAX_SEARCH_DEPTH,
            depth_base: 0,
            stop: None,
            deadline: None,
            visits: 0,
            max_depth: 0,
            dom_proof_hits: 0,
            dom_disproof_hits: 0,
            aborted: false,
            depth_limited: false,
            reprove_depth_limited: false,
            profile_est: std::env::var_os("RT_DFPN_PROFILE").is_some(),
            path: Vec::with_capacity(256),
            path_counts: [0u16; 256],
            line_results: vec![LineResult::default(); 1024 << tt_mb.clamp(1, 64).ilog2()],
            line_tags: vec![0; 1024 << tt_mb.clamp(1, 64).ilog2()],
            win: Win::default(),
            recent: vec![Recent::NONE; RECENT_BASE << tt_mb.clamp(1, 64).ilog2()],
            line_start: 1,
            barred: KeySet::default(),
            memory: CheckMemory::with_mb(tt_mb),
            child_arena: Vec::with_capacity(2048),
            efforts: Vec::new(),
            turn_ends: u64::MAX,
            fee_after: FEE_AFTER,
            threads: 1,
            team: None,
            overtaken: FREE,
            move_buffers: Vec::new(),
            interpositions: Vec::new(),
            depth_visits: vec![0; 256],
            est_calls: 0,
            est_ns: 0,
            est_calls_by_depth: vec![0; 256],
            est_ns_by_depth: vec![0; 256],
            pn_trace: Vec::new(),
            next_trace: 1_000_000,
            start: Instant::now(),
        }
    }

    pub fn with_clusters_for_test(clusters: usize) -> Self {
        let mut s = Self::new(1);
        s.tt = TtTable::with_clusters(clusters);
        s
    }

    pub fn configure(
        &mut self,
        use_dominance: bool,
        delayed_interpositions: bool,
        visit_budget: u64,
        stop: Option<Arc<AtomicBool>>,
        deadline: Option<Instant>,
    ) {
        self.use_dominance = use_dominance;
        self.delayed_interpositions = delayed_interpositions;
        self.visit_budget = visit_budget;
        self.stop = stop;
        self.deadline = deadline;
    }

    /// Set the maximum recursion depth (in AND/OR node levels) for `search_node`
    /// (and combined `extract_rec + search_node` depth during on-demand
    /// re-proving). Reaching the limit unconditionally aborts to `Unknown`.
    ///
    /// # Safety Bound
    ///
    /// Each recursion level allocates a stack frame in `search_node` (plus
    /// `extract_rec` during on-demand re-proving). Stack safety on 2 MiB worker
    /// threads—as well as compatibility with `MAX_EXTRACT_DEPTH` (2048) and
    /// `MIN_DIST_MAX` (2047)—is only verified up to [`MAX_SEARCH_DEPTH_CAP`]
    /// (`2048`). Any `limit` above `MAX_SEARCH_DEPTH_CAP` is clamped to
    /// `MAX_SEARCH_DEPTH_CAP` so callers cannot bypass stack-overflow
    /// protection. Inspect the effective cap via [`Self::max_search_depth`].
    pub fn set_max_search_depth(&mut self, limit: usize) {
        self.max_search_depth = limit.min(MAX_SEARCH_DEPTH_CAP);
    }

    pub fn max_search_depth(&self) -> usize {
        self.max_search_depth
    }

    fn cancelled_with(&self, ext_stop: Option<&AtomicBool>) -> bool {
        if let Some(flag) = ext_stop {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(flag) = &self.stop {
            if flag.load(Ordering::Relaxed) {
                return true;
            }
        }
        if let Some(dl) = self.deadline {
            if Instant::now() >= dl {
                return true;
            }
        }
        false
    }

    /// Raw TT search (crate-internal). The verdict in the returned
    /// stats is **unverified** ([`TtRawVerdict`]); definite raw
    /// verdicts must not be consumed as determinations. The public
    /// boundary is [`TtSolver::solve_verified`]; research code reaches
    /// this search through `solve_unverified` (feature
    /// `research-tt-raw`).
    fn solve(&mut self, board: &Board) -> TtSearchStats {
        self.begin(board);
        let mut work = board.clone();
        let t0 = Instant::now();
        let SearchNodeOut { pn, dn, anchor } = if self.threads > 1 {
            self.search_together(board)
        } else {
            self.search_node(&mut work, true, INF, INF, None)
        };
        let elapsed = t0.elapsed();

        let verdict = if self.aborted {
            TtRawVerdict::Unknown
        } else if pn == 0 {
            TtRawVerdict::Mate
        } else if dn == 0 && anchor == FREE {
            TtRawVerdict::NoMate
        } else {
            TtRawVerdict::Unknown
        };

        TtSearchStats {
            verdict,
            visits: self.visits,
            tt_entries: self.tt.stored_entries(),
            max_depth: self.max_depth,
            depth_limited: self.depth_limited,
            dom_proof_hits: self.dom_proof_hits,
            dom_disproof_hits: self.dom_disproof_hits,
            proof_ms: elapsed.as_millis(),
            proof_us: elapsed.as_micros() as u64,
            tt_hits: self.tt.hits(),
            tt_misses: self.tt.misses(),
            tt_stores: self.tt.stores(),
            tt_replacements: self.tt.replacements(),
            depth_visits: self.depth_visits.clone(),
            est_calls: self.est_calls,
            est_ns: self.est_ns,
            est_calls_by_depth: self.est_calls_by_depth.clone(),
            est_ns_by_depth: self.est_ns_by_depth.clone(),
            pn_trace: self.pn_trace.clone(),
        }
    }

    /// Search with this many threads at once. More than one make the result
    /// depend on how they happen to run.
    pub fn set_threads(&mut self, threads: usize) {
        self.threads = threads.clamp(1, MAX_THREADS);
    }

    /// Search `board` on all threads, which share the table, until one of them
    /// settles it. Counts the work of all of them as this search's own.
    fn search_together(&mut self, board: &Board) -> SearchNodeOut {
        let team = Arc::new(Team::new(self.threads, self.visit_budget));
        self.tt.slots.shared.store(true, Ordering::Relaxed);
        let fee_after = self.fee_after;
        self.fee_after /= self.threads as u64;
        let mut others: Vec<Self> = (1..self.threads).map(|_| self.companion()).collect();
        let run = |solver: &mut Self| {
            let _member = Member {
                team: &team,
                slots: Arc::clone(&solver.tt.slots),
            };
            solver.team = Some(Arc::clone(&team));
            let out = solver.search_node(&mut board.clone(), true, INF, INF, None);
            solver.team = None;
            // A thread that gives up leaves the rest to the others.
            if !solver.aborted && (out.pn == 0 || out.dn == 0) {
                team.settle(out);
            }
        };
        std::thread::scope(|scope| {
            for solver in &mut others {
                // One thread fewer does no harm.
                let _ = std::thread::Builder::new()
                    .stack_size(THREAD_STACK)
                    .spawn_scoped(scope, || run(solver))
                    .inspect_err(|_| team.leave(&self.tt.slots));
            }
            run(self);
        });
        self.tt.slots.shared.store(false, Ordering::Relaxed);
        self.fee_after = fee_after;
        for other in &mut others {
            other.tt.count_fresh();
            self.visits += other.visits;
            self.max_depth = self.max_depth.max(other.max_depth);
            self.dom_proof_hits += other.dom_proof_hits;
            self.dom_disproof_hits += other.dom_disproof_hits;
            self.depth_limited |= other.depth_limited;
            self.tt.hits.set(self.tt.hits() + other.tt.hits());
            self.tt.misses.set(self.tt.misses() + other.tt.misses());
            self.tt.stores.set(self.tt.stores() + other.tt.stores());
            (self.tt.replacements).set(self.tt.replacements() + other.tt.replacements());
        }
        self.tt.count_fresh();
        self.tt.gc_count += team.sweep.lock().expect("no thread has panicked").count;
        let settled = *team.settled.lock().expect("no thread has panicked");
        self.aborted = settled.is_none();
        settled.unwrap_or(SearchNodeOut::open(1, 1))
    }

    /// Another search on the same table with the same settings.
    fn companion(&self) -> Self {
        let mut tt = TtTable::on(Arc::clone(&self.tt.slots));
        tt.generation = self.tt.generation;
        let mut other = Self::on(tt, self.tt_mb);
        other.configure(
            self.use_dominance,
            self.delayed_interpositions,
            self.visit_budget,
            self.stop.clone(),
            self.deadline,
        );
        other.attacker_color = self.attacker_color;
        other.wide_retry = self.wide_retry;
        other.max_search_depth = self.max_search_depth;
        other.fee_after = self.fee_after;
        other
    }

    /// See to what the threads have in common, every 64 visits. Returns
    /// whether to go on.
    #[cold]
    fn check_in(&mut self, team: &Team, ext_stop: Option<&AtomicBool>) -> bool {
        let all = team.visits.0.fetch_add(64, Ordering::Relaxed) + 64;
        if all > team.budget || team.done.load(Ordering::Relaxed) || self.cancelled_with(ext_stop) {
            self.aborted = true;
            return false;
        }
        self.tt.count_fresh();
        if self.tt.is_crowded() {
            team.gather(&self.tt.slots);
        }
        if self.visits.is_multiple_of(1024) {
            self.overtaken = (self.path.iter().enumerate())
                .find(|(i, step)| {
                    let known = self.tt.lookup_keys(
                        step.board,
                        step.board2,
                        step.atk,
                        step.def,
                        i.is_multiple_of(2),
                        self.use_dominance,
                    );
                    matches!(
                        known,
                        LookupHit::Proven { .. } | LookupHit::Disproven { .. }
                    )
                })
                .map_or(FREE, |(i, _)| i as Anchor);
        }
        true
    }

    /// Forget all earlier searches.
    fn begin(&mut self, board: &Board) {
        self.tt.clear();
        self.attacker_color = board.turn;
        self.visits = 0;
        self.depth_visits.iter_mut().for_each(|v| *v = 0);
        self.est_calls = 0;
        self.est_ns = 0;
        self.est_calls_by_depth.iter_mut().for_each(|v| *v = 0);
        self.est_ns_by_depth.iter_mut().for_each(|v| *v = 0);
        self.pn_trace.clear();
        self.next_trace = 1_000_000;
        self.start = Instant::now();
        self.max_depth = 0;
        self.depth_base = 0;
        self.dom_proof_hits = 0;
        self.dom_disproof_hits = 0;
        self.aborted = false;
        self.depth_limited = false;
        self.path.clear();
        self.path_counts.fill(0);
        self.line_results.fill(LineResult::default());
        self.line_tags.fill(0);
        self.recent.iter_mut().for_each(|r| r.len = 0);
        self.line_start = 1;
        self.barred.clear();
        self.overtaken = FREE;
        self.memory.clear();
        self.child_arena.clear();
    }

    /// Does the attacker to move at `board` mate without ever entering a
    /// position with one of these hashes ([`Board::hash`])? `None` if the
    /// budget runs out. This is for sorting mates that are known already:
    /// neither answer is certified.
    pub fn mates_without(&mut self, board: &Board, hashes: &[u64]) -> Option<bool> {
        self.begin(board);
        self.barred.extend(hashes);
        let found = self.search_node(&mut board.clone(), true, INF, INF, None);
        let decided = !self.aborted && (found.pn == 0 || found.dn == 0);
        // What was learnt holds only without those positions.
        self.begin(board);
        decided.then_some(found.pn == 0)
    }

    /// Export the live terminal (`dn == 0`, `pn != 0`) entries of the
    /// proof TT as certified disproof facts (Method A transfer). Each
    /// fact is verbatim: the board hashes, the node kind, and the
    /// attacker-relative hand bounds under which the disproof was
    /// certified (`hand_atk` is the attacker hand cap, `hand_def` is
    /// the defender hand need), plus the certified subtree size
    /// (`amount`) used only to prioritize the transfer. Results that
    /// rest on a line of play never enter the table.
    pub fn export_disproof_facts(&self) -> Vec<TtDisproofFact> {
        let mut out = Vec::new();
        for e in self.tt.slots.entries() {
            if e.valid() && e.dn == 0 && e.pn != 0 {
                out.push(TtDisproofFact {
                    key_lo: e.key_lo,
                    key_hi: e.key_hi,
                    is_or: e.is_or(),
                    hand_atk: e.hand_atk,
                    hand_def: e.hand_def,
                    amount: e.amount_val(),
                    best_mv: e.best_mv(),
                });
            }
        }
        out
    }

    /// Verified solve: runs the raw search, then only returns a definite
    /// verdict together with a certificate accepted by an independent,
    /// replay-based verifier.
    ///
    /// - `Mate`: a `ProofDag` extracted from the TT and accepted by
    ///   `check_proof_dag_for_controlled` + `verify_proof_dag_covering`.
    /// - `NoMate`: a [`DisproofCertificate`] (positional defender
    ///   strategy) extracted from the TT and accepted by
    ///   [`verify_disproof_certificate`], which does not consult the TT.
    ///
    /// Any certification failure downgrades the verdict to `Unknown`.
    /// This is the only `TtSolver` entry point whose definite verdicts may
    /// be consumed as determinations.
    pub fn solve_verified(
        &mut self,
        board: &Board,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        let raw = self.solve(board);
        self.certify_raw(board, raw, ctl)
    }

    /// TEST-ONLY fault injection (feature `fault-injection`, never
    /// enabled in production builds): run the genuine raw search, then
    /// lie about its verdict and hand the falsified outcome to the same
    /// certification path [`TtSolver::solve_verified`] uses. This
    /// simulates the failure the verified boundary exists to contain —
    /// a wrong raw `Mate` / `NoMate` — and lets tests prove, at the
    /// public API boundary, that the falsified claim cannot escape as
    /// a definite verdict: certification either produces a genuine
    /// certificate for the claimed direction or downgrades to
    /// `Unknown` (see `tests/tt_fault_injection_tests.rs`).
    #[cfg(feature = "fault-injection")]
    pub fn solve_verified_with_injected_raw_verdict(
        &mut self,
        board: &Board,
        injected: TtRawVerdict,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        let mut raw = self.solve(board);
        raw.verdict = injected;
        self.certify_raw(board, raw, ctl)
    }

    /// Certification half of [`TtSolver::solve_verified`]: turn a raw
    /// search outcome into a verified verdict by extracting the
    /// certificate for the claimed direction and passing it through
    /// the independent replay-based verifiers. Any certification
    /// failure downgrades to [`TtVerifiedVerdict::Unknown`]; a control
    /// abort propagates as `Err` (callers map it to `Unknown`).
    fn certify_raw(
        &mut self,
        board: &Board,
        raw: TtSearchStats,
        ctl: &mut Control,
    ) -> Result<TtVerifiedStats, StopReason> {
        self.reprove_depth_limited = false;
        let (verdict, verified_proof) = match raw.verdict {
            TtRawVerdict::Mate => match self.extract_proof_dag(board, ctl)? {
                Some((dag, _root_id)) => match crate::proof::verify_proof_dag_strict(
                    board,
                    &dag,
                    self.attacker_color,
                    ctl,
                )? {
                    Some(vp) => (TtVerifiedVerdict::Mate(Arc::new(dag)), Some(vp)),
                    None => (TtVerifiedVerdict::Unknown, None),
                },
                None => (TtVerifiedVerdict::Unknown, None),
            },
            TtRawVerdict::NoMate => match self.extract_disproof_certificate(board, ctl)? {
                Some(cert) if verify_disproof_certificate(board, &cert, ctl)? => {
                    (TtVerifiedVerdict::NoMate(cert), None)
                }
                _ => (TtVerifiedVerdict::Unknown, None),
            },
            TtRawVerdict::Unknown => (TtVerifiedVerdict::Unknown, None),
        };
        Ok(TtVerifiedStats {
            verdict,
            raw,
            reprove_depth_limited: self.reprove_depth_limited,
            verified_proof,
        })
    }

    /// Research-only access to the raw, unverified TT search
    /// ([`TtSearchStats`] carrying a [`TtRawVerdict`]).
    ///
    /// This entry point exists for benchmarks and differential studies
    /// that need to observe what the TT search claims *before*
    /// certification (e.g. `examples/tt_cert_perf.rs`). It is behind
    /// the `research-tt-raw` feature so that the default public API of
    /// this crate returns only verified verdicts
    /// ([`TtSolver::solve_verified`]); a raw `Mate` / `NoMate` is never
    /// a determination and must not be presented to consumers as one
    /// (finding F5).
    #[cfg(feature = "research-tt-raw")]
    pub fn solve_unverified(&mut self, board: &Board) -> TtSearchStats {
        self.solve(board)
    }

    /// Extract a positional defender strategy (see
    /// [`DisproofCertificate`]) for a position the raw search reported as
    /// `NoMate`. It follows the replies the search refuted the checks with;
    /// the certificate stands on its own and must still pass
    /// [`verify_disproof_certificate`]. Returns `None` when no strategy
    /// can be extracted.
    pub fn extract_disproof_certificate(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<DisproofCertificate>, StopReason> {
        self.attacker_color = root.turn;
        let mut work = root.clone();
        work.rehash();
        let mut x = Losses {
            cert: DisproofCertificate {
                attacker: root.turn,
                choices: HashMap::new(),
                or_nodes: HashSet::new(),
                and_nodes: HashSet::new(),
            },
            hands: KeyMap::default(),
            visits: 0,
        };
        let path = std::mem::take(&mut self.path);
        let path_counts = std::mem::replace(&mut self.path_counts, [0u16; 256]);
        let found = self.extract_loss(&mut work, true, &mut x, ctl);
        self.path = path;
        self.path_counts = path_counts;
        Ok(found?.then_some(x.cert))
    }

    /// Add a strategy that saves the defender at `board` to `x`. `Ok(false)`
    /// if the search cannot find one.
    fn extract_loss(
        &mut self,
        board: &mut Board,
        is_or: bool,
        x: &mut Losses,
        ctl: &mut Control,
    ) -> Result<bool, StopReason> {
        if self.is_covered(board, x) {
            return Ok(true);
        }
        let bytes = disproof_cert_bytes(&x.cert);
        ctl.step()?;
        ctl.check_memory(bytes)?;
        if self.path.len() > MAX_EXTRACT_DEPTH || bytes > self.tt.bytes() / 4 {
            return Ok(false);
        }
        let mut moves = self.move_buffers.pop().unwrap_or_default();
        self.enter(board);
        let mut found = Ok(true);
        if is_or {
            checking_moves_into(board, &mut moves);
        } else {
            let reply = self.refutation(board, &mut moves, x, ctl);
            moves.clear();
            moves.extend(reply.as_ref().ok().copied().flatten());
            found = reply.map(|mv| mv.is_some());
        }
        for &mv in &moves {
            if found != Ok(true) {
                break;
            }
            let undo = board.make_move(mv);
            found = self.extract_loss(board, !is_or, x, ctl);
            board.unmake_move(mv, undo);
        }
        self.leave();
        if found == Ok(true) {
            let key = ExactBoardKey::from_replay(board);
            if is_or {
                x.cert.or_nodes.insert(key);
            } else {
                x.cert.and_nodes.insert(key);
                x.cert.choices.insert(key, moves[0]);
            }
            x.hands
                .entry((board.board_hash, board.board_hash2))
                .or_default()
                .push(self.packed_hands(board));
        }
        self.move_buffers.push(moves);
        found
    }

    /// Whether a position of the certificate, or of the current line, which
    /// is about to become one, covers `board`.
    fn is_covered(&self, board: &Board, x: &Losses) -> bool {
        let (atk, def) = self.packed_hands(board);
        self.circle(board.board_hash, atk, false).is_some()
            || (x.hands.get(&(board.board_hash, board.board_hash2))).is_some_and(|known| {
                (known.iter()).any(|&(a, d)| hand_geq(a, atk) && hand_geq(def, d))
            })
    }

    fn packed_hands(&self, board: &Board) -> HandPair {
        (
            pack_hand(board.hand(self.attacker_color)),
            pack_hand(board.hand(self.attacker_color.opp())),
        )
    }

    /// A reply that saves the defender at `board`, the end of the current
    /// line: one that adds nothing to `x`, or the one the search has found or
    /// finds now. `replies` is only a buffer.
    #[inline(never)]
    fn refutation(
        &mut self,
        board: &mut Board,
        replies: &mut Vec<Move>,
        x: &mut Losses,
        ctl: &mut Control,
    ) -> Result<Option<Move>, StopReason> {
        evasion_moves_into(board, replies, &mut self.interpositions);
        replies.append(&mut self.interpositions);
        for &mv in replies.iter() {
            let undo = board.make_move(mv);
            let covered = self.is_covered(board, x);
            board.unmake_move(mv, undo);
            if covered {
                return Ok(Some(mv));
            }
        }
        let mut reply = self.known_refutation(board);
        if reply.is_none() {
            let saved_budget = self.visit_budget;
            let saved_deadline = self.deadline;
            let saved_aborted = self.aborted;
            let saved_depth_limited = self.depth_limited;
            let saved_visits = self.visits;
            self.visit_budget = (REPROVE_VISITS.0.saturating_sub(x.visits))
                .min(REPROVE_VISITS.1)
                .min(ctl.remaining_budget().unwrap_or(u64::MAX));
            self.deadline = ctl.deadline().or(saved_deadline);
            self.visits = 0;
            self.aborted = false;
            let dn = self
                .search_inner(board, false, INF, INF, ctl.stop_flag())
                .dn;
            let lost = !self.aborted && dn == 0;
            x.visits += self.visits;
            ctl.charge_nodes(self.visits);
            self.visit_budget = saved_budget;
            self.deadline = saved_deadline;
            self.aborted = saved_aborted;
            self.depth_limited = saved_depth_limited;
            self.visits = saved_visits;
            if !lost {
                ctl.check_now()?;
                return Ok(None);
            }
            reply = self.known_refutation(board);
        }
        Ok(reply.filter(|mv| replies.contains(mv)))
    }

    /// The reply that the search has refuted the defender node `board` with,
    /// the end of the current line.
    fn known_refutation(&self, board: &Board) -> Option<Move> {
        let keys = (board.board_hash, board.board_hash2);
        let known = (self.tt).refutation(keys, self.packed_hands(board), self.use_dominance);
        known.or_else(|| {
            let (line, slot, tag) = self.line_slot();
            let r = &self.line_results[slot];
            let mv = (self.line_tags[slot] == tag && r.line == line && !r.won).then_some(r.mv)?;
            unpack_move(mv)
        })
    }
}

/// A defender's strategy on its way from the search into a certificate.
struct Losses {
    cert: DisproofCertificate,
    /// The hands with which a board is in the certificate.
    hands: KeyMap<(u64, u64), Vec<HandPair>>,
    /// Visits spent on finding again what the table lost.
    visits: u64,
}

/// Extract a positional defender strategy (`DisproofCertificate`) using a
/// caller-supplied guidance priority `or_priority` (smaller value = tried first)
/// to order candidate evasions. Guidance affects ordering only; the resulting
/// certificate must always be verified independently with
/// [`verify_disproof_certificate`].
pub(crate) fn extract_disproof_certificate_guided<F>(
    root: &Board,
    ctl: &mut Control,
    mut or_priority: F,
) -> Result<Option<DisproofCertificate>, StopReason>
where
    F: FnMut(&Board) -> u32,
{
    let mut cert = DisproofCertificate {
        attacker: root.turn,
        choices: HashMap::new(),
        or_nodes: HashSet::new(),
        and_nodes: HashSet::new(),
    };
    let mut failed: HashSet<ExactBoardKey> = HashSet::new();
    let mut on_stack: HashSet<ExactBoardKey> = HashSet::new();
    let mut work = root.clone();
    let ok = extract_disproof_rec_guided(
        &mut work,
        true,
        &mut cert,
        &mut failed,
        &mut on_stack,
        ctl,
        0,
        &mut or_priority,
    )?;
    Ok(if ok { Some(cert) } else { None })
}

#[allow(clippy::too_many_arguments)]
fn extract_disproof_rec_guided<F>(
    board: &mut Board,
    is_or: bool,
    cert: &mut DisproofCertificate,
    failed: &mut HashSet<ExactBoardKey>,
    on_stack: &mut HashSet<ExactBoardKey>,
    ctl: &mut Control,
    depth: usize,
    or_priority: &mut F,
) -> Result<bool, StopReason>
where
    F: FnMut(&Board) -> u32,
{
    if depth > MAX_EXTRACT_DEPTH {
        // Depth-capped failure (finding F1): soundness is
        // unaffected (extraction success proves nothing without
        // verification); only completeness is lost, degrading the
        // verdict to Unknown.
        return Ok(false);
    }
    ctl.step()?;
    let cert_bytes = disproof_cert_bytes(cert)
        .saturating_add(
            failed
                .len()
                .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
        )
        .saturating_add(
            on_stack
                .len()
                .saturating_mul(std::mem::size_of::<ExactBoardKey>()),
        );
    ctl.check_memory(cert_bytes)?;
    let key = ExactBoardKey::from_board(board);
    if (is_or && cert.or_nodes.contains(&key)) || (!is_or && cert.and_nodes.contains(&key)) {
        return Ok(true);
    }
    if failed.contains(&key) {
        return Ok(false);
    }
    if on_stack.contains(&key) {
        // Coinductive assumption: a cycle back to an ancestor is a
        // candidate repetition line. The assumption is only ever
        // discharged by the independent certificate verification;
        // extraction success alone proves nothing.
        return Ok(true);
    }
    on_stack.insert(key);
    let ok = if is_or {
        let mut all = true;
        for mv in checking_moves(board) {
            let undo = board.make_move(mv);
            let sub = extract_disproof_rec_guided(
                board,
                false,
                cert,
                failed,
                on_stack,
                ctl,
                depth + 1,
                or_priority,
            );
            board.unmake_move(mv, undo);
            if !sub? {
                all = false;
                break;
            }
        }
        all
    } else {
        let (real, inter) = evasion_moves(board);
        let mut evasions: Vec<Move> = real;
        evasions.extend(inter);
        // Guidance: prefer evasions that immediately close a cycle (`on_stack`)
        // or merge into an already-certified OR position (`cert.or_nodes`),
        // then TT-proven disproofs, then non-drop evasions (which avoid handing
        // new pieces to the attacker), then drop interpositions, ordered by
        // `or_priority` within each tier. Ordering only; every candidate is
        // still explored on failure.
        let mut scored: Vec<(u8, u32, Move)> = Vec::with_capacity(evasions.len());
        for mv in evasions {
            let undo = board.make_move(mv);
            let ck = ExactBoardKey::from_board(board);
            let (tier, prio) = if cert.or_nodes.contains(&ck) || on_stack.contains(&ck) {
                (0u8, 0u32)
            } else if failed.contains(&ck) {
                (4u8, u32::MAX)
            } else {
                let p = or_priority(board);
                if p == 0 {
                    (1u8, 0u32)
                } else if mv.from.is_some() {
                    (2u8, p)
                } else {
                    (3u8, p)
                }
            };
            board.unmake_move(mv, undo);
            scored.push((tier, prio, mv));
        }
        scored.sort_by_key(|&(tier, prio, _)| (tier, prio));
        let mut chosen = None;
        for (_, _, mv) in scored {
            let undo = board.make_move(mv);
            let sub = extract_disproof_rec_guided(
                board,
                true,
                cert,
                failed,
                on_stack,
                ctl,
                depth + 1,
                or_priority,
            );
            board.unmake_move(mv, undo);
            if sub? {
                chosen = Some(mv);
                break;
            }
        }
        match chosen {
            Some(mv) => {
                cert.choices.insert(key, mv);
                true
            }
            None => false,
        }
    };
    on_stack.remove(&key);
    if ok {
        if is_or {
            cert.or_nodes.insert(key);
        } else {
            cert.and_nodes.insert(key);
        }
    } else {
        failed.insert(key);
    }
    Ok(ok)
}

impl TtSolver {
    /// Put `board` at the end of the current line.
    fn enter(&mut self, board: &Board) {
        let before = self.path.last().map_or(self.line_start, |step| step.line);
        let mut z = (before ^ board.hash).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        self.path.push(Step {
            board: board.board_hash,
            board2: board.board_hash2,
            atk: pack_hand(board.hand(self.attacker_color)),
            def: pack_hand(board.hand(self.attacker_color.opp())),
            line: z ^ (z >> 32),
        });
        self.path_counts[(board.board_hash & 255) as usize] += 1;
        prefetch((&raw const self.recent[self.recent_slot(board)]).cast());
    }

    /// Where in `recent` the node `board` belongs.
    fn recent_slot(&self, board: &Board) -> usize {
        board.hash as usize & (self.recent.len() - 1)
    }

    fn leave(&mut self) {
        if let Some(step) = self.path.pop() {
            self.path_counts[(step.board & 255) as usize] -= 1;
        }
    }

    /// Whether a position comes back to one of the current line, that is, to
    /// the same board with the same side to move, and what this makes it.
    ///
    /// If the attacker holds no more than before, it is lost: a mate from
    /// here would have worked from there without the detour. If the attacker
    /// holds more, it is won: the same moves win pieces again and again until
    /// the defender has none left to give, and the way out then is among the
    /// other replies, which the earlier position has to refute anyway. Either
    /// result rests on the earlier position. `may_win` allows the second one.
    #[inline]
    fn circle(&self, board_hash: u64, atk: u32, may_win: bool) -> Option<(bool, Anchor)> {
        if self.path_counts[(board_hash & 255) as usize] == 0 {
            return None;
        }
        for (i, step) in self.path.iter().enumerate().rev() {
            if step.board != board_hash {
                continue;
            }
            let won = if step.atk == atk || self.use_dominance && hand_geq(step.atk, atk) {
                false
            } else if may_win && self.use_dominance && hand_geq(atk, step.atk) {
                true
            } else {
                continue;
            };
            return Some((won, i as Anchor));
        }
        None
    }

    #[inline]
    fn is_barred(&self, hash: u64) -> bool {
        !self.barred.is_empty() && self.barred.contains(&hash)
    }

    /// The slot of the results that rest on the current line, and its tag.
    fn line_slot(&self) -> (u64, usize, u8) {
        let line = self.path.last().map_or(self.line_start, |step| step.line);
        let slot = line as usize & (self.line_results.len() - 1);
        (line, slot, (line >> 56) as u8 | 1)
    }

    fn won(&mut self, win: Win, anchor: Anchor) -> SearchNodeOut {
        self.win = win;
        SearchNodeOut {
            pn: 0,
            dn: INF,
            anchor,
        }
    }

    fn lost(&mut self, hands: HandPair, anchor: Anchor) -> SearchNodeOut {
        self.win.hands = hands;
        SearchNodeOut {
            pn: INF,
            dn: 0,
            anchor,
        }
    }

    /// The result found earlier for the node at the end of the current line.
    fn line_result(&mut self) -> Option<SearchNodeOut> {
        let (line, slot, tag) = self.line_slot();
        if self.line_tags[slot] != tag || self.line_results[slot].line != line {
            return None;
        }
        let r = self.line_results[slot];
        Some(if r.won {
            self.won(r.win, r.anchor)
        } else {
            self.lost(r.win.hands, r.anchor)
        })
    }

    /// Keep the win of the node at the end of the current line, which rests
    /// on the position at `anchor`.
    fn keep_win(&mut self, anchor: Anchor, win: Win, mv: Option<Move>) {
        let (line, slot, tag) = self.line_slot();
        self.line_tags[slot] = tag;
        self.line_results[slot] = LineResult {
            line,
            anchor,
            won: true,
            win,
            mv: pack_move(mv),
        };
    }

    /// Likewise its loss.
    fn keep_loss(&mut self, anchor: Anchor, hands: HandPair, mv: Option<Move>) {
        let (line, slot, tag) = self.line_slot();
        self.line_tags[slot] = tag;
        self.line_results[slot] = LineResult {
            line,
            anchor,
            won: false,
            win: Win {
                hands,
                ..Win::default()
            },
            mv: pack_move(mv),
        };
    }

    /// The node at the end of the current line, `depth` moves below one that
    /// is now won for good, is won by `win_mv` or against any reply. Parts of
    /// the proof go back to positions in it. Only this line knows those
    /// parts, and it is about to be left. They now hold anywhere, so enter
    /// them in the table for whoever follows the proof.
    fn settle_circles(
        &mut self,
        board: &mut Board,
        win_mv: Option<Move>,
        circles: &Circles,
        depth: u32,
    ) {
        let mut moves = self.move_buffers.pop().unwrap_or_default();
        moves.clear();
        if let Some(mv) = win_mv {
            moves.push(mv);
        } else {
            evasion_moves_into(board, &mut moves, &mut self.interpositions);
            moves.append(&mut self.interpositions);
        }
        for &mv in &moves {
            let undo = board.make_move(mv);
            self.settle_circle(board, win_mv.is_none(), circles, depth + 1);
            board.unmake_move(mv, undo);
        }
        self.move_buffers.push(moves);
    }

    /// [`Self::settle_circles`] from `board`, the next position.
    fn settle_circle(&mut self, board: &mut Board, is_or: bool, circles: &Circles, depth: u32) {
        let atk = pack_hand(board.hand(self.attacker_color));
        let def = pack_hand(board.hand(self.attacker_color.opp()));
        if self.circle(board.board_hash, atk, true).is_some() {
            return;
        }
        let spare = if hand_geq(atk, circles.spare) {
            circles.spare
        } else {
            0
        };
        let win = Win {
            hands: (atk - spare, def + spare),
            plies: circles.plies(depth, packed_count(spare)),
            open: 0,
        };
        let known = self.tt.lookup_keys(
            board.board_hash,
            board.board_hash2,
            win.hands.0,
            win.hands.1,
            is_or,
            true,
        );
        if let LookupHit::Proven { win: known, .. } = known {
            let (need, least) = (win.hands.0, known.hands.0);
            if known.plies.within(least, win.plies, need, need) {
                return;
            }
        }
        self.enter(board);
        let (line, slot, _) = self.line_slot();
        let result = self.line_results[slot];
        if result.line == line && result.won {
            let win_mv = unpack_move(result.mv);
            debug_assert_eq!(win_mv.is_some(), is_or);
            self.settle_circles(board, win_mv, circles, depth);
            self.store_proof(board, is_or, win, win_mv, 1);
        }
        self.leave();
    }

    /// Count one visit. Returns `false` and aborts when the budget is used up
    /// or the search was stopped.
    #[inline]
    fn count_visit(&mut self, ext_stop: Option<&AtomicBool>) -> bool {
        self.visits += 1;
        if self.team.is_some() {
            if self.visits.is_multiple_of(64) {
                let team = self.team.clone().expect("there is one");
                return self.check_in(&team, ext_stop);
            }
            return !self.aborted;
        }
        if self.visits > self.visit_budget
            || ((self.visits == 1 || self.visits.is_multiple_of(64))
                && self.cancelled_with(ext_stop))
        {
            self.aborted = true;
        }
        !self.aborted
    }

    /// Append the children for `moves` to the arena. Unseen checks among
    /// `recalled` start out closer to a mate.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn init_children(
        &mut self,
        board: &mut Board,
        moves: &[Move],
        child_is_or: bool,
        parent_atk_bits: u32,
        parent_def_bits: u32,
        recalled: &Recalled,
        kept: Option<(usize, usize)>,
    ) {
        let first = self.child_arena.len();
        // Hash all children first, so that every lookup finds its tags
        // already on their way into the cache.
        for &mv in moves {
            let (hash, board_hash, board_hash2, captured) = board.peek_move_hashes(mv);
            self.tt.prefetch(board_hash);
            let (atk_bits, def_bits) = if child_is_or {
                (
                    parent_atk_bits,
                    adjust_packed_hand_forward(parent_def_bits, mv, captured),
                )
            } else {
                (
                    adjust_packed_hand_forward(parent_atk_bits, mv, captured),
                    parent_def_bits,
                )
            };
            self.child_arena.push(ChildState {
                mv,
                captured,
                hash,
                board_hash,
                board_hash2,
                atk_bits,
                def_bits,
                pn: INF,
                dn: 0,
                anchor: FREE,
                win: Win::default(),
                min_dist: MIN_DIST_MAX,
                amount: 0,
                blocked: false,
            });
        }
        let mut view = None;
        for i in 0..moves.len() {
            // Where the move stood before the hint came first.
            let at = kept.map(|(slot, hint_at)| {
                let n = match i {
                    0 => hint_at,
                    i if i == hint_at => 0,
                    i => i,
                };
                (slot, n)
            });
            let seen = at
                .map(|(slot, n)| self.recent[slot].looks[n])
                .filter(|look| look.pn > 0)
                .map(|look| (u32::from(look.pn), u32::from(look.dn)));
            let made = self.value_child(board, first + i, child_is_or, recalled, &mut view, seen);
            // A path-independent escape settles AND. At OR the choice
            // must still favour the shortest proof: only mate on this
            // move cannot be improved by a later sibling.
            let c = &self.child_arena[first + i];
            if c.anchor == FREE
                && if child_is_or {
                    c.dn == 0
                } else {
                    c.pn == 0 && c.win.plies_with(c.atk_bits) == 0
                }
            {
                self.child_arena.truncate(first + i + 1);
                return;
            }
            if let (Some((slot, n)), Some((pn, dn))) = (at, made) {
                if let (Ok(pn), Ok(dn)) = (u8::try_from(pn), u8::try_from(dn)) {
                    let look = &mut self.recent[slot].looks[n];
                    (look.pn, look.dn) = (pn, dn);
                }
            }
        }
    }

    /// Give the child in `slot` of the arena what the table knows about it,
    /// or else what it looks like. If this takes a new static estimate because
    /// none was `seen`, return it.
    fn value_child(
        &mut self,
        board: &mut Board,
        slot: usize,
        child_is_or: bool,
        recalled: &Recalled,
        view: &mut Option<Option<CheckView>>,
        seen: Option<(u32, u32)>,
    ) -> Option<(u32, u32)> {
        let &ChildState {
            mv,
            captured,
            hash,
            board_hash,
            board_hash2,
            atk_bits,
            def_bits,
            ..
        } = &self.child_arena[slot];
        if self.is_barred(hash) {
            let child = &mut self.child_arena[slot];
            child.blocked = true;
            child.anchor = STUCK;
            return None;
        }
        let known = self.tt.lookup_keys(
            board_hash,
            board_hash2,
            atk_bits,
            def_bits,
            child_is_or,
            self.use_dominance,
        );
        let floor = match known {
            LookupHit::Proven { win, via_dom, .. } => {
                self.dom_proof_hits += u64::from(via_dom);
                self.child_arena[slot].win(win);
                return None;
            }
            LookupHit::Disproven {
                atk_cap,
                def_need,
                via_dom,
            } => {
                self.dom_disproof_hits += u64::from(via_dom);
                self.child_arena[slot].lose((atk_cap, def_need));
                return None;
            }
            LookupHit::Exact { .. } => 0,
            LookupHit::Miss { floor } => floor,
        };
        if let Some((won, anchor)) = self.circle(board_hash, atk_bits, true) {
            let child = &mut self.child_arena[slot];
            child.anchor = anchor;
            if won {
                child.win(Win {
                    hands: (PACKED_NO_HAND, PACKED_MAX_HAND),
                    ..Win::default()
                });
            } else {
                child.lose((PACKED_MAX_HAND, PACKED_NO_HAND));
            }
            return None;
        }
        if let LookupHit::Exact {
            pn,
            dn,
            min_dist,
            amount,
            ..
        } = known
        {
            let child = &mut self.child_arena[slot];
            child.pn = pn.min(EST_CLAMP);
            child.dn = dn.min(EST_CLAMP);
            child.min_dist = min_dist;
            child.amount = amount;
            return None;
        }

        let likely = !child_is_or && recalled.contains(board, mv);
        if let Some((pn, dn)) = seen {
            self.child_arena[slot].open(pn, dn, floor, likely);
            return None;
        }
        if !child_is_or && view.is_none() {
            *view = Some(CheckView::new(board));
        }
        let counted = (view.as_ref().and_then(Option::as_ref)).map(|v| v.replies(board, mv));
        if let Some((evasions, backed)) = counted.filter(|&(n, _)| n != (0, 0)) {
            let (pn, dn) = estimate_check(captured, evasions, backed);
            self.child_arena[slot].open(pn, dn, floor, likely);
            return Some((pn, dn));
        }
        let was_king_move = mv.from == board.king_sq(board.turn);
        let undo = board.make_move_hashed(mv, [hash, board_hash, board_hash2]);
        debug_assert_eq!(hash, board.compute_hash());
        debug_assert_eq!((board_hash, board_hash2), board.compute_board_hashes());
        debug_assert_eq!(atk_bits, pack_hand(board.hand(self.attacker_color)));
        debug_assert_eq!(def_bits, pack_hand(board.hand(self.attacker_color.opp())));
        debug_assert!(child_is_or || !any_evasion(board) == is_mated(board));
        let evasions = (!child_is_or).then(|| count_evasions(board));
        let win = if child_is_or {
            self.look_for_mate(board, atk_bits, def_bits)
        } else {
            (evasions == Some((0, 0))).then(|| self.store_mated(board, atk_bits, def_bits))
        };
        let look = if let Some(win) = win {
            self.child_arena[slot].win(win);
            None
        } else {
            let (pn, dn) = self.static_eval(board, mv, captured, evasions, was_king_move);
            self.child_arena[slot].open(pn, dn, floor, likely);
            Some((pn, dn))
        };
        board.unmake_move(mv, undo);
        look
    }

    /// Static `(pn, dn)` of the unseen position `child` reached by `mv`.
    /// `evasions` counts the replies to a check.
    #[inline]
    fn static_eval(
        &mut self,
        child: &Board,
        mv: Move,
        captured: Option<Piece>,
        evasions: Option<(u32, u32)>,
        was_king_move: bool,
    ) -> (u32, u32) {
        let def_color = self.attacker_color.opp();
        let t_est = self.profile_est.then(Instant::now);
        let estimate = if let Some(evasions) = evasions {
            let counts = count_attackers_both(child, mv.to);
            let backed = counts[self.attacker_color as usize] >= counts[def_color as usize];
            estimate_check(captured, evasions, backed)
        } else {
            // This one counts in units of 2.
            let (pn, dn) = static_eval_or_post(child, mv, captured, was_king_move, def_color);
            (UNIT / 2 * pn, UNIT / 2 * dn)
        };
        if let Some(t0) = t_est {
            self.est_calls += 1;
            let est_elapsed = t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            self.est_ns += est_elapsed;
            let est_depth = (self.path.len() + 1).min(255);
            self.est_calls_by_depth[est_depth] += 1;
            self.est_ns_by_depth[est_depth] += est_elapsed;
        }
        estimate
    }

    fn search_node(
        &mut self,
        board: &mut Board,
        is_or: bool,
        thpn: u32,
        thdn: u32,
        ext_stop: Option<&AtomicBool>,
    ) -> SearchNodeOut {
        if self.depth_base.saturating_add(self.path.len()) >= self.max_search_depth {
            self.aborted = true;
            self.depth_limited = true;
            return SearchNodeOut::open(1, 1);
        }
        if !self.count_visit(ext_stop) {
            return SearchNodeOut::open(1, 1);
        }

        self.enter(board);
        let depth = self.path.len().min(255);
        self.depth_visits[depth] += 1;
        if self.path.len() > self.max_depth {
            self.max_depth = self.path.len();
        }
        let res = self.search_inner(board, is_or, thpn, thdn, ext_stop);
        self.leave();
        res
    }

    /// Look for a mate in one at the attacker node `board`. Record it and
    /// return the node's proof.
    fn look_for_mate(&mut self, board: &mut Board, atk_bits: u32, def_bits: u32) -> Option<Win> {
        let mv = contact_mate(board)?;
        let captured = mv.from.and(board.squares[mv.to as usize]);
        let undo = board.make_move(mv);
        let mated_atk = pack_hand(board.hand(self.attacker_color));
        let mated_def = pack_hand(board.hand(self.attacker_color.opp()));
        let (atk, def) = self.store_mated(board, mated_atk, mated_def).hands;
        board.unmake_move(mv, undo);
        let win = Win {
            hands: (adjust_packed_hand_back(atk, mv, captured), def),
            plies: Plies::before(0),
            open: 0,
        };
        let stored = if self.use_dominance {
            win
        } else {
            Win {
                hands: (atk_bits, def_bits),
                ..win
            }
        };
        self.store_proof(board, true, stored, Some(mv), 1);
        Some(win)
    }

    /// Record the checkmated defender node `board` and return its proof.
    fn store_mated(&mut self, board: &Board, atk_bits: u32, def_bits: u32) -> Win {
        let (stored, hands) = if self.use_dominance {
            let cap = packed_def_cap_at_mated(board, def_bits);
            ((PACKED_NO_HAND, cap), (PACKED_NO_HAND, cap))
        } else {
            ((atk_bits, def_bits), (PACKED_NO_HAND, def_bits))
        };
        let mated = |hands| Win {
            hands,
            ..Win::default()
        };
        self.store_proof(board, false, mated(stored), None, 1);
        mated(hands)
    }

    /// Record that the attacker wins `board`.
    fn store_proof(
        &mut self,
        board: &Board,
        is_or: bool,
        win: Win,
        win_mv: Option<Move>,
        amount: u32,
    ) {
        self.tt.store(
            board.board_hash,
            board.board_hash2,
            is_or,
            win.hands.0,
            win.hands.1,
            0,
            win.plies.pack(),
            amount,
            win_mv,
            self.use_dominance,
        );
    }

    /// Proof hands of the defender node `board`, given the least attacker's
    /// hand and the largest defender's hand its replies were refuted with.
    fn defend_proof_hands(&self, board: &Board, need: u32, cap: u32, def_bits: u32) -> HandPair {
        let cap = if self.use_dominance {
            packed_set_open(
                packed_max(cap, def_bits),
                def_bits,
                interposition_drop_kinds(board),
                PACKED_NO_HAND,
            )
        } else {
            def_bits
        };
        (need, cap)
    }

    fn search_inner(
        &mut self,
        board: &mut Board,
        is_or: bool,
        thpn: u32,
        thdn: u32,
        ext_stop: Option<&AtomicBool>,
    ) -> SearchNodeOut {
        let visits_at_entry = self.visits;
        let cur_atk_bits = pack_hand(board.hand(self.attacker_color));
        let cur_def_bits = pack_hand(board.hand(self.attacker_color.opp()));

        // The table's proof of a node to be proven again is of no use.
        let hint_mv = if self.barred.is_empty() || self.path.len() > 1 {
            match self.tt.lookup_keys(
                board.board_hash,
                board.board_hash2,
                cur_atk_bits,
                cur_def_bits,
                is_or,
                self.use_dominance,
            ) {
                LookupHit::Proven { win, via_dom, .. } => {
                    if via_dom {
                        self.dom_proof_hits += 1;
                    }
                    return self.won(win, FREE);
                }
                LookupHit::Disproven {
                    atk_cap,
                    def_need,
                    via_dom,
                } => {
                    if via_dom {
                        self.dom_disproof_hits += 1;
                    }
                    return self.lost((atk_cap, def_need), FREE);
                }
                LookupHit::Exact { best_mv, .. } => best_mv,
                LookupHit::Miss { .. } => None,
            }
        } else {
            None
        };

        let around = (is_or && self.use_dominance)
            .then(|| self.memory.surroundings(board))
            .flatten();
        if let Some(at) = &around {
            self.memory.prefetch(at);
        }
        if let Some(known) = self.line_result() {
            return known;
        }
        let recalled = around
            .as_ref()
            .map_or_else(Recalled::default, |at| self.memory.recall(at));
        if let (None, Some(at), true) = (hint_mv, &around, recalled.close) {
            let mut budget = FIRST_RECALL;
            if let Some(win) = self.recall_checks(board, at, &recalled, &mut budget) {
                return self.won(win, FREE);
            }
        }

        let mut moves = self.move_buffers.pop().unwrap_or_default();
        // One of two mirrored checks may be barred.
        let drop_mirrored = self.barred.is_empty();
        let kept = drop_mirrored.then(|| self.recent_slot(board));
        let awake = match kept.map(|slot| &self.recent[slot]) {
            Some(r) if r.len > 0 && r.key == board.hash && r.check == board.board_hash2 as u16 => {
                moves.clear();
                moves.extend(
                    r.looks[..usize::from(r.len)]
                        .iter()
                        .map(|look| unpack_move(look.mv).expect("a kept move")),
                );
                usize::from(r.awake)
            }
            _ => {
                let awake = self.generate_moves(board, is_or, drop_mirrored, &mut moves);
                if let Some(r) = kept.map(|slot| &mut self.recent[slot]) {
                    r.len = 0;
                    if moves.len() <= Recent::MOST {
                        r.key = board.hash;
                        r.check = board.board_hash2 as u16;
                        r.len = moves.len() as u8;
                        r.awake = awake as u8;
                        for (look, &mv) in r.looks.iter_mut().zip(&moves) {
                            *look = Look {
                                mv: pack_move(Some(mv)),
                                ..Look::default()
                            };
                        }
                    }
                }
                awake
            }
        };
        let kept = kept.filter(|&slot| self.recent[slot].len > 0);
        let res = if moves.is_empty() {
            if is_or {
                self.store_no_check(board, cur_atk_bits, cur_def_bits)
            } else {
                let win = self.store_mated(board, cur_atk_bits, cur_def_bits);
                self.won(win, FREE)
            }
        } else {
            let hint_at = hint_mv
                .and_then(|hint| moves[..awake].iter().position(|&m| m == hint))
                .unwrap_or(0);
            moves.swap(0, hint_at);
            let child_start = self.child_arena.len();
            self.init_children(
                board,
                &moves[..awake],
                !is_or,
                cur_atk_bits,
                cur_def_bits,
                &recalled,
                kept.map(|slot| (slot, hint_at)),
            );
            let res = self.search_inner_loop(
                board,
                is_or,
                thpn,
                thdn,
                ext_stop,
                visits_at_entry,
                cur_atk_bits,
                cur_def_bits,
                around.as_ref(),
                hint_mv,
                &moves,
                child_start,
            );
            self.child_arena.truncate(child_start);
            res
        };
        self.move_buffers.push(moves);
        res
    }

    /// Fill `moves` in search order and return how many of them start
    /// awake; the rest are redundant interpositions that wait until the
    /// awake ones cannot decide the node.
    #[inline(never)]
    fn generate_moves(
        &mut self,
        board: &Board,
        is_or: bool,
        drop_mirrored: bool,
        moves: &mut Vec<Move>,
    ) -> usize {
        if is_or {
            checking_moves_into(board, moves);
            if drop_mirrored && !moves.is_empty() && is_horizontally_symmetric(board) {
                *moves = filter_mirror_duplicate_checks(std::mem::take(moves));
            }
            order_checking_moves(board, moves);
            return moves.len();
        }
        evasion_moves_into(board, moves, &mut self.interpositions);
        if self.delayed_interpositions {
            append_delayed_evasions(board, moves, &mut self.interpositions, true)
        } else {
            moves.append(&mut self.interpositions);
            moves.len()
        }
    }

    /// Record the attacker node `board`, which has no check, as disproven.
    fn store_no_check(&mut self, board: &Board, atk_bits: u32, def_bits: u32) -> SearchNodeOut {
        let (stored, bound) = if self.use_dominance {
            let kinds = check_drop_kinds(board);
            let cap = packed_set_open(PACKED_MAX_HAND, atk_bits, kinds, PACKED_NO_HAND);
            ((cap, PACKED_NO_HAND), (cap, PACKED_NO_HAND))
        } else {
            ((atk_bits, def_bits), (atk_bits, PACKED_NO_HAND))
        };
        self.tt.store(
            board.board_hash,
            board.board_hash2,
            true,
            stored.0,
            stored.1,
            INF,
            0,
            1,
            None,
            self.use_dominance,
        );
        self.lost(bound, FREE)
    }

    /// Try to prove the attacker node `board` with remembered checks alone,
    /// spending `budget` attacker nodes at most, and return its proof.
    ///
    /// Every reply is met, so a success is a proof like any other. What makes
    /// it cheap is that nothing else is tried: replies to one check usually
    /// differ in ways that do not matter to the checks that win.
    fn recall(&mut self, board: &mut Board, budget: &mut i64) -> Option<Win> {
        if self.is_barred(board.hash) {
            return None;
        }
        let atk = pack_hand(board.hand(self.attacker_color));
        let def = pack_hand(board.hand(self.attacker_color.opp()));
        match self
            .tt
            .lookup_keys(board.board_hash, board.board_hash2, atk, def, true, true)
        {
            LookupHit::Proven { win, .. } => return Some(win),
            LookupHit::Disproven { .. } => return None,
            LookupHit::Exact { .. } | LookupHit::Miss { .. } => {}
        }
        *budget -= 1;
        if *budget < 0 || !self.count_visit(None) || self.too_deep() {
            return None;
        }
        if let Some(win) = self.look_for_mate(board, atk, def) {
            return Some(win);
        }
        let around = self.memory.surroundings(board)?;
        let recalled = self.memory.recall(&around);
        if recalled.is_empty() {
            return None;
        }
        self.enter(board);
        let win = self.recall_checks(board, &around, &recalled, budget);
        self.leave();
        win
    }

    fn too_deep(&self) -> bool {
        self.depth_base.saturating_add(self.path.len()) + 1 >= self.max_search_depth
    }

    /// [`Self::recall`] for a node that is already on the current line: play
    /// each of the `recalled` checks and meet all replies.
    fn recall_checks(
        &mut self,
        board: &mut Board,
        around: &Surroundings,
        recalled: &Recalled,
        budget: &mut i64,
    ) -> Option<Win> {
        let mut checks = self.move_buffers.pop().unwrap_or_default();
        checking_moves_into(board, &mut checks);
        let mut won = None;
        'recalled: for &code in recalled.checks() {
            for &mv in &checks {
                if check_code(board, mv) != code {
                    continue;
                }
                let captured = mv.from.and(board.squares[mv.to as usize]);
                let undo = board.make_move(mv);
                let met = self.recall_replies(board, budget);
                board.unmake_move(mv, undo);
                if let Some(met) = met {
                    let (atk, def) = met.hands;
                    let win = Win {
                        hands: (adjust_packed_hand_back(atk, mv, captured), def),
                        plies: Plies::before(met.plies.most),
                        open: 0,
                    };
                    self.store_proof(board, true, win, Some(mv), 1);
                    self.memory.remember(around, code);
                    won = Some(win);
                    break 'recalled;
                }
                if *budget < 0 {
                    break 'recalled;
                }
            }
        }
        self.move_buffers.push(checks);
        won
    }

    /// Meet every reply at the defender node `board` with remembered checks.
    fn recall_replies(&mut self, board: &mut Board, budget: &mut i64) -> Option<Win> {
        let atk = pack_hand(board.hand(self.attacker_color));
        let def = pack_hand(board.hand(self.attacker_color.opp()));
        if self.is_barred(board.hash) || self.circle(board.board_hash, atk, false).is_some() {
            return None;
        }
        match self
            .tt
            .lookup_keys(board.board_hash, board.board_hash2, atk, def, false, true)
        {
            LookupHit::Proven { win, .. } => return Some(win),
            LookupHit::Disproven { .. } => return None,
            LookupHit::Exact { .. } | LookupHit::Miss { .. } => {}
        }
        let mut replies = self.move_buffers.pop().unwrap_or_default();
        evasion_moves_into(board, &mut replies, &mut self.interpositions);
        replies.append(&mut self.interpositions);
        if replies.is_empty() {
            self.move_buffers.push(replies);
            return Some(self.store_mated(board, atk, def));
        }
        self.enter(board);
        let mut need = PACKED_NO_HAND;
        let mut cap = PACKED_MAX_HAND;
        let mut longest = 0;
        let all_met = replies.iter().all(|&mv| {
            let captured = mv.from.and(board.squares[mv.to as usize]);
            let undo = board.make_move(mv);
            let win = if self.circle(board.board_hash, atk, false).is_some() {
                None
            } else {
                self.recall(board, budget)
            };
            board.unmake_move(mv, undo);
            let Some(win) = win else {
                return false;
            };
            need = packed_max(need, win.hands.0);
            cap = packed_min(cap, adjust_packed_hand_back(win.hands.1, mv, captured));
            longest = longest.max(win.plies.most);
            true
        });
        self.leave();
        self.move_buffers.push(replies);
        if !all_met {
            return None;
        }
        let win = Win {
            hands: self.defend_proof_hands(board, need, cap, def),
            plies: Plies::before(longest),
            open: 0,
        };
        self.store_proof(board, false, win, None, 1);
        Some(win)
    }

    /// Try to meet the reply at `slot` of the arena, an open child of the
    /// defender node `board`, with remembered checks.
    fn recall_reply(&mut self, board: &mut Board, slot: usize, mut budget: i64) {
        let (mv, hashes) = {
            let c = &self.child_arena[slot];
            if c.pn == 0 || c.dn == 0 {
                return;
            }
            (c.mv, [c.hash, c.board_hash, c.board_hash2])
        };
        let undo = board.make_move_hashed(mv, hashes);
        let win = self.recall(board, &mut budget);
        board.unmake_move(mv, undo);
        if let Some(win) = win {
            let c = &mut self.child_arena[slot];
            c.anchor = FREE;
            c.win(win);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn search_inner_loop(
        &mut self,
        board: &mut Board,
        is_or: bool,
        mut thpn: u32,
        mut thdn: u32,
        ext_stop: Option<&AtomicBool>,
        visits_at_entry: u64,
        cur_atk_bits: u32,
        cur_def_bits: u32,
        around: Option<&Surroundings>,
        hint_mv: Option<Move>,
        moves: &[Move],
        child_start: usize,
    ) -> SearchNodeOut {
        let cur_depth = (self.path.len().min(usize::from(MIN_DIST_MAX))) as u16;
        let here = self.path.len() as Anchor - 1;
        let mut reply_recall = MIN_RECALL;
        let mut expanded_any = false;
        let mut last_best_mv: Option<Move> = hint_mv;
        if here == 0 {
            self.efforts.clear();
            self.efforts.resize(moves.len(), 0);
            self.turn_ends = u64::MAX;
        }

        loop {
            if self.aborted {
                return SearchNodeOut::open(1, 1);
            }

            let fee = if is_or && self.visits >= self.fee_after {
                fee(board.board_hash)
            } else {
                0
            };
            let children_len = self.child_arena.len() - child_start;
            let deferred_remaining = moves.len() - children_len;
            // The highest position any child goes back to.
            let mut highest = FREE;

            // Fused single pass over `self.child_arena[child_start..]`:
            // computes `highest`, `(pn_n, dn_n, settled_idx)` (both
            // classical sum and `agg_maxcount`), `best_i`, and the global
            // two lowest keys `(min1_val, min1_idx, min2_val)` needed to
            // reconstruct `second_val` identically to the multi-pass loop.
            // `settled_idx` is the child that decides the node and rests on
            // the lowest position; of several winning checks, the shortest.
            let mut mc_k = 0u32;
            let mut best_i: Option<usize> = None;
            let mut best_key = INF;
            let mut min1_val = INF;
            let mut min1_idx: Option<usize> = None;
            let mut min2_val = INF;
            let mut has_old_child = false;
            let mut settled: Option<(usize, Anchor)> = None;
            let mut shortest = i64::MAX;

            let team = self.team.as_deref();
            let (pn_n, dn_n) = if is_or {
                let mut pn_min = INF;
                let mut dn_sum = 0u32;
                let mut dn_max = 0u32;
                for (i, c) in self.child_arena[child_start..].iter().enumerate() {
                    highest = highest.min(c.anchor);
                    let cpn = c.pn;
                    let cdn = c.dn;
                    pn_min = pn_min.min(cpn);
                    if cpn == 0 {
                        let plies = if c.anchor == FREE {
                            c.win.plies_with(c.atk_bits)
                        } else {
                            let circles = Circles::new(&c.win, c.atk_bits, c.def_bits);
                            i64::from(circles.most)
                        };
                        if settled.is_none_or(|(_, anchor)| {
                            c.anchor > anchor || c.anchor == anchor && plies < shortest
                        }) {
                            settled = Some((i, c.anchor));
                            shortest = plies;
                        }
                    }
                    if self.agg_maxcount {
                        if cdn != 0 {
                            mc_k += 1;
                            if cdn > dn_max {
                                dn_max = cdn;
                            }
                        }
                    } else {
                        dn_sum = sat_add(dn_sum, cdn);
                    }
                    let key = crowded(team, c, cpn);
                    if key < min1_val {
                        min2_val = min1_val;
                        min1_val = key;
                        min1_idx = Some(i);
                    } else if key < min2_val {
                        min2_val = key;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.blocked
                        && c.min_dist < MIN_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if cpn != 0 && cdn != 0 && !c.blocked && key < best_key {
                        best_key = key;
                        best_i = Some(i);
                    }
                }
                let dn_agg = if self.agg_maxcount {
                    if mc_k == 0 {
                        0
                    } else {
                        sat_add(dn_max, UNIT * (mc_k - 1))
                    }
                } else {
                    dn_sum
                };
                let pn = if pn_min == 0 { 0 } else { sat_add(pn_min, fee) };
                (pn, dn_agg)
            } else {
                let mut dn_min = INF;
                let mut pn_sum = 0u32;
                let mut pn_max = 0u32;
                for (i, c) in self.child_arena[child_start..].iter().enumerate() {
                    highest = highest.min(c.anchor);
                    let cpn = c.pn;
                    let cdn = c.dn;
                    dn_min = dn_min.min(cdn);
                    if cdn == 0 && settled.is_none_or(|(_, anchor)| c.anchor > anchor) {
                        settled = Some((i, c.anchor));
                    }
                    if self.agg_maxcount {
                        if cpn != 0 {
                            mc_k += 1;
                            if cpn > pn_max {
                                pn_max = cpn;
                            }
                        }
                    } else {
                        pn_sum = sat_add(pn_sum, cpn);
                    }
                    let key = crowded(team, c, cdn);
                    if key < min1_val {
                        min2_val = min1_val;
                        min1_val = key;
                        min1_idx = Some(i);
                    } else if key < min2_val {
                        min2_val = key;
                    }
                    if cpn != 0
                        && cdn != 0
                        && !c.blocked
                        && c.min_dist < MIN_DIST_MAX
                        && c.min_dist <= cur_depth
                    {
                        has_old_child = true;
                    }
                    if cpn != 0 && cdn != 0 && !c.blocked && key < best_key {
                        best_key = key;
                        best_i = Some(i);
                    }
                }
                if deferred_remaining > 0 && dn_min == INF {
                    dn_min = 1;
                }
                let mut pn_agg = if self.agg_maxcount {
                    if mc_k == 0 {
                        0
                    } else {
                        sat_add(pn_max, UNIT * (mc_k - 1))
                    }
                } else {
                    pn_sum
                };
                // The replies still waiting usually fall with the ones before
                // them, so they do not count. They only keep the node open.
                if deferred_remaining > 0 {
                    pn_agg = pn_agg.max(1);
                }
                (pn_agg, dn_min)
            };

            if pn_n == 0 {
                let (mut win, win_mv, anchor) = if is_or {
                    let (wi, anchor) = settled.expect("OR pn==0 must have winning child");
                    let c = &self.child_arena[child_start + wi];
                    let win = c.win;
                    let need = adjust_packed_hand_back(win.hands.0, c.mv, c.captured);
                    let mv = c.mv;
                    if let Some(at) = around {
                        self.memory.remember(at, check_code(board, mv));
                    }
                    let win = Win {
                        hands: (need, win.hands.1),
                        ..win
                    };
                    (win, Some(mv), anchor)
                } else {
                    debug_assert_eq!(self.child_arena.len() - child_start, moves.len());
                    let mut win = Win {
                        hands: (PACKED_NO_HAND, PACKED_MAX_HAND),
                        ..Win::default()
                    };
                    for c in &self.child_arena[child_start..] {
                        let met = c.win;
                        win.hands.0 = packed_max(win.hands.0, met.hands.0);
                        win.hands.1 = packed_min(
                            win.hands.1,
                            adjust_packed_hand_back(met.hands.1, c.mv, c.captured),
                        );
                        win.plies.most = win.plies.most.max(met.plies.most);
                        win.plies.fewer = win.plies.fewer.max(met.plies.fewer);
                        win.open = win.open.max(met.open);
                    }
                    let (need, cap) = win.hands;
                    win.hands = self.defend_proof_hands(board, need, cap, cur_def_bits);
                    (win, None, highest)
                };
                if anchor == FREE {
                    win.plies = Plies::before(win.plies.most);
                } else {
                    win.open += 1;
                    if anchor < here {
                        self.keep_win(anchor, win, win_mv);
                        return self.won(win, anchor);
                    }
                    let circles = Circles::new(&win, cur_atk_bits, cur_def_bits);
                    self.settle_circles(board, win_mv, &circles, 0);
                    let less = packed_count(cur_atk_bits) - packed_count(win.hands.0);
                    win.plies = circles.plies(0, less);
                    win.open = 0;
                }
                let amount = self
                    .visits
                    .saturating_sub(visits_at_entry)
                    .clamp(1, u64::from(u32::MAX)) as u32;
                let stored = if self.use_dominance {
                    win
                } else {
                    Win {
                        hands: (cur_atk_bits, cur_def_bits),
                        ..win
                    }
                };
                self.store_proof(board, is_or, stored, win_mv, amount);
                return self.won(win, FREE);
            }

            if self.path.len() == 1 && self.visits >= self.next_trace {
                self.pn_trace
                    .push((self.start.elapsed().as_millis() as u64, pn_n, dn_n));
                self.next_trace = self.visits.saturating_add(1_000_000);
            }

            if dn_n == 0 {
                let (anchor, ref_mv) = if is_or {
                    (highest, None)
                } else {
                    let (ri, anchor) = settled.expect("AND dn==0 must have refuting child");
                    (anchor, Some(ri))
                };
                if anchor == STUCK {
                    return SearchNodeOut {
                        pn: INF,
                        dn: 0,
                        anchor,
                    };
                }
                let (hands, best_mv) = if let Some(ri) = ref_mv {
                    let c = &self.child_arena[child_start + ri];
                    let (cap, need) = c.win.hands;
                    let need = adjust_packed_hand_back(need, c.mv, c.captured);
                    ((cap, need), Some(c.mv))
                } else {
                    let mut need = PACKED_NO_HAND;
                    let mut cap = PACKED_MAX_HAND;
                    for c in &self.child_arena[child_start..] {
                        let (c_cap, c_need) = c.win.hands;
                        need = packed_max(need, c_need);
                        cap = packed_min(cap, adjust_packed_hand_back(c_cap, c.mv, c.captured));
                    }
                    if self.use_dominance {
                        cap = packed_set_open(
                            packed_max(cap, cur_atk_bits),
                            cur_atk_bits,
                            check_drop_kinds(board),
                            PACKED_NO_HAND,
                        );
                    } else {
                        cap = cur_atk_bits;
                    }
                    ((cap, need), None)
                };
                if anchor < here {
                    self.keep_loss(anchor, hands, best_mv);
                    return self.lost(hands, anchor);
                }
                let amount = self
                    .visits
                    .saturating_sub(visits_at_entry)
                    .clamp(1, u64::from(u32::MAX)) as u32;
                let (atk, def) = if self.use_dominance {
                    hands
                } else {
                    (cur_atk_bits, cur_def_bits)
                };
                self.tt.store(
                    board.board_hash,
                    board.board_hash2,
                    is_or,
                    atk,
                    def,
                    INF,
                    0,
                    amount,
                    best_mv,
                    self.use_dominance,
                );
                return self.lost(hands, FREE);
            }

            let turn_is_over =
                expanded_any && (self.visits >= self.turn_ends || self.overtaken < here);
            if pn_n >= thpn || dn_n >= thdn || turn_is_over {
                let mut tca_raised = false;
                if self.use_tca
                    && !expanded_any
                    && has_old_child
                    && best_i.is_some()
                    && pn_n < INF
                    && dn_n < INF
                {
                    if pn_n >= thpn && thpn < INF {
                        thpn = sat_add(pn_n, step(pn_n));
                        tca_raised = true;
                    }
                    if dn_n >= thdn && thdn < INF {
                        thdn = sat_add(dn_n, step(dn_n));
                        tca_raised = true;
                    }
                }
                if !tca_raised {
                    let amount = self
                        .visits
                        .saturating_sub(visits_at_entry)
                        .clamp(1, u64::from(u32::MAX)) as u32;
                    self.tt.store_with_dist(
                        board.board_hash,
                        board.board_hash2,
                        is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        pn_n.min(EST_CLAMP),
                        dn_n.min(EST_CLAMP),
                        amount,
                        cur_depth,
                        last_best_mv,
                        self.use_dominance,
                    );
                    return SearchNodeOut::open(pn_n, dn_n);
                }
            }

            // The child to search next with its thresholds, if any is left
            // that the thresholds let in.
            let in_order = best_i.and_then(|best_i| {
                let second_val = if min1_idx == Some(best_i) {
                    min2_val
                } else {
                    min1_val
                };
                let b = &self.child_arena[child_start + best_i];
                // Under max+count aggregation (`agg = max(live) + UNIT * (#live - 1)`),
                // the exact threshold at which `best_i` pushes the parent aggregate
                // to `th` is `th - UNIT * (#live - 1)`, rather than the sum
                // inversion `th - agg + child_val` which prematurely cuts off
                // children whose value is smaller than the current max.
                let share = |th: u32, agg: u32, val: u32| {
                    if !self.agg_maxcount {
                        sat_add(th.saturating_sub(agg), val)
                    } else if th >= INF {
                        INF
                    } else {
                        th.saturating_sub(UNIT * mc_k.saturating_sub(1))
                    }
                };
                // A retry may spend longer on the best child before
                // switching to its runner-up. Keep cycle and root limits.
                let margin = if self.wide_retry {
                    (UNIT / 2).max(second_val / 4)
                } else {
                    step(second_val)
                };
                let (mut thpn_c, mut thdn_c) = if is_or {
                    let left = if thpn >= INF { INF } else { thpn - fee };
                    (
                        left.min(sat_add(second_val, margin)),
                        share(thdn, dn_n, b.dn),
                    )
                } else {
                    (
                        share(thpn, pn_n, b.pn),
                        thdn.min(sat_add(second_val, margin)),
                    )
                };
                // Next to another thread, the child may not be the best one.
                if self.team.is_some() {
                    thpn_c = thpn_c.max(b.pn + 1);
                    thdn_c = thdn_c.max(b.dn + 1);
                }
                if self.agg_maxcount {
                    debug_assert!(if is_or { b.dn < thdn_c } else { b.pn < thpn_c });
                }
                (b.pn < thpn_c && b.dn < thdn_c).then_some((best_i, thpn_c, thdn_c))
            });
            let first = is_or && here == 0;
            let next = if first {
                self.next_turn(child_start)
            } else {
                in_order
            };
            let Some((best_i, thpn_c, thdn_c)) = next else {
                if !is_or && deferred_remaining > 0 {
                    self.init_children(
                        board,
                        &moves[children_len..=children_len],
                        !is_or,
                        cur_atk_bits,
                        cur_def_bits,
                        &Recalled::default(),
                        None,
                    );
                    if self.use_dominance {
                        self.recall_reply(board, child_start + children_len, reply_recall);
                    }
                    continue;
                }
                return SearchNodeOut::open(pn_n, dn_n);
            };

            let best_slot = child_start + best_i;
            let (bpn, bdn, mv, hashes) = {
                let b = &self.child_arena[best_slot];
                (b.pn, b.dn, b.mv, [b.hash, b.board_hash, b.board_hash2])
            };
            expanded_any = true;
            last_best_mv = Some(mv);
            let visits_before = self.visits;
            let mark = self.team.as_ref().and_then(|team| {
                let mark = team.mark(&self.child_arena[best_slot])?;
                team.marks[mark].fetch_add(1, Ordering::Relaxed);
                Some(mark)
            });
            let undo = board.make_move_hashed(mv, hashes);
            let SearchNodeOut {
                pn: cpn,
                dn: cdn,
                anchor,
            } = self.search_node(board, !is_or, thpn_c, thdn_c, ext_stop);
            board.unmake_move(mv, undo);
            if let (Some(team), Some(mark)) = (&self.team, mark) {
                team.marks[mark].fetch_sub(1, Ordering::Relaxed);
            }

            if self.aborted {
                return SearchNodeOut::open(1, 1);
            }

            {
                let b = &mut self.child_arena[best_slot];
                b.pn = cpn;
                b.dn = cdn;
                b.anchor = anchor;
                if cpn == 0 || cdn == 0 {
                    b.win = self.win;
                }
                b.blocked = cpn == bpn
                    && cdn == bdn
                    && self.visits < self.turn_ends
                    && self.overtaken == FREE;
                b.amount = b.amount.max((self.visits - visits_before) as u32);
            }
            if self.team.is_some()
                && (self.overtaken == here || self.visits - visits_before >= LONG_VISIT)
            {
                // Another thread may have settled this node meanwhile.
                if self.overtaken == here {
                    self.overtaken = FREE;
                }
                let keys = (board.board_hash, board.board_hash2);
                let (atk, def) = (cur_atk_bits, cur_def_bits);
                match (self.tt).lookup_keys(keys.0, keys.1, atk, def, is_or, self.use_dominance) {
                    LookupHit::Proven { win, .. } => return self.won(win, FREE),
                    LookupHit::Disproven {
                        atk_cap, def_need, ..
                    } => return self.lost((atk_cap, def_need), FREE),
                    LookupHit::Exact { .. } | LookupHit::Miss { .. } => {}
                }
            }
            if first {
                self.efforts[best_i] += self.visits - visits_before;
                self.turn_ends = u64::MAX;
            }

            if self.use_dominance && !is_or && cpn == 0 {
                let end = self.child_arena.len();
                for idx in child_start..end {
                    if idx == best_slot {
                        continue;
                    }
                    let (pn, dn, bh1, bh2, atk_bits, def_bits) = {
                        let sib = &self.child_arena[idx];
                        (
                            sib.pn,
                            sib.dn,
                            sib.board_hash,
                            sib.board_hash2,
                            sib.atk_bits,
                            sib.def_bits,
                        )
                    };
                    if pn == 0 || dn == 0 {
                        continue;
                    }
                    if let LookupHit::Proven { win, via_dom, .. } = self
                        .tt
                        .lookup_keys(bh1, bh2, atk_bits, def_bits, true, true)
                    {
                        if via_dom {
                            self.dom_proof_hits += 1;
                        }
                        let sib = &mut self.child_arena[idx];
                        sib.anchor = FREE;
                        sib.win(win);
                    }
                }
                let used = self.visits - visits_before;
                if used >= RECALL_AFTER {
                    let open = self.child_arena[child_start..end]
                        .iter()
                        .filter(|c| c.pn != 0 && c.dn != 0)
                        .count()
                        + deferred_remaining;
                    let budget = (used as i64 / open.max(1) as i64).max(MIN_RECALL);
                    reply_recall = reply_recall.max(budget);
                    for slot in child_start..end {
                        self.recall_reply(board, slot, budget);
                    }
                }
            } else if self.use_dominance && is_or && cdn == 0 && anchor == FREE {
                let end = self.child_arena.len();
                for idx in child_start..end {
                    if idx == best_slot {
                        continue;
                    }
                    let (pn, dn, bh1, bh2, atk_bits, def_bits) = {
                        let sib = &self.child_arena[idx];
                        (
                            sib.pn,
                            sib.dn,
                            sib.board_hash,
                            sib.board_hash2,
                            sib.atk_bits,
                            sib.def_bits,
                        )
                    };
                    if pn == 0 || dn == 0 {
                        continue;
                    }
                    if let LookupHit::Disproven {
                        atk_cap,
                        def_need,
                        via_dom,
                    } = self
                        .tt
                        .lookup_keys(bh1, bh2, atk_bits, def_bits, false, true)
                    {
                        if via_dom {
                            self.dom_disproof_hits += 1;
                        }
                        let sib = &mut self.child_arena[idx];
                        sib.anchor = FREE;
                        sib.lose((atk_cap, def_need));
                    }
                }
            }
        }
    }

    /// The check of the first position to search next, with its thresholds.
    /// Sets the end of its turn.
    fn next_turn(&mut self, child_start: usize) -> Option<(usize, u32, u32)> {
        // UNIT * log2(1 + effort / FIRST_TURN), straight between powers of 2.
        let unit = u64::from(UNIT);
        let handicap = |effort: u64| {
            let doublings = (1 + effort / FIRST_TURN).ilog2();
            let whole = FIRST_TURN << doublings;
            (unit * u64::from(doublings) + unit * (FIRST_TURN + effort - whole) / whole) as u32
        };
        let (mut least, mut second, mut best) = (INF, INF, None);
        for (i, c) in self.child_arena[child_start..].iter().enumerate() {
            if c.pn == 0 || c.dn == 0 || c.blocked {
                continue;
            }
            let key = crowded(self.team.as_deref(), c, c.pn) + handicap(self.efforts[i]);
            if key < least {
                (second, least, best) = (least, key, Some(i));
            } else {
                second = second.min(key);
            }
        }
        let best = best?;
        if second == INF {
            return Some((best, INF, INF));
        }
        let (pn, effort) = (self.child_arena[child_start + best].pn, self.efforts[best]);
        let limit = second + step(second);
        // The effort that alone puts it behind the second one.
        let left = u64::from(limit.saturating_sub(pn));
        let whole = FIRST_TURN << (left / unit).min(40);
        let end = whole + (whole * (left % unit)).div_ceil(unit) - FIRST_TURN;
        self.turn_ends = self.visits + end.saturating_sub(effort).max(MIN_TURN);
        let limit = limit.saturating_sub(handicap(effort));
        Some((best, limit.max(pn + 1), INF))
    }

    /// Extract a strictly acyclic `ProofDag` rooted at `root` from the table,
    /// sharing isomorphic sub-DAGs via sound `StrictHandEnvelope` dominance
    /// (transferred from `sh-rust`) and proving again, inside the same table,
    /// what was evicted or goes around in circles.
    pub fn extract_proof_dag(
        &mut self,
        root: &Board,
        ctl: &mut Control,
    ) -> Result<Option<(ProofDag, ProofId)>, StopReason> {
        self.attacker_color = root.turn;
        self.reprove_depth_limited = false;
        let mut work = root.clone();
        work.rehash();
        let mut x = Extraction::default();
        let Some((root_id, _)) = self.extract_node(&mut work, true, &mut x, ctl, 0)? else {
            return Ok(None);
        };
        x.dag.set_root(root_id);
        Ok(Some((x.dag, root_id)))
    }

    /// Add the proof of `board` to `x.dag`. `Ok(None)` if there is none that
    /// does without the barred positions, or none was found.
    fn extract_node(
        &mut self,
        board: &mut Board,
        is_or: bool,
        x: &mut Extraction,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        if depth > MAX_EXTRACT_DEPTH {
            // Depth-capped failure (finding F1): extraction failure
            // degrades the verdict to Unknown; it can never certify
            // anything by itself.
            return Ok(None);
        }
        ctl.step()?;
        ctl.check_memory(x.estimated_bytes())?;
        let attacker = self.attacker_color;
        let mut moves = self.move_buffers.pop().unwrap_or_default();
        if !is_or {
            evasion_moves_into(board, &mut moves, &mut self.interpositions);
            moves.append(&mut self.interpositions);
            if moves.is_empty() {
                self.move_buffers.push(moves);
                let env = StrictHandEnvelope::for_mated(board, attacker);
                return Ok(Some((ProofDag::MATED_ID, env)));
            }
        }
        let shared = hands_within_standard_bounds(board) && board.king_sq(attacker).is_none();
        let out = match x.finished(board, attacker, shared) {
            Some(hit) => Ok(Some(hit)),
            None => {
                if x.barred.insert(board.hash) {
                    let failed_before = x.failed.len();
                    let out = if is_or {
                        self.extract_check(board, &mut moves, x, ctl, depth)
                    } else {
                        self.extract_replies(board, &moves, x, ctl, depth)
                    };
                    // Whatever failed below may only have failed for want of
                    // this position.
                    for failed in x.failed.drain(failed_before..) {
                        x.barred.remove(&failed);
                    }
                    match out {
                        Ok(Some(entry)) => {
                            x.barred.remove(&board.hash);
                            x.finish(board, shared, entry);
                        }
                        Ok(None) => x.failed.push(board.hash),
                        Err(_) => {}
                    }
                    out
                } else {
                    Ok(None)
                }
            }
        };
        self.move_buffers.push(moves);
        out
    }

    /// The proof of the defender node `board`: one of every reply.
    fn extract_replies(
        &mut self,
        board: &mut Board,
        replies: &[Move],
        x: &mut Extraction,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        let mut proven = Vec::with_capacity(replies.len());
        let mut envelopes = Vec::with_capacity(replies.len());
        for &mv in replies {
            let captured = mv.from.and(board.squares[mv.to as usize]);
            let undo = board.make_move(mv);
            let sub = self.extract_node(board, true, x, ctl, depth + 1);
            board.unmake_move(mv, undo);
            let Some((id, envelope)) = sub? else {
                return Ok(None);
            };
            proven.push((mv, id));
            envelopes.push((mv, captured, envelope));
        }
        let envelope = StrictHandEnvelope::for_defend(board, self.attacker_color, &envelopes);
        Ok(Some((x.dag.add_defend(proven), envelope)))
    }

    /// The proof of the attacker node `board`: a check the table has as won.
    /// If none leads to a proof without the barred positions, search for one
    /// that does.
    fn extract_check(
        &mut self,
        board: &mut Board,
        checks: &mut Vec<Move>,
        x: &mut Extraction,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<Option<(ProofId, StrictHandEnvelope)>, StopReason> {
        checking_moves_into(board, checks);
        loop {
            for (_, mv) in self.won_checks(board, checks) {
                let undo = board.make_move(mv);
                let sub = self.extract_node(board, false, x, ctl, depth + 1);
                board.unmake_move(mv, undo);
                if let Some((id, envelope)) = sub? {
                    let envelope =
                        StrictHandEnvelope::for_attack(board, self.attacker_color, mv, envelope);
                    return Ok(Some((x.dag.add_attack(mv, id), envelope)));
                }
            }
            // The search does without the checks that have failed.
            if !self.reprove(board, x, ctl, depth)? {
                return Ok(None);
            }
        }
    }

    /// Those of the `checks` at `board` that mate or that the table has as
    /// won, with the most plies the proof takes after them, shortest first
    /// and the recorded one before its equals.
    ///
    /// Like [`Self::reprove`] kept out of the frame of its recursive caller.
    #[inline(never)]
    fn won_checks(&self, board: &mut Board, checks: &[Move]) -> Vec<(i64, Move)> {
        let recorded = match self
            .tt
            .lookup(board, self.attacker_color, true, self.use_dominance)
        {
            LookupHit::Proven { best_mv, .. } => best_mv,
            _ => None,
        };
        let mut won = Vec::new();
        for &mv in checks {
            let undo = board.make_move(mv);
            let mated = !any_evasion(board);
            debug_assert_eq!(mated, is_mated(board));
            let plies = if mated {
                Some(0)
            } else {
                match self
                    .tt
                    .lookup(board, self.attacker_color, false, self.use_dominance)
                {
                    LookupHit::Proven { win, .. } => {
                        Some(win.plies_with(pack_hand(board.hand(self.attacker_color))))
                    }
                    _ => None,
                }
            };
            board.unmake_move(mv, undo);
            won.extend(plies.map(|plies| (plies, mv)));
            if mated {
                break;
            }
        }
        won.sort_by_key(|&(plies, mv)| (plies, Some(mv) != recorded));
        won
    }

    /// Search for a proof of the attacker node `board`, at `depth` in the
    /// extraction, that enters no barred position by a move of its own, and
    /// enter it in the table. Returns whether there is one.
    #[inline(never)]
    fn reprove(
        &mut self,
        board: &mut Board,
        x: &mut Extraction,
        ctl: &mut Control,
        depth: usize,
    ) -> Result<bool, StopReason> {
        let saved_budget = self.visit_budget;
        let saved_deadline = self.deadline;
        let saved_aborted = self.aborted;
        let saved_depth_base = self.depth_base;
        let saved_depth_limited = self.depth_limited;
        let saved_visits = self.visits;
        let saved_path = std::mem::take(&mut self.path);
        let saved_path_counts = std::mem::replace(&mut self.path_counts, [0u16; 256]);

        self.visit_budget = (REPROVE_VISITS.0.saturating_sub(x.reprove_visits))
            .min(REPROVE_VISITS.1)
            .min(ctl.remaining_budget().unwrap_or(u64::MAX));
        self.deadline = ctl.deadline().or(saved_deadline);
        self.visits = 0;
        self.aborted = false;
        self.depth_base = depth;
        self.depth_limited = false;
        std::mem::swap(&mut self.barred, &mut x.barred);
        // What was found on a line before may lead through barred positions.
        self.line_start += 2;
        let pn = self.search_node(board, true, INF, INF, ctl.stop_flag()).pn;
        std::mem::swap(&mut self.barred, &mut x.barred);
        let proven = !self.aborted && pn == 0;
        let aborted = self.aborted;
        x.reprove_visits += self.visits;
        ctl.charge_nodes(self.visits);
        self.reprove_depth_limited |= self.depth_limited;

        self.path = saved_path;
        self.path_counts = saved_path_counts;
        self.visit_budget = saved_budget;
        self.deadline = saved_deadline;
        self.aborted = saved_aborted;
        self.depth_base = saved_depth_base;
        self.depth_limited = saved_depth_limited;
        self.visits = saved_visits;
        if aborted || ctl.stop_reason().is_some() {
            ctl.check_now()?;
        }
        Ok(proven)
    }
}

/// A proof on its way from the table into a [`ProofDag`].
#[derive(Default)]
struct Extraction {
    dag: ProofDag,
    /// Finished nodes by board, each with the hands it covers.
    done: KeyMap<BoardCoreKey, Vec<(ProofId, StrictHandEnvelope)>>,
    /// Finished nodes that `done` has no room for or whose hands do not
    /// compare.
    done_exact: KeyMap<ExactBoardKey, (ProofId, StrictHandEnvelope)>,
    /// Hashes of what the proof of the current node must do without: the
    /// positions that lead to it, and those that turned out to need one of
    /// them.
    barred: KeySet<u64>,
    /// The latter, in the order they failed.
    failed: Vec<u64>,
    /// Visits spent on proving nodes again.
    reprove_visits: u64,
}

impl Extraction {
    fn estimated_bytes(&self) -> usize {
        type Entry = (ProofId, StrictHandEnvelope);
        let core = std::mem::size_of::<(BoardCoreKey, Vec<Entry>)>();
        let exact = std::mem::size_of::<(ExactBoardKey, Entry)>();
        let node = std::mem::size_of::<crate::proof::ProofDagNode>();
        (self.dag.nodes.len().saturating_mul(node))
            .saturating_add(self.done.len().saturating_mul(core))
            .saturating_add(self.done_exact.len().saturating_mul(exact))
            .saturating_add(self.barred.len().saturating_mul(std::mem::size_of::<u64>()))
    }

    /// A finished node that serves for `board`. `shared` says whether nodes
    /// may serve for other hands than their own.
    fn finished(
        &self,
        board: &Board,
        attacker: Color,
        shared: bool,
    ) -> Option<(ProofId, StrictHandEnvelope)> {
        if shared {
            let atk = pack_hand(board.hand(attacker));
            let def = pack_hand(board.hand(attacker.opp()));
            let entries = self.done.get(&BoardCoreKey::from_replay(board));
            for &(id, envelope) in entries.into_iter().flatten() {
                if envelope.covers(atk, def) {
                    return Some((id, envelope));
                }
            }
        }
        if self.done_exact.is_empty() {
            return None;
        }
        self.done_exact
            .get(&ExactBoardKey::from_replay(board))
            .copied()
    }

    fn finish(&mut self, board: &Board, shared: bool, entry: (ProofId, StrictHandEnvelope)) {
        if shared {
            let entries = self
                .done
                .entry(BoardCoreKey::from_replay(board))
                .or_default();
            if entries.len() < 16 {
                entries.push(entry);
                return;
            }
        }
        self.done_exact
            .insert(ExactBoardKey::from_replay(board), entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movegen::in_check;

    #[test]
    fn pack_unpack_hand_and_geq_match_componentwise_across_bounds() {
        let samples = [
            [0, 0, 0, 0, 0, 0, 0],
            [18, 4, 4, 4, 4, 2, 2],
            [18, 0, 4, 0, 4, 0, 2],
            [0, 4, 0, 4, 0, 2, 0],
            [1, 0, 0, 0, 0, 0, 0],
            [17, 3, 4, 2, 1, 2, 1],
            [9, 2, 2, 2, 2, 1, 1],
            [10, 4, 1, 3, 0, 1, 2],
        ];
        for a in samples {
            let pa = pack_hand(&a);
            assert_eq!(unpack_hand(pa), a);
            assert_eq!(pa & HAND_BORROW_MASK, 0);
            for b in samples {
                let pb = pack_hand(&b);
                let expected = a.iter().zip(b.iter()).all(|(x, y)| x >= y);
                assert_eq!(hand_geq(pa, pb), expected, "a={a:?}, b={b:?}");
            }
        }
    }

    #[test]
    fn packed_hand_operations_match_componentwise() {
        let zip = |a: [u8; 7], b: [u8; 7], f: fn(u8, u8) -> u8| {
            std::array::from_fn::<u8, 7, _>(|k| f(a[k], b[k]))
        };
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut hand = || {
            std::array::from_fn::<u8, 7, _>(|k| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % (u64::from(MAX_HAND[k]) + 1)) as u8
            })
        };
        assert_eq!(PACKED_MAX_HAND, pack_hand(&MAX_HAND));
        for round in 0..20_000 {
            let (a, b) = (hand(), hand());
            let (pa, pb) = (pack_hand(&a), pack_hand(&b));
            assert_eq!(unpack_hand(packed_max(pa, pb)), zip(a, b, u8::max));
            assert_eq!(unpack_hand(packed_min(pa, pb)), zip(a, b, u8::min));

            let kinds = (round % 128) as u8;
            let open = std::array::from_fn(|k| {
                if kinds >> k & 1 != 0 && b[k] == 0 {
                    0
                } else {
                    a[k]
                }
            });
            assert_eq!(unpack_hand(packed_set_open(pa, pb, kinds, 0)), open);

            for kind in [
                PieceKind::Pawn,
                PieceKind::Dragon,
                PieceKind::PromotedSilver,
            ] {
                let captured = Some(Piece {
                    kind,
                    color: Color::White,
                });
                for (from, drop_kind, captured) in [
                    (Some(0), None, captured),
                    (Some(0), None, None),
                    (None, kind.as_hand_kind().map(HandKind::to_piece_kind), None),
                ] {
                    let mv = Move {
                        from,
                        to: 1,
                        promote: false,
                        drop_kind,
                    };
                    let got = unpack_hand(adjust_packed_hand_back(pa, mv, captured));
                    assert_eq!(got, adjust_atk_hand_back_or(mv, captured, a));
                    assert_eq!(got, adjust_def_hand_back_and(mv, captured, a));
                }
            }
        }
    }

    #[test]
    fn open_entry_bounds_positions_with_fewer_attacking_pieces_only() {
        let def = pack_hand(&[0; 7]);
        let atk = pack_hand(&[2, 0, 1, 0, 0, 0, 0]);
        let mut tt = TtTable::with_clusters(4);
        tt.store(111, 222, true, atk, def, 5, 7, 3, None, true);
        assert!(matches!(
            tt.lookup_keys(111, 222, atk, def, true, true),
            LookupHit::Exact { pn: 5, dn: 7, .. }
        ));
        for (hand, want) in [
            ([1, 0, 1, 0, 0, 0, 0], 5),
            ([0; 7], 5),
            ([3, 0, 1, 0, 0, 0, 0], 0),
            ([1, 1, 1, 0, 0, 0, 0], 0),
        ] {
            match tt.lookup_keys(111, 222, pack_hand(&hand), def, true, true) {
                LookupHit::Miss { floor } => assert_eq!(floor, want, "{hand:?}"),
                _ => panic!("an open entry answered for other hands: {hand:?}"),
            }
        }
        // Without dominance hands are not compared at all.
        assert!(matches!(
            tt.lookup_keys(111, 222, def, def, true, false),
            LookupHit::Miss { floor: 0 }
        ));
    }

    #[test]
    fn pack_unpack_move_round_trip() {
        assert_eq!(unpack_move(pack_move(None)), None);
        for &hk in &HandKind::ALL {
            for to in [0u8, 40, 80] {
                let mv = Move {
                    from: None,
                    to,
                    promote: false,
                    drop_kind: Some(hk.to_piece_kind()),
                };
                assert_eq!(unpack_move(pack_move(Some(mv))), Some(mv));
            }
        }
        for from in [0u8, 12, 40, 80] {
            for to in [0u8, 13, 44, 80] {
                for promote in [false, true] {
                    let mv = Move {
                        from: Some(from),
                        to,
                        promote,
                        drop_kind: None,
                    };
                    assert_eq!(unpack_move(pack_move(Some(mv))), Some(mv));
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // Independent adversarial review (2026-12-02): forged
    // DisproofCertificate attacks against verify_disproof_certificate.
    // The certificate fields are module-private, so forgeries can only
    // be constructed here, inside the crate. Every mutation of a valid
    // certificate must be rejected; the unmutated original is the
    // positive control.
    // -----------------------------------------------------------------

    /// Replay `cert` from `root` exactly as the verifier does and
    /// collect the board for every certificate key.
    fn cert_boards(root: &Board, cert: &DisproofCertificate) -> HashMap<ExactBoardKey, Board> {
        let mut boards: HashMap<ExactBoardKey, Board> = HashMap::new();
        let root_key = ExactBoardKey::from_board(root);
        boards.insert(root_key, root.clone());
        let mut stack: Vec<(ExactBoardKey, bool)> = vec![(root_key, true)];
        let mut seen: HashSet<ExactBoardKey> = HashSet::new();
        while let Some((key, is_or)) = stack.pop() {
            if !seen.insert(key) {
                continue;
            }
            let board = boards.get(&key).unwrap().clone();
            if is_or {
                for mv in checking_moves(&board) {
                    let child = board.apply(mv);
                    let ck = ExactBoardKey::from_board(&child);
                    boards.entry(ck).or_insert(child);
                    stack.push((ck, false));
                }
            } else if let Some(&mv) = cert.choices.get(&key) {
                let child = board.apply(mv);
                let ck = ExactBoardKey::from_board(&child);
                boards.entry(ck).or_insert(child);
                stack.push((ck, true));
            }
        }
        boards
    }

    /// Extract a structurally rich valid certificate (>= 2 AND nodes)
    /// from the first candidate position that yields one. Follows the
    /// production gating (raw search first; extraction only after a
    /// raw NoMate, under a bounded control): ungated extraction on a
    /// position without a strategy does not terminate usefully.
    fn rich_valid_cert() -> (Board, DisproofCertificate) {
        for sfen in [
            "9/9/9/9/4k4/9/9/9/4R4 b p 1",
            "9/9/9/9/4k4/9/9/9/4R4 b - 1",
            "4k4/9/9/9/9/9/9/9/9 b P 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut engine = TtSolver::with_clusters_for_test(64);
            engine.configure(true, true, 500_000, None, None);
            if engine.solve(&board).verdict != TtRawVerdict::NoMate {
                continue;
            }
            let mut ctl = Control::new(None, None, Some(1_000_000));
            if let Ok(Some(cert)) = engine.extract_disproof_certificate(&board, &mut ctl) {
                if cert.and_nodes.len() >= 2
                    && verify_disproof_certificate(&board, &cert, &mut Control::unlimited())
                        == Ok(true)
                {
                    return (board, cert);
                }
            }
        }
        panic!("no candidate position yielded a rich valid certificate");
    }

    fn verify(root: &Board, cert: &DisproofCertificate) -> bool {
        verify_disproof_certificate(root, cert, &mut Control::unlimited())
            .expect("verification under unlimited control must not abort")
    }

    #[test]
    fn moves_that_lead_back_to_each_other_do_not_count_up_forever() {
        // Here, thresholds that rise in steps of one size take 0.3 to 2
        // million visits over a few thousand positions.
        for sfen in [
            "9/9/9/9/9/9/6+B2/7sL/4R1sk1 b rb4g2s4n3l18p 1",
            "9/9/9/k8/9/9/9/9/1+R7 b L2Pr2b4g4s4n3l16p 1",
            "k2gp4/p1pr5/n4S3/1+R7/1+pS6/1N7/8B/9/9 b b3g2s2n4l14p 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut engine = TtSolver::new(8);
            engine.configure(true, true, 20_000, None, None);
            assert_eq!(engine.solve(&board).verdict, TtRawVerdict::NoMate, "{sfen}");
        }
    }

    #[test]
    fn a_line_that_goes_on_and_on_falls_behind() {
        // Without a cost for each check, the search follows lines of more
        // than a thousand plies here and finds no mate in 12 million visits.
        let sfen = "g2+P+P1+P+P+L/1p3k3/+Rn2ppppl/2+Psg+p1+R1/+b+nL6/1PP+B1ssP1/4+Ps2N/4+P1P1L/6G1g b Np 1";
        let board = Board::from_sfen(sfen).unwrap();
        let mut engine = TtSolver::new(64);
        engine.configure(true, true, 1_000_000, None, None);
        engine.fee_after = 0;
        assert_eq!(engine.solve(&board).verdict, TtRawVerdict::Mate);
        assert!(engine.max_depth < 400, "{}", engine.max_depth);
    }

    #[test]
    fn child_scan_stops_only_when_a_shorter_proof_is_impossible() {
        let mut board = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        let mut engine = TtSolver::with_clusters_for_test(64);
        let mate = Move::from_usi("G*5b").unwrap();
        let other = Move::from_usi("G*4a").unwrap();
        assert!(is_mated(&board.apply(mate)));
        let (atk, def) = engine.packed_hands(&board);
        let child = board.apply(other);
        // The first cached proof still needs two more plies.
        engine.store_proof(
            &child,
            false,
            Win {
                hands: engine.packed_hands(&child),
                plies: Plies::before(1),
                ..Win::default()
            },
            None,
            1,
        );
        engine.init_children(
            &mut board,
            &[other, mate],
            false,
            atk,
            def,
            &Recalled::default(),
            None,
        );
        assert_eq!(engine.child_arena.len(), 2);
        assert_eq!(engine.child_arena[0].pn, 0);
        assert_eq!(engine.child_arena[1].pn, 0);
        engine.child_arena.clear();
        engine.init_children(
            &mut board,
            &[mate, other],
            false,
            atk,
            def,
            &Recalled::default(),
            None,
        );
        assert_eq!(engine.child_arena.len(), 1);
    }

    #[test]
    fn checks_of_the_first_position_take_turns() {
        let sfen = "1R3S3/5l+P+p1/4Pl1n1/1+pp1p3S/4kp1+N1/3+n1N3/2R6/7b1/5+B+p2 b 2G2S2g2l10p 1";
        let mut board = Board::from_sfen(sfen).unwrap();
        let mut engine = TtSolver::new(64);
        let moves = checking_moves(&board);
        let (atk, def) = engine.packed_hands(&board);
        engine.init_children(
            &mut board,
            &moves[..3],
            false,
            atk,
            def,
            &Recalled::default(),
            None,
        );
        for (child, pn) in engine.child_arena.iter_mut().zip([10, 12, 30]) {
            (child.pn, child.dn, child.blocked) = (pn, 1, false);
        }
        engine.efforts = vec![0; 3];
        // The first one leads until 98304 visits have cost it 6.
        assert_eq!(engine.next_turn(0), Some((0, 16, INF)));
        assert_eq!(engine.turn_ends, 98_304);
        engine.efforts[0] = 98_304;
        assert_eq!(engine.next_turn(0), Some((1, 20, INF)));
        assert_eq!(engine.turn_ends, 131_072);
        engine.efforts[1] = 131_072;
        assert_eq!(engine.next_turn(0), Some((0, 18, INF)));
        assert_eq!(engine.turn_ends, 229_376);
        engine.child_arena[0].pn = 40;
        engine.child_arena[1].blocked = true;
        assert_eq!(engine.next_turn(0).map(|next| next.0), Some(2));

        // The search does come back when a turn is over.
        engine.configure(true, true, 600_000, None, None);
        engine.solve(&board);
        let turn = FIRST_TURN..FIRST_TURN + 1000;
        assert!(
            engine.efforts.iter().any(|n| turn.contains(n)),
            "{:?}",
            engine.efforts
        );
    }

    #[test]
    fn losses_that_rest_on_fewer_pieces_are_certified() {
        // The search counts coming back to a board with fewer pieces as lost
        // without going on from there. The certificate has to do the same:
        // following these positions until they repeat exactly takes forever.
        for sfen in [
            "B8/3nL4/L1+l+pSg2p/3p+ppp2/1SP1p+P2G/G3P3L/3NBS3/1P5p1/1k3+p1PN b GN2rs4p 1",
            "5s3/1lpp1p2k/2s6/1PP+p+sN+p2/1l+pB+P1Nl1/1pN+p3p1/1l2r+ps2/3PNP3/9 b Prb4g2p 1",
            "5+p+pl1/k1P3P2/5+P3/+P2L2+p2/1+p7/5pn1G/9/+P2N2S1L/1+P5G1 b 2P2r2b2g3s2nl5p 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut engine = TtSolver::new(8);
            engine.configure(true, true, 10_000, None, None);
            let mut ctl = Control::new(None, None, Some(10_000));
            match engine.solve_verified(&board, &mut ctl).unwrap().verdict {
                TtVerifiedVerdict::NoMate(cert) => {
                    assert!(cert.len() < 100, "{} positions: {sfen}", cert.len());
                }
                _ => panic!("not certified: {sfen}"),
            }
        }
    }

    #[test]
    fn a_certificate_covers_only_fewer_attacker_pieces() {
        let sfen = |hands: &str| format!("4k4/9/4+P4/9/9/9/9/9/9 b {hands} 1");
        let position = |hands: &str| Board::from_sfen(&sfen(hands)).unwrap();
        let key = |hands: &str| ExactBoardKey::from_board(&position(hands));
        let more = key("GP2rb");
        for (hands, covered) in [
            ("GP2rb", true),
            ("P2rbg", true),
            ("G2rbp", true),
            ("GPS2rb", false),
            ("GP2r", false),
            ("G2P2rb", false),
        ] {
            assert_eq!(more.covers(&key(hands), Color::Black), covered, "{hands}");
            assert_eq!(key(hands).covers(&more, Color::White), covered, "{hands}");
        }
        let mut other_turn = position("GP2rb");
        other_turn.turn = Color::White;
        assert!(!more.covers(&ExactBoardKey::from_board(&other_turn), Color::Black));

        // A certificate must not pass off a position as covered by one where
        // the defender holds more.
        let (root, cert) = rich_valid_cert();
        let boards = cert_boards(&root, &cert);
        let victim = *cert.and_nodes.iter().next().unwrap();
        let mut board = boards[&victim].clone();
        match root.turn {
            Color::Black => board.hand_white[1] += 1,
            Color::White => board.hand_black[1] += 1,
        }
        board.rehash();
        let other = ExactBoardKey::from_board(&board);
        let mut c = cert.clone();
        let choice = c.choices.remove(&victim).unwrap();
        c.and_nodes.remove(&victim);
        c.and_nodes.insert(other);
        c.choices.insert(other, choice);
        assert!(
            !verify(&root, &c),
            "accepted a position that covers nothing"
        );
    }

    #[test]
    fn forged_disproof_certificates_are_rejected() {
        let (root, cert) = rich_valid_cert();
        let root_key = ExactBoardKey::from_board(&root);
        assert!(verify(&root, &cert), "positive control: valid certificate");

        // (1) Root removed from the OR set.
        let mut c = cert.clone();
        c.or_nodes.remove(&root_key);
        assert!(!verify(&root, &c), "rootless certificate accepted");

        // (2) Attacker field flipped.
        let mut c = cert.clone();
        c.attacker = cert.attacker.opp();
        assert!(!verify(&root, &c), "attacker-flipped certificate accepted");

        // (3) One AND node (and its choice) removed: some checking move
        // of its parent OR node now lands outside the certificate.
        let mut c = cert.clone();
        let victim = *c.and_nodes.iter().next().unwrap();
        c.and_nodes.remove(&victim);
        c.choices.remove(&victim);
        assert!(
            !verify(&root, &c),
            "certificate with a missing AND node accepted"
        );

        // (4) One non-root OR node removed: the AND choice that leads
        // to it now points outside the certificate.
        let boards = cert_boards(&root, &cert);
        let mut removed_or = false;
        for (&and_key, &mv) in &cert.choices {
            let target = ExactBoardKey::from_board(&boards[&and_key].apply(mv));
            if target != root_key {
                let mut c = cert.clone();
                c.or_nodes.remove(&target);
                assert!(
                    !verify(&root, &c),
                    "certificate with a missing OR target accepted"
                );
                removed_or = true;
                break;
            }
        }
        assert!(
            removed_or,
            "test needs an AND choice leading to a non-root OR node"
        );

        // (5) Unreachable extra OR node (reachability count mismatch).
        let mut c = cert.clone();
        let alien = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        c.or_nodes.insert(ExactBoardKey::from_board(&alien));
        assert!(
            !verify(&root, &c),
            "certificate with unreachable OR node accepted"
        );

        // (6) Unreachable extra AND node with a choice recorded.
        let mut c = cert.clone();
        let alien_key = ExactBoardKey::from_board(&alien);
        c.and_nodes.insert(alien_key);
        c.choices.insert(
            alien_key,
            Move {
                from: None,
                to: 40,
                promote: false,
                drop_kind: None,
            },
        );
        assert!(
            !verify(&root, &c),
            "certificate with unreachable AND node accepted"
        );

        // (7) Empty certificate.
        let c = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        assert!(!verify(&root, &c), "empty certificate accepted");
    }

    #[test]
    fn forged_certificate_choices_are_rejected() {
        let (root, cert) = rich_valid_cert();
        let boards = cert_boards(&root, &cert);
        let mut swapped = 0usize;
        let mut bogused = 0usize;
        for (&and_key, &chosen) in &cert.choices {
            let board = &boards[&and_key];
            let (real, inter) = evasion_moves(board);
            // (a) Choice replaced by a different legal evasion whose
            // target position is outside the certificate.
            for cand in real.iter().chain(inter.iter()) {
                if *cand == chosen {
                    continue;
                }
                let target = ExactBoardKey::from_board(&board.apply(*cand));
                if !cert.or_nodes.contains(&target) {
                    let mut c = cert.clone();
                    c.choices.insert(and_key, *cand);
                    assert!(
                        !verify(&root, &c),
                        "choice swapped to an evasion leaving the certificate accepted"
                    );
                    swapped += 1;
                    break;
                }
            }
            // (b) Choice replaced by a move that is never generated:
            // the defender king "staying in place".
            if bogused == 0 {
                if let Some(ksq) = board.king_sq(board.turn) {
                    let bogus = Move {
                        from: Some(ksq),
                        to: ksq,
                        promote: false,
                        drop_kind: None,
                    };
                    let mut c = cert.clone();
                    c.choices.insert(and_key, bogus);
                    assert!(!verify(&root, &c), "bogus non-evasion choice accepted");
                    bogused += 1;
                }
            }
            if swapped > 0 && bogused > 0 {
                break;
            }
        }
        assert!(bogused > 0, "bogus-choice mutation was not exercised");
        assert!(
            swapped > 0,
            "no AND node had an alternative evasion leaving the certificate"
        );
    }

    #[test]
    fn forged_certificate_for_a_mate_root_is_rejected() {
        // Mate in 1: every checking move's child is either mated (no
        // legal evasion exists to record) or escapable only into
        // positions the forgery does not cover. Any hand-built
        // certificate must fail.
        let root = Board::from_sfen("4k4/9/4P4/9/9/9/9/9/9 b G 1").unwrap();
        let root_key = ExactBoardKey::from_board(&root);
        let mut cert = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        cert.or_nodes.insert(root_key);
        for mv in checking_moves(&root) {
            let child = root.apply(mv);
            let ck = ExactBoardKey::from_board(&child);
            cert.and_nodes.insert(ck);
            cert.choices.insert(
                ck,
                Move {
                    from: None,
                    to: 0,
                    promote: false,
                    drop_kind: None,
                },
            );
        }
        assert!(
            !verify(&root, &cert),
            "forged certificate for a mate root accepted"
        );

        // Variant: children not covered at all.
        let mut cert2 = DisproofCertificate {
            attacker: root.turn,
            choices: HashMap::new(),
            or_nodes: HashSet::new(),
            and_nodes: HashSet::new(),
        };
        cert2.or_nodes.insert(root_key);
        assert!(
            !verify(&root, &cert2),
            "root-only certificate for a mate root accepted"
        );
    }

    #[test]
    fn open_entry_cannot_leak_through_dominance_lookup() {
        // The values of an open entry must only ever come back at exactly
        // the same hands. Under different hands (the dominance directions)
        // it must be a Miss: neither a generalised hit nor its values.
        let atk = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let def = pack_hand(&[0; 7]);
        let atk_more = pack_hand(&[2, 0, 0, 0, 0, 0, 0]);
        let def_more = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let mut tt = TtTable::with_clusters(4);
        tt.store(111, 222, true, atk, def, 5, 7, 3, None, true);
        for (a, d) in [(atk_more, def), (atk, def_more), (atk_more, def_more)] {
            match tt.lookup_keys(111, 222, a, d, true, true) {
                LookupHit::Miss { .. } => {}
                LookupHit::Proven { .. } => {
                    panic!("open entry leaked as Proven to different hands")
                }
                LookupHit::Disproven { .. } => {
                    panic!("open entry leaked as Disproven to different hands")
                }
                LookupHit::Exact { .. } => {
                    panic!("open entry leaked as Exact to different hands")
                }
            }
        }
        // A terminal value stored later replaces the open one.
        tt.store(111, 222, true, atk, def, 0, INF, 3, None, true);
        assert_eq!(tt.stored_entries(), 1);
        assert!(matches!(
            tt.lookup_keys(111, 222, atk_more, def, true, true),
            LookupHit::Proven { via_dom: true, .. }
        ));
    }

    #[test]
    fn memory_budget_never_yields_a_definite_tt_verdict() {
        // Shared memory budget (issue #32 / finding F4): a tiny budget
        // must turn TT certification into an abort or an Unknown, never
        // a definite verdict.
        let (root, _cert) = rich_valid_cert();
        let mut engine = TtSolver::with_clusters_for_test(64);
        engine.configure(true, true, 500_000, None, None);

        // Positive control: with an ordinary budget the same position
        // certifies as a definite NoMate.
        let mut full = Control::new(None, None, Some(1_000_000));
        let full_stats = engine
            .solve_verified(&root, &mut full)
            .expect("full-budget certification must not abort");
        assert!(
            matches!(full_stats.verdict, TtVerifiedVerdict::NoMate(_)),
            "positive control must certify NoMate"
        );

        // Tiny shared memory budget: certification must abort or
        // downgrade, never return a definite verdict.
        let mut tiny = Control::unlimited().with_memory_budget(1);
        match engine.solve_verified(&root, &mut tiny) {
            Ok(stats) => assert!(
                matches!(stats.verdict, TtVerifiedVerdict::Unknown),
                "tiny memory budget must not yield a definite verdict"
            ),
            Err(StopReason::MemoryBudget) => {}
            Err(other) => panic!("unexpected stop reason: {other:?}"),
        }
    }

    /// Every position that checks and replies can reach from `root`, each with
    /// whether the attacker wins it, found by working back from the mates.
    /// `None` if there are more than `limit` of them.
    fn exhaustive(root: &Board, limit: usize) -> Option<Vec<(Board, bool)>> {
        let mut index = HashMap::from([(ExactBoardKey::from_board(root), 0usize)]);
        let mut boards = vec![root.clone()];
        let mut before: Vec<Vec<usize>> = vec![Vec::new()];
        let mut open = Vec::new();
        let mut won = Vec::new();
        let mut i = 0;
        while i < boards.len() {
            let is_or = boards[i].turn == root.turn;
            let moves = if is_or {
                checking_moves(&boards[i])
            } else {
                let (mut real, inter) = evasion_moves(&boards[i]);
                real.extend(inter);
                real
            };
            // Of an attacker node one next position has to be won, of a
            // defender node all of them.
            open.push(if is_or { 1 } else { moves.len() });
            if !is_or && moves.is_empty() {
                won.push(i);
            }
            for mv in moves {
                let next = boards[i].apply(mv);
                let slot = *index
                    .entry(ExactBoardKey::from_board(&next))
                    .or_insert_with(|| {
                        boards.push(next);
                        before.push(Vec::new());
                        boards.len() - 1
                    });
                before[slot].push(i);
            }
            if boards.len() > limit {
                return None;
            }
            i += 1;
        }
        let mut wins = vec![false; boards.len()];
        for &i in &won {
            wins[i] = true;
        }
        while let Some(i) = won.pop() {
            for &b in &before[i] {
                open[b] -= usize::from(open[b] > 0);
                if open[b] == 0 && !wins[b] {
                    wins[b] = true;
                    won.push(b);
                }
            }
        }
        Some(boards.into_iter().zip(wins).collect())
    }

    /// Follow the shortest proofs the table has from `board`, which the
    /// attacker wins, against every reply. Nothing may be missing, and no
    /// proof may take more plies than the one before it leaves.
    fn follow_table(
        solver: &TtSolver,
        board: &mut Board,
        is_or: bool,
        seen: &mut HashMap<ExactBoardKey, i64>,
    ) -> i64 {
        let key = ExactBoardKey::from_board(board);
        if let Some(&plies) = seen.get(&key) {
            return plies;
        }
        let moves = if is_or {
            checking_moves(board)
        } else {
            let (mut real, inter) = evasion_moves(board);
            real.extend(inter);
            real
        };
        if !is_or && moves.is_empty() {
            return 0;
        }
        let attacker = solver.attacker_color;
        let sfen = board.to_sfen();
        let LookupHit::Proven { win, .. } = solver.tt.lookup(board, attacker, is_or, true) else {
            panic!("no proof of {sfen}");
        };
        let plies = win.plies_with(pack_hand(board.hand(attacker)));
        seen.insert(key, plies);
        let next = if is_or {
            vec![solver.won_checks(board, &moves)[0].1]
        } else {
            moves
        };
        for mv in next {
            let undo = board.make_move(mv);
            let left = follow_table(solver, board, !is_or, seen);
            assert!(left < plies, "{plies} plies, then {left}: {sfen}");
            board.unmake_move(mv, undo);
        }
        plies
    }

    /// Solve `root` and hold the verdict and every settled table entry
    /// against the exhaustive analysis. Returns the verified verdict, or
    /// `None` if the position is too large to analyse.
    fn check_against_exhaustive(root: &Board, limit: usize, budget: u64) -> Option<TtRawVerdict> {
        let all = exhaustive(root, limit)?;
        let sfen = root.to_sfen();
        let mut solver = TtSolver::with_clusters_for_test(1 << 14);
        solver.configure(true, true, budget, None, None);
        let raw = solver.solve(root);
        if raw.verdict == TtRawVerdict::Mate {
            solver.attacker_color = root.turn;
            follow_table(&solver, &mut root.clone(), true, &mut HashMap::new());
        }
        let stats = solver
            .solve_verified(root, &mut Control::unlimited())
            .unwrap();
        match stats.raw.verdict {
            TtRawVerdict::Mate => assert!(all[0].1, "false mate on {sfen}"),
            TtRawVerdict::NoMate => assert!(!all[0].1, "false no-mate on {sfen}"),
            TtRawVerdict::Unknown => {}
        }
        for (board, wins) in &all {
            match solver
                .tt
                .lookup(board, root.turn, board.turn == root.turn, true)
            {
                LookupHit::Proven { .. } => {
                    assert!(wins, "false proof of {} on {sfen}", board.to_sfen());
                }
                LookupHit::Disproven { .. } => {
                    assert!(!wins, "false disproof of {} on {sfen}", board.to_sfen());
                }
                LookupHit::Exact { .. } | LookupHit::Miss { .. } => {}
            }
        }
        Some(match stats.verdict {
            TtVerifiedVerdict::Mate(_) => TtRawVerdict::Mate,
            TtVerifiedVerdict::NoMate(_) => TtRawVerdict::NoMate,
            TtVerifiedVerdict::Unknown => {
                assert_eq!(
                    stats.raw.verdict,
                    TtRawVerdict::Unknown,
                    "true verdict without a certificate on {sfen}"
                );
                TtRawVerdict::Unknown
            }
        })
    }

    /// A small position without an attacking king: long-range pieces that
    /// can go around in circles and a defender who can drop in between.
    fn small_position(seed: &mut u64) -> Option<Board> {
        let mut roll = |n: u64| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed >> 11) % n
        };
        let mut squares = vec![String::new(); 81];
        let (rank, file) = (roll(2), roll(9));
        squares[(rank * 9 + file) as usize] = "k".into();
        let mut place = |pieces: &[&str], near: bool, roll: &mut dyn FnMut(u64) -> u64| {
            let at = if near {
                let file = (file + roll(5)).saturating_sub(2).min(8);
                roll(5) * 9 + file
            } else {
                roll(81)
            } as usize;
            if squares[at].is_empty() {
                squares[at] = pieces[roll(pieces.len() as u64) as usize].into();
            }
        };
        for _ in 0..roll(3) {
            place(&["R", "B", "+R", "+B", "L"], false, &mut roll);
        }
        for _ in 0..1 + roll(4) {
            place(&["G", "S", "+P", "N", "P", "+S"], true, &mut roll);
        }
        for _ in 0..roll(5) {
            place(&["p", "l", "n", "s", "g", "+p"], true, &mut roll);
        }
        let mut sfen = String::new();
        for rank in squares.chunks(9) {
            let mut empty = 0;
            for piece in rank {
                if piece.is_empty() {
                    empty += 1;
                    continue;
                }
                if empty > 0 {
                    sfen += &std::mem::take(&mut empty).to_string();
                }
                sfen += piece;
            }
            if empty > 0 {
                sfen += &empty.to_string();
            }
            sfen += "/";
        }
        sfen.pop();
        let mut hands = String::new();
        for (piece, odds) in [
            ("G", 3),
            ("S", 3),
            ("N", 5),
            ("P", 5),
            ("g", 6),
            ("s", 6),
            ("p", 4),
        ] {
            if roll(odds) == 0 {
                hands += piece;
            }
        }
        if hands.is_empty() {
            hands = "-".into();
        }
        let board = Board::from_sfen(&format!("{sfen} b {hands} 1")).ok()?;
        (!in_check(&board, Color::White)).then_some(board)
    }

    #[test]
    fn settled_results_agree_with_exhaustive_analysis() {
        let mut seed = 0x5EED_0F_C12C1E5;
        let mut seen = HashMap::new();
        for _ in 0..RANDOM_POSITIONS {
            let Some(board) = small_position(&mut seed) else {
                continue;
            };
            if let Some(verdict) = check_against_exhaustive(&board, 30_000, 300_000) {
                *seen.entry(format!("{verdict:?}")).or_insert(0) += 1;
            }
        }
        assert!(seen["Mate"] > 0 && seen["NoMate"] > 0, "{seen:?}");
    }
    const RANDOM_POSITIONS: usize = 400;

    /// Small positions the attacker wins by going around in circles until
    /// the defender has nothing left to drop in between.
    const CIRCLES: [&str; 8] = [
        "7kL/3+R1G3/9/6+P2/9/9/9/9/9 b P2l 1",
        "5G3/8k/5+p3/5+B2S/9/9/9/9/9 b N2p 1",
        "8k/5+BS1+p/7G1/6P1P/9/9/9/9/9 b Sl 1",
        "7k1/+R8/5SP2/5n+P2/9/9/9/9/9 b P2p 1",
        "8k/9/5R2p/6L+P1/9/9/9/9/9 b 2l 1",
        "8k/8+p/4RG2P/5+P1S1/9/9/9/9/9 b Pp 1",
        "6+p1k/9/5G3/6+R2/9/9/9/9/9 b G2p 1",
        "9/5R+p1k/9/6L1G/9/9/9/9/9 b 2l 1",
    ];

    /// Solve one of [`CIRCLES`].
    fn solve_circle(sfen: &str) -> (Board, TtSolver, TtSearchStats) {
        let root = Board::from_sfen(sfen).unwrap();
        let mut solver = TtSolver::with_clusters_for_test(1 << 12);
        solver.configure(true, true, 100_000, None, None);
        let raw = solver.solve(&root);
        assert_eq!(raw.verdict, TtRawVerdict::Mate, "{sfen}");
        (root, solver, raw)
    }

    fn assert_certified(root: &Board, solver: &mut TtSolver, raw: TtSearchStats) {
        let stats = solver
            .certify_raw(root, raw, &mut Control::unlimited())
            .unwrap();
        assert!(
            matches!(stats.verdict, TtVerifiedVerdict::Mate(_)),
            "no verified proof of {}",
            root.to_sfen()
        );
    }

    #[test]
    fn circles_that_win_pieces_turn_into_verified_proofs() {
        for sfen in CIRCLES {
            let (root, mut solver, raw) = solve_circle(sfen);
            assert!(
                (solver.tt.slots.entries())
                    .any(|e| e.valid() && e.pn == 0 && e.win().plies.fewer > 0),
                "no circle in {sfen}"
            );
            follow_table(&solver, &mut root.clone(), true, &mut HashMap::new());
            assert_certified(&root, &mut solver, raw);
        }
    }

    #[test]
    fn extraction_finds_again_what_the_table_lost() {
        for (i, sfen) in CIRCLES.into_iter().enumerate() {
            for nth in 2..5 {
                let (root, mut solver, raw) = solve_circle(sfen);
                let mut lost = 0;
                let slots = &solver.tt.slots;
                for (c, cluster) in slots.clusters.iter().enumerate() {
                    for (way, place) in cluster.iter().enumerate() {
                        if place.get().valid() && (c + way + i) % nth == 0 {
                            place.set(TtEntry::default());
                            slots.tags[c].put(way, 0);
                            lost += 1;
                        }
                    }
                }
                assert!(lost > 0);
                slots.stored_entries.0.fetch_sub(lost, Ordering::Relaxed);
                assert_certified(&root, &mut solver, raw);
                assert!(solver.barred.is_empty() && solver.path.is_empty());
            }
        }
    }

    #[test]
    fn threads_agree_with_one_and_certify_what_they_find() {
        let lost = "9/9/9/9/4k4/9/9/9/4R4 b - 1";
        let mut sweeps = 0;
        for (sfen, clusters, mate) in (CIRCLES.into_iter().map(|sfen| (sfen, 1 << 12, true)))
            // So small a table does not hold everything.
            .chain(CIRCLES.into_iter().map(|sfen| (sfen, 1 << 8, true)))
            .chain([(lost, 1 << 12, false), (lost, 1 << 8, false)])
        {
            let root = Board::from_sfen(sfen).unwrap();
            for threads in [2, 5] {
                let mut solver = TtSolver::with_clusters_for_test(clusters);
                solver.configure(true, true, 5_000_000, None, None);
                solver.set_threads(threads);
                let stats = solver
                    .solve_verified(&root, &mut Control::unlimited())
                    .unwrap();
                let found = match stats.verdict {
                    TtVerifiedVerdict::Mate(_) => Some(true),
                    TtVerifiedVerdict::NoMate(_) => Some(false),
                    TtVerifiedVerdict::Unknown => None,
                };
                assert_eq!(found, Some(mate), "{sfen} {clusters} {threads}");
                assert!(solver.team.is_none());
                assert!(!solver.tt.slots.shared.load(Ordering::Relaxed));
                sweeps += solver.tt.gc_count;
            }
        }
        assert!(sweeps > 0);
    }

    #[test]
    fn threads_stop_together() {
        // 25 plies, out of reach for so few visits.
        let sfen = "2l2S2s/7l+P/5B3/3+Snp1p+p/3n1kl2/7R1/1PPP4+l/3S2N1G/3B1N2+R b P3g10p 1";
        let root = Board::from_sfen(sfen).unwrap();
        let stopped = Arc::new(AtomicBool::new(true));
        for (budget, stop) in [(2_000, None), (u64::MAX, Some(stopped))] {
            let mut solver = TtSolver::with_clusters_for_test(1 << 12);
            solver.configure(true, true, budget, stop, None);
            solver.set_threads(3);
            let raw = solver.solve(&root);
            assert_eq!(raw.verdict, TtRawVerdict::Unknown);
            assert!(raw.visits <= 2_000 + 3 * 64, "{}", raw.visits);
        }
    }

    #[test]
    fn plies_survive_packing_and_compare_over_all_hands() {
        let all = [0, 1, 7, 40, 41, 80, 3_000, Plies::LONGEST]
            .into_iter()
            .flat_map(|most| [0, 1, 5, 80, Plies::STEEPEST].map(|fewer| Plies { most, fewer }));
        let hands = [[0; 7], [2, 0, 1, 0, 0, 0, 0], [3, 1, 1, 0, 2, 0, 1]].map(|h| pack_hand(&h));
        for a in all.clone() {
            assert_ne!(a.pack(), 0);
            assert_eq!(Plies::unpack(a.pack()), a);
            for b in all.clone() {
                for (i, &need) in hands.iter().enumerate() {
                    for (j, &other) in hands.iter().enumerate() {
                        let from = hands[i.max(j)];
                        let extra = |need| packed_count(from) - packed_count(need);
                        assert_eq!(
                            a.within(need, b, other, from),
                            (0..=Plies::PIECES)
                                .all(|n| a.with(extra(need) + n) <= b.with(extra(other) + n)),
                            "{a:?} {b:?}"
                        );
                    }
                }
            }
        }
        // What does not come from `pack` has no known length.
        assert_eq!(Plies::unpack(INF).most, Plies::LONGEST);
    }

    #[test]
    fn a_shorter_proof_stays_beside_one_that_asks_for_less() {
        let wins = |need: [u8; 7], most| Win {
            hands: (pack_hand(&need), PACKED_MAX_HAND),
            plies: Plies { most, fewer: 0 },
            open: 0,
        };
        let short = wins([1, 0, 0, 0, 0, 0, 0], 5);
        let wide = wins([0; 7], 9);
        for order in [[short, wide], [wide, short]] {
            let mut tt = TtTable::with_clusters(1);
            for win in order {
                let (atk, def) = win.hands;
                tt.store(3, 4, true, atk, def, 0, win.plies.pack(), 1, None, true);
            }
            let found = |atk: [u8; 7]| match tt.lookup_keys(3, 4, pack_hand(&atk), 0, true, true) {
                LookupHit::Proven { win, .. } => win,
                _ => panic!("no proof for {atk:?}"),
            };
            assert_eq!(found([1, 0, 0, 0, 0, 0, 0]), short);
            assert_eq!(found([2, 1, 0, 0, 0, 0, 0]), short);
            assert_eq!(found([0, 1, 0, 0, 0, 0, 0]), wide);
            // One that is no longer and asks for no more replaces both.
            let best = wins([0; 7], 5);
            let (atk, def) = best.hands;
            tt.store(3, 4, true, atk, def, 0, best.plies.pack(), 1, None, true);
            for hand in [[1, 0, 0, 0, 0, 0, 0], [0; 7]] {
                match tt.lookup_keys(3, 4, pack_hand(&hand), 0, true, true) {
                    LookupHit::Proven { win, .. } => assert_eq!(win.plies.most, 5),
                    _ => panic!("no proof for {hand:?}"),
                }
            }
        }
    }

    #[test]
    fn export_disproof_facts_exports_every_disproof_and_only_true_ones() {
        // Regression (Method A independent review, condition 2b): the
        // proof -> refine transfer relies on the proof TT's store
        // discipline. A result that rests on the line it was found on must
        // stay out of the table, whichever way it is reached. In this
        // position (rook vs bare king) nearly every line comes back to
        // itself, so the export is exercised exactly where such a result
        // could slip in.
        let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
        let mut solver = TtSolver::new(4);
        solver.configure(true, true, 2_000_000, None, None);
        let _ = solver.solve_verified(&board, &mut Control::unlimited());

        let mut terminal: Vec<(u64, u64, bool, u32, u32, u32)> = Vec::new();
        for e in solver.tt.slots.entries() {
            if e.valid() && e.dn == 0 && e.pn != 0 {
                terminal.push((
                    e.key_lo,
                    e.key_hi,
                    e.is_or(),
                    e.hand_atk,
                    e.hand_def,
                    e.amount_val(),
                ));
            }
        }
        assert!(
            solver.line_results.iter().any(|r| r.line != 0 && !r.won),
            "precondition: the search must meet results that rest on their line"
        );
        assert!(
            !terminal.is_empty(),
            "precondition: the search must store terminal disproof entries"
        );

        let mut exported: Vec<(u64, u64, bool, u32, u32, u32)> = solver
            .export_disproof_facts()
            .iter()
            .map(|f| {
                (
                    f.key_lo, f.key_hi, f.is_or, f.hand_atk, f.hand_def, f.amount,
                )
            })
            .collect();
        terminal.sort();
        exported.sort();
        assert_eq!(exported, terminal);

        for (position, wins) in exhaustive(&board, 100_000).expect("a small position") {
            let hands = (
                pack_hand(position.hand(board.turn)),
                pack_hand(position.hand(board.turn.opp())),
            );
            let is_or = position.turn == board.turn;
            assert!(
                !wins
                    || !solver.export_disproof_facts().iter().any(|f| {
                        (f.key_lo, f.key_hi, f.is_or)
                            == (position.board_hash, position.board_hash2, is_or)
                            && hand_geq(f.hand_atk, hands.0)
                            && hand_geq(hands.1, f.hand_def)
                    }),
                "exported a false disproof of {}",
                position.to_sfen()
            );
        }
    }

    #[test]
    fn extract_proof_dag_honors_control_stop_flag_and_budget() {
        let board = Board::from_sfen("9/9/9/9/4k4/9/9/9/4R4 b - 1").unwrap();
        let mut solver = TtSolver::with_clusters_for_test(16);
        let stop = AtomicBool::new(true);
        let mut ctl = Control::new(Some(&stop), None, None);
        assert_eq!(
            solver.extract_proof_dag(&board, &mut ctl).err(),
            Some(StopReason::Cancelled)
        );
        let mut ctl_budget = Control::new(None, None, Some(10));
        let res = solver.extract_proof_dag(&board, &mut ctl_budget);
        assert!(
            matches!(res, Err(StopReason::NodeBudget)) || matches!(res, Ok(None)),
            "small node budget must bound on-demand reprove"
        );
    }

    #[test]
    fn child_arena_always_truncates_to_empty_on_mate_nomate_and_abort() {
        for (sfen, budget, expect_verdict) in [
            ("4k4/9/4P4/9/9/9/9/9/9 b G 1", 100_000, TtRawVerdict::Mate),
            ("4k4/9/9/9/9/9/9/9/9 b P 1", 200_000, TtRawVerdict::NoMate),
            ("9/9/9/9/4k4/9/9/9/4R4 b - 1", 200_000, TtRawVerdict::NoMate),
            (
                "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1",
                500,
                TtRawVerdict::Unknown,
            ),
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut solver = TtSolver::with_clusters_for_test(64);
            solver.configure(true, true, budget, None, None);
            let stats = solver.solve(&board);
            assert_eq!(stats.verdict, expect_verdict, "sfen={sfen}");
            assert!(
                solver.child_arena.is_empty(),
                "child_arena leaked {} entries after solve on {sfen}",
                solver.child_arena.len()
            );
        }
    }

    #[test]
    fn fused_single_pass_second_val_matches_multipass_with_blocked_and_path_cycles() {
        // Synthetic verification that tracking `(min1_val, min1_idx, min2_val)`
        // over all children while selecting `best_i` over eligible children
        // reproduces the exact `second_val` of the multi-pass loop even when
        // the global minimum child is `reprove_blocked`, on `path`, or tied.
        let cases: &[&[(u32, bool)]] = &[
            &[(2, false)],
            &[(2, false), (2, false)],
            &[(2, true), (5, false), (7, false)],
            &[(5, false), (2, true), (7, false)],
            &[(2, true), (2, false), (9, false)],
            &[(INF, false), (INF, false)],
            &[(3, true), (3, true), (4, false), (4, false)],
        ];
        for &case in cases {
            let mut best_i: Option<usize> = None;
            let mut best_key = INF;
            let mut min1_val = INF;
            let mut min1_idx: Option<usize> = None;
            let mut min2_val = INF;
            for (i, &(k, blocked)) in case.iter().enumerate() {
                if k < min1_val {
                    min2_val = min1_val;
                    min1_val = k;
                    min1_idx = Some(i);
                } else if k < min2_val {
                    min2_val = k;
                }
                if !blocked && k < best_key {
                    best_key = k;
                    best_i = Some(i);
                }
            }
            let Some(bi) = best_i else { continue };
            let fused_second = if min1_idx == Some(bi) {
                min2_val
            } else {
                min1_val
            };
            let mut ref_second = INF;
            for (j, &(k, _)) in case.iter().enumerate() {
                if j != bi && k < ref_second {
                    ref_second = k;
                }
            }
            assert_eq!(fused_second, ref_second, "case={case:?}, bi={bi}");
        }
    }

    #[test]
    fn small_tree_gc_sweeps_small_non_terminals_and_never_evicts_terminals() {
        let mut tt = TtTable::with_clusters(4);
        tt.use_small_tree_gc = true;
        let atk = pack_hand(&[1, 0, 0, 0, 0, 0, 0]);
        let def = pack_hand(&[0; 7]);
        // Neighbouring numbers go to neighbouring clusters.
        let key = |k: u64| k << 30;
        // Store 4 terminal entries (2 proven, 2 disproven) with tiny amount=1.
        for k in 0..2u64 {
            tt.store_with_dist(key(k), 100 + k, true, atk, def, 0, INF, 1, 7, None, true);
            tt.store_with_dist(
                key(10 + k),
                200 + k,
                false,
                atk,
                def,
                INF,
                0,
                1,
                9,
                None,
                true,
            );
        }
        // Store 24 small non-terminal entries (amount=1) to exceed 75% of 32 slots.
        for k in 100..124u64 {
            tt.store_with_dist(key(k), 300 + k, true, atk, def, 5, 7, 1, 1525, None, true);
        }
        assert!(tt.gc_count >= 1, "Small-Tree GC must trigger at >=75% load");
        // Verify all 4 terminal entries survived GC intact.
        for k in 0..2u64 {
            assert!(matches!(
                tt.lookup_keys(key(k), 100 + k, atk, def, true, true),
                LookupHit::Proven { .. }
            ));
            assert!(matches!(
                tt.lookup_keys(key(10 + k), 200 + k, atk, def, false, true),
                LookupHit::Disproven { .. }
            ));
        }
        // Verify stored_entries matches exact live slot count and min_dist round-trips.
        let actual_valid = tt.slots.entries().filter(|e| e.valid()).count();
        assert_eq!(tt.stored_entries(), actual_valid);
        let packed = TtEntry::pack_amount_dist(123_456, 1525);
        let e = TtEntry {
            amount: packed,
            ..TtEntry::default()
        };
        assert_eq!(e.amount_val(), 123_456);
        assert_eq!(e.min_dist(), 1525);
    }

    #[test]
    fn tca_preserves_soundness_and_termination_on_cyclic_and_mate_positions() {
        for sfen in [
            "4k4/9/4P4/9/9/9/9/9/9 b G 1",
            "4k4/9/9/9/9/9/9/9/9 b P 1",
            "9/9/9/9/4k4/9/9/9/4R4 b - 1",
        ] {
            let board = Board::from_sfen(sfen).unwrap();
            let mut s_off = TtSolver::with_clusters_for_test(64);
            s_off.use_tca = false;
            s_off.configure(true, true, 100_000, None, None);
            let r_off = s_off
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            let mut s_on = TtSolver::with_clusters_for_test(64);
            s_on.use_tca = true;
            s_on.configure(true, true, 100_000, None, None);
            let r_on = s_on
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            assert_eq!(
                std::mem::discriminant(&r_off.verdict),
                std::mem::discriminant(&r_on.verdict),
                "verified verdict mismatch on {sfen}"
            );
        }
    }

    #[test]
    fn search_depth_limit_degrades_to_unknown_without_tt_or_arena_corruption() {
        let cases = [
            // Mate in 3 (z076)
            "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
            // Mate in 19 (z010)
            "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1",
            // NoMate (uchifuzume forbidden)
            "4k4/9/9/9/9/9/9/9/9 b P 1",
            // NoMate (rook vs king with pawn)
            "9/9/9/9/4k4/9/9/9/4R4 b p 1",
        ];

        let verdict_kind = |v: &TtVerifiedVerdict| match v {
            TtVerifiedVerdict::Mate(_) => "Mate",
            TtVerifiedVerdict::NoMate(_) => "NoMate",
            TtVerifiedVerdict::Unknown => "Unknown",
        };
        let raw_kind = |pn: u32, dn: u32, aborted: bool| {
            if aborted {
                "Unknown"
            } else if pn == 0 {
                "Mate"
            } else if dn == 0 {
                "NoMate"
            } else {
                "Unknown"
            }
        };

        let mut saw_pos_child_truncation_mate = false;
        let mut saw_pos_child_truncation_nomate = false;

        for sfen in cases {
            let board = Board::from_sfen(sfen).unwrap();
            let mut base_solver = TtSolver::with_clusters_for_test(64);
            base_solver.configure(true, true, 500_000, None, None);
            let base = base_solver
                .solve_verified(&board, &mut Control::unlimited())
                .unwrap();

            for limit in [0usize, 1, 2, 4, 8] {
                let mut solver = TtSolver::with_clusters_for_test(64);
                solver.configure(true, true, 500_000, None, None);
                solver.set_max_search_depth(limit);
                let stats = solver
                    .solve_verified(&board, &mut Control::unlimited())
                    .unwrap();

                assert!(
                    stats.raw.max_depth <= limit,
                    "max_depth {} exceeded limit {} on {sfen}",
                    stats.raw.max_depth,
                    limit
                );
                assert!(
                    solver.child_arena.is_empty(),
                    "child_arena leaked {} entries at limit={limit} on {sfen}",
                    solver.child_arena.len()
                );
                assert!(
                    solver.path.is_empty(),
                    "path leaked {} entries at limit={limit} on {sfen}",
                    solver.path.len()
                );
                assert_eq!(solver.depth_base, 0);

                if stats.raw.depth_limited {
                    assert_eq!(
                        stats.raw.verdict,
                        TtRawVerdict::Unknown,
                        "depth-limited search must return raw Unknown (limit={limit}, sfen={sfen})"
                    );
                    assert!(
                        matches!(stats.verdict, TtVerifiedVerdict::Unknown),
                        "depth-limited search must return verified Unknown (limit={limit}, sfen={sfen})"
                    );
                    // Root is on the active path when truncated; its TT entry must not be written.
                    assert!(
                        matches!(
                            solver.tt.lookup(&board, board.turn, true, false),
                            LookupHit::Miss { .. }
                        ),
                        "truncated root must not write incomplete TT entry (limit={limit}, sfen={sfen})"
                    );
                    if limit >= 1 && stats.raw.max_depth >= 1 {
                        match base.verdict {
                            TtVerifiedVerdict::Mate(_) => saw_pos_child_truncation_mate = true,
                            TtVerifiedVerdict::NoMate(_) => saw_pos_child_truncation_nomate = true,
                            TtVerifiedVerdict::Unknown => {}
                        }
                    }

                    // Reuse the exact same TT WITHOUT clearing it (`solve()` clears TT, so call
                    // `search_node` directly after restoring `DEFAULT_MAX_SEARCH_DEPTH`) and
                    // verify the resumed verdict matches the fresh-TT baseline.
                    solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
                    solver.attacker_color = board.turn;
                    solver.visits = 0;
                    solver.max_depth = 0;
                    solver.depth_base = 0;
                    solver.aborted = false;
                    solver.depth_limited = false;
                    let mut work = board.clone();
                    let SearchNodeOut { pn, dn, .. } =
                        solver.search_node(&mut work, true, INF, INF, None);
                    assert_eq!(
                        raw_kind(pn, dn, solver.aborted),
                        verdict_kind(&base.verdict),
                        "reused-TT search diverged from fresh-TT baseline after limit={limit} on {sfen}"
                    );
                    match base.verdict {
                        TtVerifiedVerdict::Mate(_) => {
                            let (dag, _) = solver
                                .extract_proof_dag(&board, &mut Control::unlimited())
                                .unwrap()
                                .expect("reused TT must extract a complete proof DAG");
                            assert!(
                                crate::proof::verify_proof_dag_strict(
                                    &board,
                                    &dag,
                                    board.turn,
                                    &mut Control::unlimited(),
                                )
                                .unwrap()
                                .is_some(),
                                "reused-TT proof DAG must pass strict verification"
                            );
                        }
                        TtVerifiedVerdict::NoMate(_) => {
                            let cert = solver
                                .extract_disproof_certificate(&board, &mut Control::unlimited())
                                .unwrap()
                                .expect("reused TT must extract a complete disproof certificate");
                            assert!(
                                verify_disproof_certificate(
                                    &board,
                                    &cert,
                                    &mut Control::unlimited(),
                                )
                                .unwrap(),
                                "reused-TT disproof certificate must pass verification"
                            );
                        }
                        TtVerifiedVerdict::Unknown => {}
                    }
                } else {
                    assert_eq!(
                        verdict_kind(&stats.verdict),
                        verdict_kind(&base.verdict),
                        "non-depth-limited verdict diverged at limit={limit} on {sfen}"
                    );
                }
            }
        }
        assert!(
            saw_pos_child_truncation_mate,
            "expected at least one Mate case to trigger child-node truncation at positive limit"
        );
        assert!(
            saw_pos_child_truncation_nomate,
            "expected at least one NoMate case to trigger child-node truncation at positive limit"
        );

        // Pre-seeded non-terminal TT entries on both root and EVERY checking-move child must
        // remain completely untouched when a positive-limit child truncation occurs (tested
        // directly via `search_node` without clearing TT), and reusing that exact TT after
        // restoring the limit must match the fresh-TT Mate verdict.
        // Seeding candidate 0 with the strictly smallest pn (`pn=2`) while seeding every other
        // candidate `i >= 1` with larger unique `(pn=10+i, dn=20+i)` guarantees both that
        // candidate 0 is the child actually selected and truncated at depth 1 and that no other
        // candidate's TT entry is modified either.
        let z010 =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        let checks = checking_moves(&z010);
        assert!(!checks.is_empty(), "z010 must have checking moves");

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        struct EntryBits {
            key_lo: u64,
            key_hi: u64,
            hand_atk: u32,
            hand_def: u32,
            pn: u32,
            dn: u32,
            amount: u32,
            meta: u32,
        }
        struct SeededChild {
            mv: Move,
            board: Board,
            pn: u32,
            dn: u32,
            best_mv: Option<Move>,
            min_dist: u16,
            snapshot: EntryBits,
        }
        let entry_bits = |e: TtEntry| -> EntryBits {
            EntryBits {
                key_lo: e.key_lo,
                key_hi: e.key_hi,
                hand_atk: e.hand_atk,
                hand_def: e.hand_def,
                pn: e.pn,
                dn: e.dn,
                amount: e.amount,
                meta: e.meta,
            }
        };
        let find_exact_entry = |tt: &TtTable, board: &Board, attacker: Color, is_or: bool| {
            let ha = pack_hand(board.hand(attacker));
            let hd = pack_hand(board.hand(attacker.opp()));
            tt.slots
                .entries()
                .find(|e| {
                    e.valid()
                        && e.key_lo == board.board_hash
                        && e.key_hi == board.board_hash2
                        && e.is_or() == is_or
                        && e.hand_atk == ha
                        && e.hand_def == hd
                })
                .map(entry_bits)
        };

        let mut solver = TtSolver::with_clusters_for_test(256);
        solver.configure(true, true, 500_000, None, None);
        let root_ha = pack_hand(z010.hand(z010.turn));
        let root_hd = pack_hand(z010.hand(z010.turn.opp()));
        let root_best_mv = Some(checks[0]);
        let root_min_dist = 42u16;
        solver.tt.store_with_dist(
            z010.board_hash,
            z010.board_hash2,
            true,
            root_ha,
            root_hd,
            7,
            11,
            3,
            root_min_dist,
            root_best_mv,
            false,
        );
        let root_snapshot = find_exact_entry(&solver.tt, &z010, z010.turn, true)
            .expect("precondition: seeded root entry must exist in TT");

        let mut seeded_children: Vec<SeededChild> = Vec::with_capacity(checks.len());
        for (i, mv) in checks.into_iter().enumerate() {
            let mut child_board = z010.clone();
            child_board.make_move(mv);
            let (seed_pn, seed_dn) = if i == 0 {
                (2u32, 100u32)
            } else {
                (10u32 + i as u32, 20u32 + i as u32)
            };
            let seed_best_mv = Some(mv);
            let seed_min_dist = 100u16 + i as u16;
            let seed_amount = 5u32 + i as u32;
            let child_ha = pack_hand(child_board.hand(z010.turn));
            let child_hd = pack_hand(child_board.hand(z010.turn.opp()));
            solver.tt.store_with_dist(
                child_board.board_hash,
                child_board.board_hash2,
                false,
                child_ha,
                child_hd,
                seed_pn,
                seed_dn,
                seed_amount,
                seed_min_dist,
                seed_best_mv,
                false,
            );
            let snapshot = find_exact_entry(&solver.tt, &child_board, z010.turn, false)
                .expect("precondition: seeded child entry must exist in TT");
            seeded_children.push(SeededChild {
                mv,
                board: child_board,
                pn: seed_pn,
                dn: seed_dn,
                best_mv: seed_best_mv,
                min_dist: seed_min_dist,
                snapshot,
            });
        }
        assert!(
            matches!(
                solver.tt.lookup(&z010, z010.turn, true, false),
                LookupHit::Exact {
                    pn: 7,
                    dn: 11,
                    best_mv,
                    min_dist,
                    ..
                } if best_mv == root_best_mv && min_dist == root_min_dist
            ),
            "precondition: seeded root entry metadata must match before depth-limited search"
        );
        for c in &seeded_children {
            assert!(
                matches!(
                    solver.tt.lookup(&c.board, z010.turn, false, false),
                    LookupHit::Exact {
                        pn,
                        dn,
                        best_mv,
                        min_dist,
                        ..
                    } if pn == c.pn
                        && dn == c.dn
                        && best_mv == c.best_mv
                        && min_dist == c.min_dist
                ),
                "precondition: seeded child {:?} must be retrievable with exact metadata before depth-limited search",
                c.mv
            );
        }

        solver.set_max_search_depth(1);
        solver.attacker_color = z010.turn;
        solver.visits = 0;
        solver.max_depth = 0;
        solver.depth_base = 0;
        solver.aborted = false;
        solver.depth_limited = false;
        let mut work = z010.clone();
        let _ = solver.search_node(&mut work, true, INF, INF, None);
        assert!(
            solver.aborted && solver.depth_limited && solver.max_depth == 1,
            "limit=1 on z010 must trigger child-node truncation at depth 1"
        );
        assert!(solver.child_arena.is_empty());
        assert!(solver.path.is_empty());
        assert!(
            matches!(
                solver.tt.lookup(&z010, z010.turn, true, false),
                LookupHit::Exact {
                    pn: 7,
                    dn: 11,
                    best_mv,
                    min_dist,
                    ..
                } if best_mv == root_best_mv && min_dist == root_min_dist
            ),
            "pre-seeded root TT entry (pn/dn/best_mv/min_dist) was modified during depth-limited unwind"
        );
        assert_eq!(
            find_exact_entry(&solver.tt, &z010, z010.turn, true),
            Some(root_snapshot),
            "pre-seeded root TtEntry raw fields were modified during depth-limited unwind"
        );
        for c in &seeded_children {
            assert!(
                matches!(
                    solver.tt.lookup(&c.board, z010.turn, false, false),
                    LookupHit::Exact {
                        pn,
                        dn,
                        best_mv,
                        min_dist,
                        ..
                    } if pn == c.pn
                        && dn == c.dn
                        && best_mv == c.best_mv
                        && min_dist == c.min_dist
                ),
                "pre-seeded child TT entry metadata for {:?} was modified during depth-limited truncation",
                c.mv
            );
            assert_eq!(
                find_exact_entry(&solver.tt, &c.board, z010.turn, false),
                Some(c.snapshot),
                "pre-seeded child TtEntry raw fields for {:?} were modified during depth-limited truncation",
                c.mv
            );
        }

        // Resume with the exact same TT (no clear) after restoring the default depth limit.
        solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
        solver.visits = 0;
        solver.max_depth = 0;
        solver.depth_base = 0;
        solver.aborted = false;
        solver.depth_limited = false;
        let mut work2 = z010.clone();
        let pn = solver.search_node(&mut work2, true, INF, INF, None).pn;
        assert!(
            !solver.aborted && pn == 0,
            "reused TT must solve z010 as Mate"
        );
        let (dag, _) = solver
            .extract_proof_dag(&z010, &mut Control::unlimited())
            .unwrap()
            .expect("reused TT must extract proof DAG for z010");
        assert!(
            crate::proof::verify_proof_dag_strict(
                &z010,
                &dag,
                z010.turn,
                &mut Control::unlimited(),
            )
            .unwrap()
            .is_some(),
            "reused-TT proof DAG for z010 must pass strict verification"
        );
    }

    #[test]
    fn certification_has_time_of_its_own() {
        let board = Board::from_sfen("9/9/6l2/5p3/3+pp4/4k4/3R5/9/4B4 b RBG3g4s4n3l15p 1").unwrap();
        let mut solver = TtSolver::with_clusters_for_test(1 << 12);
        solver.configure(true, true, 1_000_000, None, None);
        let raw = solver.solve(&board);
        assert_eq!(raw.verdict, TtRawVerdict::Mate);
        // The search has used up its time, and the table has lost the proof.
        solver.deadline = Some(Instant::now());
        solver.tt.clear();
        let later = Instant::now() + std::time::Duration::from_secs(60);
        let certified = solver
            .certify_raw(&board, raw, &mut Control::new(None, Some(later), None))
            .unwrap();
        assert!(matches!(certified.verdict, TtVerifiedVerdict::Mate(_)));
    }

    #[test]
    fn extract_rec_on_demand_reprove_enforces_combined_depth_limit() {
        let z010 =
            Board::from_sfen("9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1")
                .unwrap();
        // Tiny TT forces evictions during solve so extract_proof_dag invokes on-demand re-prove.
        let mut solver = TtSolver::with_clusters_for_test(8);
        solver.configure(true, true, 1_000_000, None, None);
        let raw = solver.solve(&z010);
        assert_eq!(raw.verdict, TtRawVerdict::Mate);

        // Lower search depth limit so combined `depth_base + path.len()` aborts re-proving.
        solver.set_max_search_depth(2);
        let mut ctl = Control::new(None, None, Some(2_000_000));
        let extracted = solver
            .extract_proof_dag(&z010, &mut ctl)
            .expect("depth-limited re-prove must not raise Control StopReason");
        assert!(
            extracted.is_none(),
            "depth-limited on-demand re-prove must safely degrade to None (Unknown)"
        );
        assert!(
            solver.reprove_depth_limited,
            "narrow depth limit must actually trigger depth_limited during on-demand re-proving"
        );
        assert_eq!(solver.depth_base, 0);
        assert!(solver.child_arena.is_empty());
        assert!(solver.path.is_empty());

        // `certify_raw` must surface `reprove_depth_limited` on `TtVerifiedStats` while
        // downgrading to `Unknown` even though the raw search itself was not depth-limited.
        let mut ctl_cert = Control::new(None, None, Some(2_000_000));
        let cert_limited = solver
            .certify_raw(&z010, raw.clone(), &mut ctl_cert)
            .expect("depth-limited certify_raw must not raise StopReason");
        assert!(matches!(cert_limited.verdict, TtVerifiedVerdict::Unknown));
        assert!(!cert_limited.raw.depth_limited);
        assert!(
            cert_limited.reprove_depth_limited,
            "TtVerifiedStats must surface reprove_depth_limited when extraction hits depth limit"
        );

        // The exact same position and solver must succeed in proof extraction once the depth
        // limit is restored to a sufficient bound, resetting `reprove_depth_limited` to false.
        solver.set_max_search_depth(DEFAULT_MAX_SEARCH_DEPTH);
        let mut ctl_ok = Control::new(None, None, Some(2_000_000));
        let cert_ok = solver
            .certify_raw(&z010, raw, &mut ctl_ok)
            .expect("certification under default depth limit must not raise StopReason");
        let dag = match cert_ok.verdict {
            TtVerifiedVerdict::Mate(dag) => dag,
            TtVerifiedVerdict::NoMate(_) => {
                panic!("expected verified Mate under default depth limit, got NoMate")
            }
            TtVerifiedVerdict::Unknown => {
                panic!("expected verified Mate under default depth limit, got Unknown")
            }
        };
        assert!(
            !cert_ok.reprove_depth_limited && !solver.reprove_depth_limited,
            "re-proving under default depth limit must not hit depth limit"
        );
        let verified = crate::proof::verify_proof_dag_strict(
            &z010,
            &dag,
            z010.turn,
            &mut Control::unlimited(),
        )
        .expect("verification under unlimited Control must not stop");
        assert!(
            verified.is_some(),
            "extracted proof DAG under default depth limit must pass strict verification"
        );
    }

    #[test]
    fn default_max_search_depth_prevents_stack_overflow_on_2mib_thread() {
        // Release builds verify strict 2 MiB worker-thread stack safety at
        // DEFAULT_MAX_SEARCH_DEPTH (2048). Unoptimized debug builds have much
        // larger per-frame stack usage in `search_node`, so use 16 MiB there
        // while keeping the exact same depth limit and assertions.
        const THREAD_STACK_BYTES: usize = if cfg!(debug_assertions) {
            16 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        let handle = std::thread::Builder::new()
            .name("tt_depth_2mib".into())
            .stack_size(THREAD_STACK_BYTES)
            .spawn(|| {
                let mut saw_depth_limited_unknown = false;
                for sfen in [
                    "9/9/9/9/4k4/9/9/9/4R4 b - 1",
                    "4k4/9/9/9/9/9/9/9/4R3B b - 1",
                    "4k4/9/9/9/9/9/9/9/3+R+B4 b - 1",
                ] {
                    let board = Board::from_sfen(sfen).unwrap();
                    let mut solver = TtSolver::new(4);
                    assert_eq!(solver.max_search_depth(), DEFAULT_MAX_SEARCH_DEPTH);
                    solver.configure(true, true, 500_000, None, None);
                    let stats = solver
                        .solve_verified(&board, &mut Control::unlimited())
                        .expect("must not abort under unlimited Control");
                    assert!(stats.raw.max_depth <= DEFAULT_MAX_SEARCH_DEPTH);
                    if stats.raw.depth_limited {
                        assert!(matches!(stats.verdict, TtVerifiedVerdict::Unknown));
                        saw_depth_limited_unknown = true;
                    }
                }
                assert!(
                    saw_depth_limited_unknown,
                    "expected at least one position on 2 MiB thread to hit DEFAULT_MAX_SEARCH_DEPTH and degrade to Unknown"
                );
            })
            .expect("spawn 2 MiB stack thread");
        handle.join().expect("2 MiB stack thread must not overflow");
    }

    #[test]
    fn set_max_search_depth_clamps_excessive_limit_and_preserves_stack_protection() {
        let mut s = TtSolver::with_clusters_for_test(16);
        s.set_max_search_depth(128);
        assert_eq!(s.max_search_depth(), 128);
        s.set_max_search_depth(MAX_SEARCH_DEPTH_CAP + 1);
        assert_eq!(s.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
        s.set_max_search_depth(usize::MAX);
        assert_eq!(s.max_search_depth(), MAX_SEARCH_DEPTH_CAP);

        // Release builds verify strict 2 MiB worker-thread stack safety at
        // MAX_SEARCH_DEPTH_CAP (2048); unoptimized debug builds use 16 MiB
        // due to larger unoptimized `search_node` stack frames.
        const THREAD_STACK_BYTES: usize = if cfg!(debug_assertions) {
            16 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        let handle = std::thread::Builder::new()
            .name("tt_depth_clamp_2mib".into())
            .stack_size(THREAD_STACK_BYTES)
            .spawn(|| {
                let board = Board::from_sfen("4k4/9/9/9/9/9/9/9/3+R+B4 b - 1").unwrap();
                let mut solver = TtSolver::new(4);
                solver.configure(true, true, 500_000, None, None);
                solver.set_max_search_depth(usize::MAX);
                assert_eq!(solver.max_search_depth(), MAX_SEARCH_DEPTH_CAP);
                let stats = solver
                    .solve_verified(&board, &mut Control::unlimited())
                    .expect("must not abort under unlimited Control");
                assert!(stats.raw.max_depth <= MAX_SEARCH_DEPTH_CAP);
                assert!(
                    stats.raw.depth_limited,
                    "excessive limit must remain clamped and still trigger depth_limited on deep dive"
                );
                assert!(matches!(stats.verdict, TtVerifiedVerdict::Unknown));
            })
            .expect("spawn 2 MiB stack thread");
        handle.join().expect(
            "2 MiB stack thread must not overflow even after set_max_search_depth(usize::MAX)",
        );
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum HitView {
        Proven {
            win: Win,
            best_mv: Option<Move>,
            via_dom: bool,
        },
        Disproven {
            atk_cap: u32,
            def_need: u32,
            via_dom: bool,
        },
        Exact {
            pn: u32,
            dn: u32,
            best_mv: Option<Move>,
            min_dist: u16,
        },
        Miss {
            floor: u32,
        },
    }

    fn view(hit: &LookupHit) -> HitView {
        match hit {
            LookupHit::Proven {
                win,
                best_mv,
                via_dom,
            } => HitView::Proven {
                win: *win,
                best_mv: *best_mv,
                via_dom: *via_dom,
            },
            LookupHit::Disproven {
                atk_cap,
                def_need,
                via_dom,
            } => HitView::Disproven {
                atk_cap: *atk_cap,
                def_need: *def_need,
                via_dom: *via_dom,
            },
            LookupHit::Exact {
                pn,
                dn,
                best_mv,
                min_dist,
                ..
            } => HitView::Exact {
                pn: *pn,
                dn: *dn,
                best_mv: *best_mv,
                min_dist: *min_dist,
            },
            LookupHit::Miss { floor } => HitView::Miss { floor: *floor },
        }
    }

    fn full_scan_lookup(
        tt: &TtTable,
        key_lo: u64,
        key_hi: u64,
        cur_atk: u32,
        cur_def: u32,
        is_or: bool,
        use_dominance: bool,
    ) -> LookupHit {
        let mut won: Option<TtEntry> = None;
        let plies = |e: TtEntry| e.win().plies_with(cur_atk);
        let mut exact_slot: Option<TtEntry> = None;
        let mut floor = 0;
        for e in tt.slots.entries() {
            if !e.valid() || e.key_lo != key_lo || e.key_hi != key_hi || e.is_or() != is_or {
                continue;
            }
            if use_dominance {
                if e.pn == 0 && hand_geq(cur_atk, e.hand_atk) && hand_geq(e.hand_def, cur_def) {
                    if won.is_none_or(|w| plies(e) < plies(w)) {
                        won = Some(e);
                    }
                    continue;
                }
                if e.dn == 0 && hand_geq(e.hand_atk, cur_atk) && hand_geq(cur_def, e.hand_def) {
                    return LookupHit::Disproven {
                        atk_cap: e.hand_atk,
                        def_need: e.hand_def,
                        via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
                    };
                }
            }
            if e.hand_atk == cur_atk && e.hand_def == cur_def {
                exact_slot = Some(e);
            } else if use_dominance && e.pn != 0 && e.dn != 0 && hand_geq(e.hand_atk, cur_atk) {
                floor = floor.max(e.pn);
            }
        }
        if let Some(e) = won.or_else(|| exact_slot.filter(|e| e.pn == 0)) {
            return LookupHit::Proven {
                win: e.win(),
                best_mv: e.best_mv(),
                via_dom: e.hand_atk != cur_atk || e.hand_def != cur_def,
            };
        }
        if let Some(e) = exact_slot {
            if e.dn == 0 {
                return LookupHit::Disproven {
                    atk_cap: e.hand_atk,
                    def_need: e.hand_def,
                    via_dom: false,
                };
            }
            return LookupHit::Exact {
                pn: e.pn,
                dn: e.dn,
                best_mv: e.best_mv(),
                min_dist: e.min_dist(),
                amount: e.amount_val(),
            };
        }
        LookupHit::Miss { floor }
    }

    fn verify_tags(tt: &TtTable) {
        assert_eq!(tt.slots.tags.len(), tt.slots.clusters.len());
        for (ci, cluster) in tt.slots.clusters.iter().enumerate() {
            for (wi, e) in cluster.iter().map(Way::get).enumerate() {
                let want = if e.valid() {
                    cluster_tag(e.key_lo, e.key_hi, e.is_or())
                } else {
                    0
                };
                assert_eq!(
                    tt.slots.tags[ci].get(wi) & !TAG_ON,
                    want,
                    "tag mismatch at cluster {ci} way {wi}"
                );
                if e.valid() {
                    assert_ne!(want, 0, "valid entry must never have tag 0");
                }
            }
        }
    }

    fn check_lookup_matches_scan(
        tt: &TtTable,
        key_lo: u64,
        key_hi: u64,
        atk: u32,
        def: u32,
        is_or: bool,
    ) {
        for use_dominance in [false, true] {
            let got = tt.lookup_keys_inner(key_lo, key_hi, atk, def, is_or, use_dominance);
            let want = full_scan_lookup(tt, key_lo, key_hi, atk, def, is_or, use_dominance);
            assert_eq!(
                view(&got),
                view(&want),
                "lookup mismatch key=({key_lo},{key_hi}) atk={atk} def={def} is_or={is_or} dom={use_dominance}"
            );
        }
    }

    fn hand(v: [u8; 7]) -> u32 {
        pack_hand(&v)
    }

    #[test]
    fn tags_and_lookup_survive_store_overwrite_dominance_eviction_gc_and_clear() {
        let mut tt = TtTable::with_clusters(1);
        tt.use_small_tree_gc = false;
        verify_tags(&tt);

        // Empty table: empty-way tags are 0 and never match a real key.
        let zero_key = 0u64;
        assert_eq!(tt.slots.tags[0].matching(0), 0xFF);
        check_lookup_matches_scan(&tt, zero_key, 0, 0, 0, false);
        assert!(matches!(
            tt.lookup_keys_inner(zero_key, 0, 0, 0, false, true),
            LookupHit::Miss { floor: 0 }
        ));

        // Store entries, including a key whose fingerprint is zero. The tag
        // still carries TAG_VALID and must not be confused with an empty way.
        let h0 = hand([0; 7]);
        let h1 = hand([1, 0, 0, 0, 0, 0, 0]);
        let h2 = hand([0, 1, 0, 0, 0, 0, 0]);
        tt.store(zero_key, 0, false, h0, h0, 5, 7, 3, None, false);
        verify_tags(&tt);
        assert!(matches!(
            tt.lookup_keys_inner(zero_key, 0, h0, h0, false, false),
            LookupHit::Exact { pn: 5, dn: 7, .. }
        ));
        for i in 1..8u64 {
            let key_lo = i * 17 + 1;
            let key_hi = i * 31 + 2;
            tt.store(
                key_lo,
                key_hi,
                i % 2 == 0,
                hand([i as u8, 0, 0, 0, 0, 0, 0]),
                hand([0, i as u8, 0, 0, 0, 0, 0]),
                i as u32 + 1,
                i as u32 + 2,
                i as u32 + 3,
                None,
                false,
            );
            verify_tags(&tt);
        }
        assert_eq!(tt.stored_entries(), 8);

        // Overwrite an existing key/hand pair.
        tt.store(zero_key, 0, false, h0, h0, 9, 11, 4, None, false);
        verify_tags(&tt);
        assert!(matches!(
            tt.lookup_keys_inner(zero_key, 0, h0, h0, false, false),
            LookupHit::Exact { pn: 9, dn: 11, .. }
        ));

        // Dominance replacement for a proven entry: the new, wider defender
        // hand replaces the old entry in the same way.
        let dom_key = 0x1234_5678u64;
        tt.clear();
        verify_tags(&tt);
        tt.store(dom_key, 7, true, h1, h0, 0, INF, 10, None, true);
        verify_tags(&tt);
        check_lookup_matches_scan(&tt, dom_key, 7, h1, h0, true);
        tt.store(dom_key, 7, true, h0, h1, 0, INF, 11, None, true);
        verify_tags(&tt);
        check_lookup_matches_scan(&tt, dom_key, 7, h0, h1, true);
        check_lookup_matches_scan(&tt, dom_key, 7, h1, h0, true);
        check_lookup_matches_scan(&tt, dom_key, 7, h0, h0, true);

        // Dominance replacement for a disproven entry.
        tt.clear();
        verify_tags(&tt);
        tt.store(dom_key, 8, false, h0, h1, INF, 0, 12, None, true);
        verify_tags(&tt);
        check_lookup_matches_scan(&tt, dom_key, 8, h0, h1, false);
        tt.store(dom_key, 8, false, h1, h0, INF, 0, 13, None, true);
        verify_tags(&tt);
        check_lookup_matches_scan(&tt, dom_key, 8, h1, h0, false);
        check_lookup_matches_scan(&tt, dom_key, 8, h0, h1, false);
        check_lookup_matches_scan(&tt, dom_key, 8, h0, h0, false);
        assert_eq!(tt.stored_entries(), 1);
        let replaced = tt
            .slots
            .entries()
            .find(|e| e.valid())
            .expect("replaced disproven entry must exist");
        assert_eq!(replaced.hand_atk, h1);
        assert_eq!(replaced.hand_def, h0);

        // Fill a cluster and force eviction with a ninth key.
        tt.clear();
        verify_tags(&tt);
        for i in 0..8u64 {
            tt.store(
                1000 + i,
                2000 + i,
                i % 2 == 0,
                h0,
                h0,
                1,
                1,
                (i as u32 + 1) * 10,
                None,
                false,
            );
            verify_tags(&tt);
        }
        tt.store(9999, 8888, false, h0, h0, 3, 4, 100, None, false);
        verify_tags(&tt);
        assert_eq!(tt.stored_entries(), 8);
        for i in 0..8u64 {
            for atk in [h0, h1, h2] {
                for def in [h0, h1, h2] {
                    check_lookup_matches_scan(&tt, 1000 + i, 2000 + i, atk, def, i % 2 == 0);
                }
            }
        }
        check_lookup_matches_scan(&tt, 9999, 8888, h0, h0, false);

        // gc_small_trees removes small non-terminal entries and clears their
        // tags while preserving terminal entries.
        tt.clear();
        verify_tags(&tt);
        for i in 0..4u64 {
            tt.store(2000 + i, 3000 + i, false, h0, h0, 0, INF, 1, None, false);
        }
        for i in 4..8u64 {
            tt.store(2000 + i, 3000 + i, false, h0, h0, 5, 6, 1, None, false);
        }
        verify_tags(&tt);
        tt.gc_small_trees();
        verify_tags(&tt);
        assert_eq!(tt.stored_entries(), 4);
        for i in 0..8u64 {
            check_lookup_matches_scan(&tt, 2000 + i, 3000 + i, h0, h0, false);
        }

        // clear resets every entry and tag.
        tt.clear();
        verify_tags(&tt);
        assert_eq!(tt.stored_entries(), 0);
        assert!((tt.slots.tags.iter()).all(|t| t.matching(0) == 0xFF && !t.goes_on()));
        assert!(tt.slots.entries().all(|e| !e.valid()));
        for i in 0..8u64 {
            check_lookup_matches_scan(&tt, 2000 + i, 3000 + i, h0, h0, false);
        }
    }

    #[test]
    fn tags_are_matched_way_by_way() {
        let tags = Tags::default();
        let tag = |i: usize| TAG_VALID | (i as u16 + 1) * 0x0421;
        for way in 0..CLUSTER_WAYS {
            tags.put(way, tag(way % 5));
        }
        for goes_on in [true, false] {
            tags.set_goes_on(goes_on);
            assert_eq!(tags.goes_on(), goes_on);
            for i in 0..6 {
                let ways = (0..CLUSTER_WAYS).filter(|way| way % 5 == i);
                assert_eq!(tags.matching(tag(i)), ways.map(|way| 1 << way).sum());
            }
        }
        // Neighbours that differ in one bit only.
        for bit in [0, 14, 15] {
            tags.put(2, 1 << bit);
            assert_eq!(tags.matching(1 << bit), 1 << 2);
            assert_eq!(tags.matching(0), 0);
            tags.put(2, 0);
            assert_eq!(tags.matching(0), 1 << 2);
        }
    }

    #[test]
    fn a_half_written_entry_belongs_to_no_position() {
        let entry = |key: u64, n: u32| TtEntry {
            key_lo: key,
            key_hi: key * 3,
            hand_atk: n,
            hand_def: 2 * n,
            pn: 5 + n,
            dn: 9 * n,
            amount: 70 * n,
            meta: TtEntry::pack_meta(true, n as u8, None),
        };
        let words = |e: TtEntry| {
            let way = Way::default();
            way.set(e);
            way.0.map(|word| word.into_inner())
        };
        // The same position again, and another one.
        for (old, new) in [(entry(7, 1), entry(7, 2)), (entry(7, 1), entry(8, 3))] {
            let (from, to) = (words(old), words(new));
            for done in 0u32..1 << 5 {
                let mix = std::array::from_fn(|i| if done >> i & 1 == 1 { to[i] } else { from[i] });
                let e = Way(mix.map(AtomicU64::new)).get();
                let key = (e.key_lo, e.key_hi);
                let whole = mix == from || mix == to;
                assert_eq!(
                    key == (old.key_lo, old.key_hi) || key == (new.key_lo, new.key_hi),
                    whole,
                    "{done:05b}"
                );
            }
        }
    }

    #[test]
    fn a_board_keeps_its_hands_beyond_one_cluster() {
        let mut tt = TtTable::with_clusters(REGION);
        tt.use_small_tree_gc = false;
        let most = (CLUSTER_WAYS * MOST_CLUSTERS) as u8;
        let hand_of = |i: u8| hand([i % 16, i / 16, 0, 0, 0, 0, 0]);
        // The last cluster of the region goes on to its first one.
        let key = u64::from(u32::MAX);
        for n in 0..most {
            tt.store(key, 1, true, hand_of(n), 0, 5, 6, 100, None, false);
            verify_tags(&tt);
            for i in 0..=n {
                check_lookup_matches_scan(&tt, key, 1, hand_of(i), 0, true);
            }
        }
        assert_eq!(tt.stored_entries(), usize::from(most));
        assert_eq!(tt.replacements(), 0);
        let kept = |tt: &TtTable| {
            (0..=most)
                .filter(|&i| {
                    let hit = tt.lookup_keys(key, 1, hand_of(i), 0, true, false);
                    matches!(hit, LookupHit::Exact { .. })
                })
                .count()
        };
        assert_eq!(kept(&tt), usize::from(most));
        // One more takes the place of another.
        tt.store(key, 1, true, hand_of(most), 0, 5, 6, 200, None, false);
        assert_eq!((kept(&tt), tt.replacements()), (usize::from(most), 1));

        // A sweep leaves the rest within reach, and no run longer than it
        // has to be.
        for i in (0..most).step_by(2) {
            tt.store(key + 1, 9, true, hand_of(i), 0, 5, 6, 1, None, false);
        }
        tt.gc_small_trees();
        verify_tags(&tt);
        assert_eq!(kept(&tt), usize::from(most));
        let runs = |tt: &TtTable| tt.slots.tags.iter().filter(|t| t.goes_on()).count();
        assert_eq!(runs(&tt), MOST_CLUSTERS - 1);
        for cluster in &tt.slots.clusters {
            cluster.iter().for_each(|way| way.set(TtEntry::default()));
        }
        tt.slots.shorten_runs();
        assert_eq!(runs(&tt), 0);
    }
}
