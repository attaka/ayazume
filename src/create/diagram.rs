//! A diagram under construction. The defender holds every piece that is
//! neither on the board nor in the attacker's hand.
use super::dice::Dice;
use rust_tsume::{
    board::{file_of, make_sq, rank_of, Board, DefenderHandMode, STANDARD_PIECE_TOTALS},
    piece::{Color, Piece, PieceKind},
};

/// Kinds by number. The first seven can be held in hand, in that order.
pub const KINDS: [PieceKind; 14] = [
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
/// Added to the number of a piece that is the defender's.
pub const THEIRS: u8 = 16;
pub const KING: u8 = code(7, true);

/// How a square holds a piece of the kind with this number. 0 is empty.
pub const fn code(kind: usize, theirs: bool) -> u8 {
    kind as u8 + 1 + if theirs { THEIRS } else { 0 }
}
pub fn kind(code: u8) -> usize {
    (code & 15) as usize - 1
}
pub fn theirs(code: u8) -> bool {
    code >= THEIRS
}
/// The kind a piece counts as in hand, 7 for a king.
pub fn base(code: u8) -> usize {
    match kind(code) {
        k @ 0..=7 => k,
        k @ 8..=11 => k - 8,
        k => k - 7,
    }
}
pub fn promoted(kind: usize) -> Option<usize> {
    match kind {
        0..=3 => Some(kind + 8),
        5 | 6 => Some(kind + 7),
        _ => None,
    }
}
/// The piece would never move again from this square.
pub fn stuck(code: u8, square: usize) -> bool {
    let ahead = if theirs(code) {
        8 - square / 9
    } else {
        square / 9
    };
    match kind(code) {
        0 | 1 => ahead == 0,
        2 => ahead < 2,
        _ => false,
    }
}
/// Files or ranks between two squares, whichever is more.
pub fn distance(a: usize, b: usize) -> usize {
    (a % 9).abs_diff(b % 9).max((a / 9).abs_diff(b / 9))
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Diagram {
    pub squares: [u8; 81],
    pub hand: [u8; 7],
}

impl Diagram {
    pub fn empty() -> Self {
        Self {
            squares: [0; 81],
            hand: [0; 7],
        }
    }

    /// The position of a board with the attacker (Black) to move.
    pub fn of(b: &Board) -> Self {
        let mut d = Self::empty();
        for (to, piece) in d.squares.iter_mut().zip(&b.squares) {
            if let Some(p) = piece {
                *to = code(p.kind.index(), p.color == Color::White);
            }
        }
        d.hand = b.hand_black;
        d
    }

    pub fn parse(sfen: &str) -> Result<Self, String> {
        Ok(Self::of(&crate::parse(sfen, false)?))
    }

    pub fn sfen(&self) -> String {
        use std::fmt::Write;
        let mut s = String::with_capacity(64);
        for (i, rank) in self.squares.chunks(9).enumerate() {
            if i > 0 {
                s.push('/');
            }
            let mut empty = 0;
            for &c in rank.iter().chain(&[u8::MAX]) {
                if c == 0 {
                    empty += 1;
                    continue;
                }
                if empty > 0 {
                    let _ = write!(s, "{empty}");
                    empty = 0;
                }
                if c == u8::MAX {
                    break;
                }
                let k = KINDS[kind(c)];
                if k.is_promoted() {
                    s.push('+');
                }
                let name = k.sfen_char();
                s.push(if theirs(c) {
                    name.to_ascii_lowercase()
                } else {
                    name
                });
            }
        }
        s.push_str(" b ");
        let held = s.len();
        for k in (0..7).rev() {
            match self.hand[k] {
                0 => continue,
                1 => {}
                n => {
                    let _ = write!(s, "{n}");
                }
            }
            s.push(KINDS[k].sfen_char());
        }
        if s.len() == held {
            s.push('-');
        }
        s.push_str(" 1");
        s
    }

    /// The position, if it is a proper start for a problem.
    pub fn board(&self) -> Option<Board> {
        if !self.in_stock() {
            return None;
        }
        let mode = DefenderHandMode::ComplementIfOmitted;
        Board::from_sfen_init(&self.sfen(), Color::Black, mode).ok()
    }

    /// The pieces as they stand, whether or not the rules allow it.
    pub fn raw(&self) -> Option<Board> {
        Board::from_sfen_unchecked(&self.sfen()).ok()
    }

    pub fn king(&self) -> Option<usize> {
        self.squares.iter().position(|&c| c == KING)
    }

    /// Pieces on the board, kings included.
    pub fn pieces(&self) -> usize {
        self.squares.iter().filter(|&&c| c != 0).count()
    }

    /// Pieces of every kind on the board and in the attacker's hand.
    pub fn used(&self) -> [u8; 7] {
        let mut n = self.hand;
        for &c in self.squares.iter().filter(|&&c| c != 0) {
            if let Some(n) = n.get_mut(base(c)) {
                *n += 1;
            }
        }
        n
    }

    fn in_stock(&self) -> bool {
        self.used()
            .iter()
            .zip(STANDARD_PIECE_TOTALS)
            .all(|(&n, all)| n <= all)
    }

    /// The whole diagram moved by files and ranks, if it stays on the board.
    pub fn shifted(&self, files: i32, ranks: i32) -> Option<Self> {
        let mut d = Self::empty();
        d.hand = self.hand;
        for (s, &c) in self.squares.iter().enumerate().filter(|x| *x.1 != 0) {
            let to = make_sq(file_of(s as u8) + files, rank_of(s as u8) + ranks)?;
            d.squares[to as usize] = c;
        }
        Some(d)
    }

    pub fn mirrored(&self) -> Self {
        let mut d = self.clone();
        for rank in d.squares.chunks_mut(9) {
            rank.reverse();
        }
        d
    }

    /// The same for all diagrams that differ by a shift or a reflection.
    pub fn shape(&self) -> Self {
        let corner = |d: &Self| {
            let at = || (0..81i32).filter(|&s| d.squares[s as usize] != 0);
            let file = at().map(|s| s % 9).min().unwrap_or(0);
            let rank = at().map(|s| s / 9).min().unwrap_or(0);
            d.shifted(-file, -rank).unwrap_or_else(|| d.clone())
        };
        corner(self).min(corner(&self.mirrored()))
    }

    /// Everything one change away: a piece taken off, moved, put in hand,
    /// replaced or added within `reach` of the king, the king moved by a
    /// square, the hand changed by a piece, or the whole diagram shifted.
    pub fn changes(&self, reach: usize) -> Vec<Self> {
        let Some(king) = self.king() else {
            return vec![];
        };
        let near = |s: usize| distance(s, king) <= reach;
        let mut out = vec![];
        let mut with = |f: &dyn Fn(&mut Self)| {
            let mut d = self.clone();
            f(&mut d);
            out.push(d);
        };
        for s in 0..81 {
            let c = self.squares[s];
            let free = |d: usize| self.squares[d] == 0 && !stuck(c, d);
            if c == KING {
                for to in (0..81).filter(|&to| distance(s, to) == 1 && free(to)) {
                    with(&|d| d.squares.swap(s, to));
                }
                continue;
            }
            if c != 0 {
                with(&|d| d.squares[s] = 0);
                if kind(c) < 7 {
                    with(&|d| {
                        d.squares[s] = 0;
                        d.hand[kind(c)] += 1;
                    });
                }
                for to in (0..81).filter(|&to| near(to) && free(to)) {
                    with(&|d| d.squares.swap(s, to));
                }
            }
            if c == 0 && !near(s) {
                continue;
            }
            for new in (0..28).map(|i| code(i % 14, i >= 14)) {
                if kind(new) != 7 && new != c && !stuck(new, s) {
                    with(&|d| d.squares[s] = new);
                }
            }
        }
        for k in 0..7 {
            with(&|d| d.hand[k] += 1);
            if self.hand[k] == 0 {
                continue;
            }
            with(&|d| d.hand[k] -= 1);
            for other in (0..7).filter(|&other| other != k) {
                with(&|d| {
                    d.hand[k] -= 1;
                    d.hand[other] += 1;
                });
            }
        }
        for (files, ranks) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            out.extend(self.shifted(files, ranks));
        }
        out
    }

    /// A square within `reach` of another one.
    pub fn near(square: usize, reach: usize, dice: &mut Dice) -> usize {
        loop {
            let file = square % 9 + dice.below(2 * reach + 1);
            let rank = square / 9 + dice.below(2 * reach + 1);
            if (reach..9 + reach).contains(&file) && (reach..9 + reach).contains(&rank) {
                return (rank - reach) * 9 + file - reach;
            }
        }
    }

    /// Throw in up to so many pieces of each side around the king.
    pub fn scatter(
        &mut self,
        king: usize,
        kinds: &[usize],
        ours: usize,
        guards: usize,
        dice: &mut Dice,
    ) {
        const GUARDS: [usize; 16] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 6, 0, 2];
        for i in 0..ours + guards {
            let guard = i >= ours;
            let to = Self::near(king, if guard { 2 } else { 3 }, dice);
            let kinds = if guard { &GUARDS } else { kinds };
            let c = code(kinds[dice.below(kinds.len())], guard);
            if self.squares[to] == 0 && !stuck(c, to) {
                self.squares[to] = c;
            }
        }
    }

    /// A few pieces thrown around a king near the top right corner.
    pub fn random(dice: &mut Dice) -> Self {
        // Twice or more where a kind is to come up more often.
        const OURS: [usize; 20] = [
            6, 6, 13, 5, 5, 12, 3, 3, 3, 2, 2, 4, 0, 0, 0, 1, 8, 8, 13, 12,
        ];
        const HAND: [usize; 12] = [6, 5, 4, 4, 4, 3, 3, 3, 2, 2, 1, 0];
        let mut d = Self::empty();
        let (file, rank) = (5 + dice.below(4), dice.below(4));
        let king = rank * 9 + file;
        d.squares[king] = KING;
        let (ours, guards) = (1 + dice.below(4), 1 + dice.below(5));
        d.scatter(king, &OURS, ours, guards, dice);
        for _ in 0..dice.below(4) {
            d.hand[HAND[dice.below(HAND.len())]] += 1;
        }
        // Now and then what good themes need and chance seldom brings
        // together: a pawn in hand with a piece that may decline to promote,
        // or a check from afar.
        let (kinds, squares, away): (&[usize], usize, usize) = match dice.below(6) {
            0 => {
                d.hand[0] = 1;
                (&[5, 5, 5, 6, 6, 6, 3, 2], 45, 0)
            }
            1 => (&[1, 1, 5, 6, 12, 13], 72, 3),
            _ => return d,
        };
        let c = code(kinds[dice.below(kinds.len())], false);
        for _ in 0..12 {
            let to = dice.below(squares);
            if d.squares[to] == 0 && !stuck(c, to) && distance(to, king) >= away {
                d.squares[to] = c;
                break;
            }
        }
        d
    }
}

/// The piece a square code stands for.
pub fn piece(code: u8) -> Piece {
    Piece {
        kind: KINDS[kind(code)],
        color: if theirs(code) {
            Color::White
        } else {
            Color::Black
        },
    }
}
