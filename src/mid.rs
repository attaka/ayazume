//! MidV1: the longest non-block defence sets the allowance for a
//! checking recapture. The block and capture are still played on the board.
//! MidV2 also hands the captured piece back to the defender first, so a
//! block is futile only if the attacker mates in time without that gain.
//! MidV3 also lets blocks set the allowance: the shortest block that outlasts
//! it without being futile raises it, and the others are judged again.
//! A block is also futile if the attacker, after taking it, can force the
//! position just before the block or an earlier one of a line given in
//! advance, as in a horse saw. It has only cost the defender a piece. Both
//! sides must get there by moving pieces to empty squares.
//! Positions met during the search do not count, so that a bound does not
//! depend on the path on which it was found.
use super::*;

/// Plies after the capture within which that position must recur.
const RETURN: u16 = 4;

fn quiet(b: &Board, m: Move) -> bool {
    m.from.is_some() && b.squares[m.to as usize].is_none()
}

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
        let node = self.path.len() - 1;
        self.path.push(after.clone());
        let result = (|| {
            for mv in self.recaps(after, block) {
                let mut child = after.apply(mv);
                if self.policy != Profile::MidV1 {
                    self.give_back(after, mv, &mut child);
                }
                if self.policy == Profile::MidV3
                    && self.returns(&child, node, limit, limit.min(RETURN))?
                {
                    return Ok(Some(mv));
                }
                // Elsewhere a position already on the path counts as a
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

    // The positions that make a block at path[node] futile when they recur.
    fn origins(&self, node: usize) -> impl Iterator<Item = &Board> {
        self.path[..self.given.min(node)]
            .iter()
            .chain(std::iter::once(&self.path[node]))
    }

    // With the defender to move, can the attacker force one of the origins
    // within left plies, or a mate within limit against some of the replies?
    fn returns(&mut self, b: &Board, node: usize, limit: u16, left: u16) -> Step<bool> {
        if !self.near(b, node, left) {
            return Ok(false);
        }
        self.tick()?;
        if self.origins(node).any(|a| a == b) {
            return Ok(true);
        }
        // Positions before the block may recur on the way: the attacker now
        // holds one more piece.
        if left < 2 || self.path[node..].contains(b) {
            return Ok(false);
        }
        self.path.push(b.clone());
        let (mut moves, blocks) = self.defenses(b);
        let first_block = moves.len();
        moves.extend(blocks);
        let mut rest = vec![];
        let mut any = false;
        for (i, m) in moves.into_iter().enumerate() {
            let next = b.apply(m);
            let mut found = false;
            if quiet(b, m) && !self.path[node..].contains(&next) {
                self.path.push(next.clone());
                for c in self.checks(&next) {
                    if quiet(&next, c) && self.returns(&next.apply(c), node, limit - 2, left - 2)? {
                        found = true;
                        break;
                    }
                }
                self.path.pop();
            }
            any |= found;
            if !found {
                rest.push((next, m, i >= first_block));
            }
        }
        // Without any return this is a plain mate, which the caller tests.
        let mut result = any;
        for (next, m, block) in rest {
            // Another block on the way back may be futile as well.
            result = result
                && (self.win(&next, limit - 1)?
                    || block && self.capture(&next, m, limit - 2)?.is_some());
        }
        self.path.pop();
        Ok(result)
    }

    // Quiet moves keep both hands, and each puts at most one piece in place.
    fn near(&self, b: &Board, node: usize, left: u16) -> bool {
        self.origins(node).any(|a| {
            let mut off = [0; 2];
            a.turn == b.turn
                && a.hand_black == b.hand_black
                && a.hand_white == b.hand_white
                && a.squares.iter().zip(&b.squares).all(|(x, y)| match x {
                    Some(p) if x != y => {
                        let side = &mut off[usize::from(p.color == self.attacker)];
                        *side += 1;
                        *side <= left / 2
                    }
                    _ => true,
                })
        })
    }

    fn give_back(&self, after: &Board, capture: Move, child: &mut Board) {
        let kind = after.squares[capture.to as usize]
            .and_then(|p| p.kind.as_hand_kind())
            .expect("a recapture takes the blocking piece") as usize;
        child.hand_mut(self.attacker)[kind] -= 1;
        child.hand_mut(self.attacker.opp())[kind] += 1;
        child.hash = child.compute_hash();
    }

    /// The allowance for blocks at b, which is already on path.
    /// None means that some non-block defence outlasts h. Under MidV3 a
    /// block that is still open at the result has no length within h.
    pub(super) fn allowance(
        &mut self,
        b: &Board,
        real: &[Move],
        blocks: &[Move],
        h: u16,
    ) -> Step<Option<u16>> {
        let mut d = if real.is_empty() {
            0
        } else {
            match self.baseline(b, real, h)? {
                Some(d) => d,
                None => return Ok(None),
            }
        };
        if self.policy != Profile::MidV3 {
            return Ok(Some(d));
        }
        let mut open = blocks.to_vec();
        loop {
            let mut rest = vec![];
            for m in open {
                let child = b.apply(m);
                if !(d > 0 && self.win(&child, d - 1)?) && self.capture(&child, m, d)?.is_none() {
                    rest.push(m);
                }
            }
            open = rest;
            let mut next = None;
            'w: for w in (d + 2..=h).step_by(2) {
                for &m in &open {
                    if self.win(&b.apply(m), w - 1)? {
                        next = Some(w);
                        break 'w;
                    }
                }
            }
            match next {
                Some(w) => d = w,
                None => return Ok(Some(d)),
            }
        }
    }

    // Same rule as allowance(), as a bounded test that stops at the first
    // block that cannot be futile. Real defences are already covered by h.
    fn mid_win_v3(&mut self, b: &Board, real: &[Move], blocks: &[Move], h: u16) -> Step<bool> {
        let mut state = None;
        for &m in blocks {
            if self.win(&b.apply(m), h - 1)? {
                continue;
            }
            if !self.futile_v3(b, real, blocks, m, h, &mut state)? {
                self.remember(b, m);
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Is block m, which outlasts h, futile at an allowance of at most h?
    // The state is shared between the blocks of one node: the allowance so
    // far and the last length searched for a raise.
    fn futile_v3(
        &mut self,
        b: &Board,
        real: &[Move],
        blocks: &[Move],
        m: Move,
        h: u16,
        state: &mut Option<(u16, u16)>,
    ) -> Step<bool> {
        let child = b.apply(m);
        let (mut d, mut w) = match *state {
            Some(s) => s,
            None => {
                let d = if real.is_empty() {
                    0
                } else if h == 2 {
                    2
                } else {
                    self.baseline(b, real, h)?
                        .expect("real defences already covered")
                };
                (d, d)
            }
        };
        let mut futile = self.capture(&child, m, d)?.is_some();
        while !futile && w < h {
            w += 2;
            // The allowance never exceeds h, so the block must at least
            // be futile there before the costliest length is searched.
            if w == h && self.capture(&child, m, h)?.is_none() {
                break;
            }
            if self.raises(b, blocks, d, w)? {
                d = w;
                futile = w == h || self.capture(&child, m, d)?.is_some();
            }
        }
        *state = Some((d, w));
        Ok(futile)
    }

    /// Is block m, which outlasts h, skipped by the profile at node b?
    pub(super) fn skips(
        &mut self,
        b: &Board,
        real: &[Move],
        blocks: &[Move],
        m: Move,
        h: u16,
    ) -> Step<bool> {
        if self.policy == Profile::MidV3 {
            for &r in real {
                if !self.win(&b.apply(r), h - 1)? {
                    return Ok(false);
                }
            }
            return self.futile_v3(b, real, blocks, m, h, &mut None);
        }
        match self.baseline(b, real, h)? {
            Some(d) => Ok(self.capture(&b.apply(m), m, d)?.is_some()),
            None => Ok(false),
        }
    }

    // Does a block that is not futile at d last until w?
    // Shorter lengths above d have already been searched.
    fn raises(&mut self, b: &Board, blocks: &[Move], d: u16, w: u16) -> Step<bool> {
        for &m in blocks {
            let child = b.apply(m);
            if self.win(&child, w - 1)?
                && !(d > 0 && self.win(&child, d - 1)?)
                && self.capture(&child, m, d)?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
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
        if self.policy == Profile::MidV3 {
            return self.mid_win_v3(b, real, blocks, h);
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

/// Test each legal block against the same allowance.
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

/// [`classify`] under any mid-block profile.
pub fn classify_profile(
    root: &Board,
    prefix: &str,
    max: u16,
    budget: u64,
    generator: Generator,
    policy: Profile,
) -> Result<Report, String> {
    if !policy.is_mid() {
        return Err("expected a mid profile".into());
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
    search.given = search.path.len();
    let allowance = search
        .allowance(&board, &real, &blocks, max - moves.len() as u16)
        .ok()
        .flatten();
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
