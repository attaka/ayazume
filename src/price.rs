//! History-sensitive pricing of interposition/capture pairs.
//! Every recursive round pays at least one unit. No board-only cache.
use super::{Board, Generator, Move, Profile, Search, Step};

#[derive(Debug, PartialEq, Eq)]
pub struct Bounds {
    pub lower: u16,
    pub upper: Option<u16>,
    pub visits: u64,
}

impl Search {
    // Is the strict value at most h with these ancestors?
    fn with_parent(&mut self, p: &Board, q: &Board, h: u16) -> Step<bool> {
        self.path.push(p.clone());
        let r = self.win(q, h);
        self.path.pop();
        r
    }

    // p is an AND node already on path. Changing only (p,a,c) cannot
    // affect any descendant's value: a second visit to p loses.
    fn preserves(&mut self, p: &Board, a: Move, c: Move, probe: u16) -> Step<Option<bool>> {
        let q = p.apply(a);
        let r = q.apply(c);
        if self.path.contains(&q) || self.path.contains(&r) {
            return Ok(Some(false));
        }
        let mut exact = None;
        for depth in (2..=probe).step_by(2) {
            if self.win_here(p, depth)? {
                exact = Some(depth);
                break;
            }
        }
        let Some(d) = exact else { return Ok(None) };
        if !self.with_parent(&q, &r, probe)? {
            return Ok(None);
        }
        if !self.with_parent(&q, &r, d - 2)? {
            return Ok(Some(true));
        }
        let (real, blocks) = self.defenses(p);
        for m in real.into_iter().chain(blocks).filter(|&m| m != a) {
            // Child is OR and has odd distance. It must need d-1 plies
            // if it cannot mate within d-2.
            if !self.win(&p.apply(m), d - 2)? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    // optimistic counts unresolved captures as free; pessimistic pays.
    fn priced(&mut self, p: &Board, b: u16, optimistic: bool, probe: u16) -> Step<bool> {
        self.tick()?;
        if self.path.contains(p) {
            return Ok(false);
        }
        self.path.push(p.clone());
        let answer = self.priced_here(p, b, optimistic, probe);
        self.path.pop();
        answer
    }
    fn priced_here(&mut self, p: &Board, b: u16, optimistic: bool, probe: u16) -> Step<bool> {
        if p.turn == self.attacker {
            if b == 0 {
                return Ok(false);
            }
            for m in self.checks(p) {
                if self.priced(&p.apply(m), b - 1, optimistic, probe)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let (real, blocks) = self.defenses(p);
        if b == 0 {
            return Ok(real.is_empty() && blocks.is_empty());
        }
        for m in real {
            if !self.priced(&p.apply(m), b - 1, optimistic, probe)? {
                return Ok(false);
            }
        }
        for a in blocks {
            let q = p.apply(a);
            // A full-price reply needs no classification.
            if self.priced(&q, b - 1, optimistic, probe)? {
                continue;
            }
            if self.path.contains(&q) {
                return Ok(false);
            }
            let mut covered = false;
            for c in self
                .checks(&q)
                .into_iter()
                .filter(|c| c.to == a.to && c.from.is_some())
            {
                self.path.push(q.clone());
                let works = self.priced(&q.apply(c), b - 1, optimistic, probe);
                self.path.pop();
                if works? && self.preserves(p, a, c, probe)?.unwrap_or(optimistic) {
                    covered = true;
                    break;
                }
            }
            if !covered {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub fn bounds(root: &Board, cap: u16, nodes: u64) -> Bounds {
    let mut search = Search::new(root, Profile::Strict, Generator::Staged, nodes);
    let mut lower = 1;
    let mut upper = None;
    let probe = cap.min(127) * 2;
    for b in 1..=cap.min(127) {
        match search.priced(root, b, true, probe) {
            Ok(false) => {
                lower = b + 1;
                continue;
            }
            Err(_) => break,
            Ok(true) => {}
        }
        match search.priced(root, b, false, probe) {
            Ok(true) => {
                upper = Some(b);
                break;
            }
            Ok(false) => {}
            Err(_) => break,
        }
    }
    Bounds {
        lower,
        upper,
        visits: search.visits,
    }
}
