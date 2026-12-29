//! MidV1: the longest non-block defence sets the allowance for a
//! checking recapture. The block and capture are still played on the board.
//! MidV2 also hands the captured piece back to the defender first, so a
//! block is futile only if the attacker mates in time without that gain.
use super::*;

impl Search {
    // Board b is the current defender node and is already on path.
    // None means that some non-block defence outlasts the horizon.
    pub(super) fn baseline(&mut self, b: &Board, real: &[Move], h: u16) -> Step<Option<u16>> {
        debug_assert!(!real.is_empty());
        let mut depth = 2;
        for &mv in real {
            let child = b.apply(mv);
            while depth <= h && !self.win(&child, depth - 1)? {
                depth += 2;
            }
            if depth > h {
                return Ok(None);
            }
        }
        Ok(Some(depth))
    }

    pub(super) fn capture(&mut self, after: &Board, block: Move, limit: u16) -> Step<Option<Move>> {
        self.tick()?;
        if self.repeated(after) {
            return Ok(None);
        }
        self.path.push(after.clone());
        let result = (|| {
            for mv in self.recaps(after, block) {
                let mut child = after.apply(mv);
                if self.policy == Profile::MidV2 {
                    self.give_back(after, mv, &mut child);
                }
                // A returned position already on the path counts as a
                // repetition, so the block is conservatively kept.
                if self.win(&child, limit)? {
                    return Ok(Some(mv));
                }
            }
            Ok(None)
        })();
        self.path.pop();
        result
    }

    fn give_back(&self, after: &Board, capture: Move, child: &mut Board) {
        let kind = after.squares[capture.to as usize]
            .and_then(|p| p.kind.as_hand_kind())
            .expect("a recapture takes the blocking piece") as usize;
        child.hand_mut(self.attacker)[kind] -= 1;
        child.hand_mut(self.attacker.opp())[kind] += 1;
        child.hash = child.compute_hash();
    }

