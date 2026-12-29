//! History-free bounds: the longest refuted and shortest proven horizon of
//! each exact position. Interrupted searches store nothing.
use super::*;

type Key = [u8; 96];
const CAPACITY: usize = 1 << 21;

#[derive(Default)]
pub(super) struct Memo {
    bounds: HashMap<Key, (Option<u16>, Option<u16>)>,
    // Zero-cost captures being tested, with their horizon.
    open: Vec<(Board, u16)>,
    // Number of tests answered by the repetition rule.
    cuts: u64,
}

fn key(b: &Board) -> Key {
    let mut k = [0; 96];
    for (x, p) in k.iter_mut().zip(&b.squares) {
        *x = p.map_or(0, |p| {
            1 + 2 * p.kind.index() as u8 + u8::from(p.color == Color::White)
        });
    }
    k[81..88].copy_from_slice(&b.hand_black);
    k[88..95].copy_from_slice(&b.hand_white);
    k[95] = u8::from(b.turn == Color::White);
    k
}

impl Search {
    pub(super) fn win_memo(&mut self, b: &Board, h: u16) -> Step<bool> {
        let key = key(b);
        let memo = self.memo.as_ref().expect("memo enabled");
        if let Some(&(refuted, proven)) = memo.bounds.get(&key) {
            if proven.is_some_and(|p| h >= p) {
                return Ok(true);
            }
            if refuted.is_some_and(|r| h <= r) {
                return Ok(false);
            }
        }
        let cuts = memo.cuts;
        self.path.push(b.clone());
        let result = self.win_here(b, h);
        self.path.pop();
        let won = result?;
        let memo = self.memo.as_mut().expect("memo enabled");
        // A result that relied on the repetition rule belongs to this path.
        if memo.cuts == cuts && (memo.bounds.len() < CAPACITY || memo.bounds.contains_key(&key)) {
            let (refuted, proven) = memo.bounds.entry(key).or_default();
            if won {
                *proven = Some(proven.map_or(h, |p| p.min(h)));
            } else {
                *refuted = Some(refuted.map_or(h, |r| r.max(h)));
            }
        }
        Ok(won)
    }

    /// A skipped pair keeps the horizon, and MidV2 also restores the hands,
    /// so skipped pairs alone can loop. Treat a loop as a failed capture.
    pub(super) fn win_after_capture(&mut self, b: &Board, h: u16) -> Step<bool> {
        let Some(memo) = self.memo.as_mut() else {
            return self.win(b, h);
        };
        if memo.open.iter().any(|(p, n)| *n == h && p == b) {
            memo.cuts += 1;
            return Ok(false);
        }
        memo.open.push((b.clone(), h));
        let result = self.win(b, h);
        self.memo.as_mut().expect("memo enabled").open.pop();
        result
    }
}