    pub(super) fn mid_win(
        &mut self,
        b: &Board,
        real: &[Move],
        blocks: &[Move],
        h: u16,
    ) -> Step<bool> {
        for &m in real {
            if !self.win(&b.apply(m), h - 1)? {
                self.remember(b, m);
                return Ok(false);
            }
        }
        let mut allowance = None;
        for &m in blocks {
            let child = b.apply(m);
            if self.win(&child, h - 1)? {
                continue;
            }
            let limit = match allowance {
                Some(d) => d,
                None => {
                    let d = if h == 2 {
                        2
                    } else {
                        self.baseline(b, real, h)?
                            .expect("real defences already covered")
                    };
                    allowance = Some(d);
                    d
                }
            };
            if self.capture(&child, m, limit)?.is_none() {
                self.remember(b, m);
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Within,
    Collapsed(Move),
    Extends,
    Unknown,
}

#[derive(Debug)]
pub struct Report {
    pub non_blocks: Vec<Move>,
    pub allowance: Option<u16>,
    pub blocks: Vec<(Move, Verdict)>,
    pub visits: u64,
}

/// Test each legal block against the same longest non-block defence.
/// A failure at this allowance is not a proof of escape at a larger depth.
pub fn classify(
    root: &Board,
    prefix: &str,
    max: u16,
    budget: u64,
    generator: Generator,
) -> Result<Report, String> {
    classify_profile(root, prefix, max, budget, generator, Profile::MidV1)
}

/// [`classify`] under either mid-block profile.
pub fn classify_profile(
    root: &Board,
    prefix: &str,
    max: u16,
    budget: u64,
    generator: Generator,
    policy: Profile,
) -> Result<Report, String> {
    if !policy.is_mid() {
        return Err("expected MidV1 or MidV2".into());
    }
    if !(1..=127).contains(&max) {
        return Err("max must be in 1..=127".into());
    }
    let mut search = Search::new(root, policy, generator, budget).with_cache(true);
    let (board, moves) = search.play_prefix(root, prefix, max)?;
    if board.turn == root.turn {
        return Err("expected a prefix ending in check".into());
    }
    let (mut real, mut blocks) = search.defenses(&board);
    real.sort_by_cached_key(Move::to_usi);
    blocks.sort_by_cached_key(Move::to_usi);
    search.path.push(board.clone());
    let allowance = if real.is_empty() {
        Some(0)
    } else {
        search
            .baseline(&board, &real, max - moves.len() as u16)
            .ok()
            .flatten()
    };
    // On interruption a recursive caller may still have children on path.
    // No subsequent branch may rely on that state.
    let mut rows = vec![];
    for m in blocks {
        let verdict = if let Some(d) = allowance.filter(|_| search.visits < budget) {
            let after = board.apply(m);
            let mut test = || -> Step<Verdict> {
                if d > 0 && search.win(&after, d - 1)? {
                    return Ok(Verdict::Within);
                }
                Ok(match search.capture(&after, m, d)? {
                    Some(c) => Verdict::Collapsed(c),
                    None => Verdict::Extends,
                })
            };

            test().unwrap_or(Verdict::Unknown)
        } else {
            Verdict::Unknown
        };
        rows.push((m, verdict));
    }
    Ok(Report {
        non_blocks: real,
        allowance,
        blocks: rows,
        visits: search.visits,
    })
}

impl Search {
    // At zero remaining plies every pair must transfer one defender
    // piece to the attacker. Previous boards with higher inventory can
    // therefore invalidate a proof. At equal inventory only the very first
    // interposition can repeat an ancestor; it leaves attacker occupancy intact.
    pub(super) fn can_share_tail(&self, b: &Board) -> bool {
        let a = self.attacker;
        if b.king_sq(a).is_some() {
            return false;
        }
        let stock = |p: &Board| {
            p.occ(a).count_ones() + p.hand(a).iter().map(|&x| u32::from(x)).sum::<u32>()
        };
        let n = stock(b);
        self.path
            .iter()
            .all(|p| stock(p) < n || (stock(p) == n && (p.turn != a || p.occ(a) != b.occ(a))))
    }

    // A sufficient certificate for ALL defender hands on this geometry.
    // Having at least one unrestricted drop ensures every block square
    // is tested. With no attacking king, after a checking capture on that
    // square the dropped kind affects only hands. Board moves are tested
    // separately. Never store a negative or interrupted result.
    pub(super) fn universal_tail(&mut self, b: &Board) -> Step<bool> {
        use rust_tsume::piece::HandKind;
        if self.tails.contains(&b.squares) {
            return Ok(true);
        }
        if ![
            HandKind::Gold,
            HandKind::Silver,
            HandKind::Bishop,
            HandKind::Rook,
        ]
        .iter()
        .any(|&k| b.hand(b.turn)[k as usize] > 0)
        {
            return Ok(false);
        }
        // A failed universal proof only disables this optional shortcut.
        // The caller still searches the concrete hands and full legal replies.
        if self.attempted_tails.len() >= 8192 || !self.attempted_tails.insert(b.squares) {
            return Ok(false);
        }
        let (real, blocks) = self.defenses(b);
        if !real.is_empty() {
            return Ok(false);
        }
        let mut drops = 0u128;
        for block in blocks {
            if block.from.is_none() {
                let bit = 1u128 << block.to;
                if drops & bit != 0 {
                    continue;
                }
                drops |= bit;
            }
            self.tick()?;
            let after = b.apply(block);
            let mut proved = false;
            for mv in self.recaps(&after, block) {
                self.tick()?;
                if self.universal_tail(&after.apply(mv))? {
                    proved = true;
                    break;
                }
            }
            if !proved {
                return Ok(false);
            }
        }
        if self.tails.len() < 8192 {
            self.tails.insert(b.squares);
        }
        Ok(true)
    }

    fn recaps(&self, after: &Board, block: Move) -> Vec<Move> {
        if self.generator == Generator::Replay {
            self.checks(after)
                .into_iter()
                .filter(|m| m.to == block.to && m.from.is_some())
                .collect()
        } else {
            rust_tsume::movegen::captures_on(after, block.to)
                .into_iter()
                .filter(|&m| in_check(&after.apply(m), self.attacker.opp()))
                .collect()
        }
    }
}
