//! The price of a mate, checked against a slow independent calculation.
use ayazume::{parse, price};
use rust_tsume::{
    board::{Board, Move},
    movegen::{in_check, legal_moves},
    piece::Color,
};
use std::collections::{HashMap, HashSet};

const INF: u32 = 1_000_000;
const MAX_H: u16 = 15;

type PosKey = (u64, u64);
type PathKey = Vec<PosKey>;
type WinKey = (PosKey, u16, PathKey);
type PriceKey = (PosKey, u16, PathKey, Vec<String>);

struct Calc {
    attacker: Color,
    legal: HashMap<PosKey, Vec<Move>>,
    checks: HashMap<PosKey, Vec<Move>>,
    // Also remembers whether the result leaned on a repetition above the node.
    strict: HashMap<WinKey, (bool, bool)>,
    // Failures that no history can change: extra ancestors only hurt the attacker.
    strict_false: HashSet<(PosKey, u16)>,
    // Lowest path index a repetition has hit in the subtree being searched.
    touched: usize,
    price_memo: HashMap<PriceKey, bool>,
    values: HashMap<(PosKey, PathKey, u16), u32>,
    pairs: HashMap<(PosKey, PathKey, u16), Vec<(Move, Move)>>,
}

impl Calc {
    fn new(root: &Board) -> Self {
        Self {
            attacker: root.turn,
            legal: HashMap::new(),
            checks: HashMap::new(),
            strict: HashMap::new(),
            strict_false: HashSet::new(),
            touched: usize::MAX,
            price_memo: HashMap::new(),
            values: HashMap::new(),
            pairs: HashMap::new(),
        }
    }

    fn path_key(&self, path: &[Board]) -> PathKey {
        let mut keys: PathKey = path.iter().map(Board::position_key).collect();
        keys.sort_unstable();
        keys
    }

    fn legal_for(&mut self, b: &Board) -> Vec<Move> {
        let key = b.position_key();
        if let Some(moves) = self.legal.get(&key) {
            return moves.clone();
        }
        let moves = legal_moves(b);
        self.legal.insert(key, moves.clone());
        moves
    }

    fn checks_for(&mut self, b: &Board) -> Vec<Move> {
        let key = b.position_key();
        if let Some(moves) = self.checks.get(&key) {
            return moves.clone();
        }
        let moves: Vec<Move> = self
            .legal_for(b)
            .into_iter()
            .filter(|&m| in_check(&b.apply(m), b.turn.opp()))
            .collect();
        self.checks.insert(key, moves.clone());
        moves
    }

    fn can_mate(&mut self, b: &Board, h: u16, path: &mut Vec<Board>) -> bool {
        if let Some(at) = path.iter().position(|p| p == b) {
            self.touched = self.touched.min(at);
            return false;
        }
        let base = (b.position_key(), h);
        let key = (b.position_key(), h, self.path_key(path));
        if let Some(&(result, leaned)) = self.strict.get(&key) {
            if leaned {
                self.touched = 0;
            }
            return result;
        }
        if self.strict_false.contains(&base) {
            return false;
        }
        let outer = std::mem::replace(&mut self.touched, usize::MAX);
        let result = if b.turn == self.attacker {
            if h == 0 {
                false
            } else {
                let moves = self.checks_for(b);
                path.push(b.clone());
                let mut won = false;
                for m in moves {
                    if self.can_mate(&b.apply(m), h - 1, path) {
                        won = true;
                        break;
                    }
                }
                path.pop();
                won
            }
        } else {
            let moves = self.legal_for(b);
            if moves.is_empty() {
                true
            } else if h == 0 {
                false
            } else {
                path.push(b.clone());
                let mut all = true;
                for m in moves {
                    if !self.can_mate(&b.apply(m), h - 1, path) {
                        all = false;
                        break;
                    }
                }
                path.pop();
                all
            }
        };
        let leaned = self.touched < path.len();
        self.touched = self.touched.min(outer);
        self.strict.insert(key, (result, leaned));
        if !result && !leaned {
            self.strict_false.insert(base);
        }
        result
    }

    // INF means no mate within max plies.
    fn strict_value(&mut self, b: &Board, path: &mut Vec<Board>, max: u16) -> u32 {
        let key = (b.position_key(), self.path_key(path), max);
        if let Some(&v) = self.values.get(&key) {
            return v;
        }
        let mut value = INF;
        for h in 0..=max {
            if self.can_mate(b, h, path) {
                value = u32::from(h);
                break;
            }
        }
        self.values.insert(key, value);
        value
    }

    fn can_mate_free(&mut self, q: &Board, h: u16, path: &mut Vec<Board>, free: Move) -> bool {
        if path.contains(q) {
            return false;
        }
        let moves = self.checks_for(q);
        path.push(q.clone());
        let mut won = false;
        for m in moves {
            let cost = u16::from(m != free);
            if cost <= h && self.can_mate(&q.apply(m), h - cost, path) {
                won = true;
                break;
            }
        }
        path.pop();
        won
    }

    fn can_mate_pair(
        &mut self,
        p: &Board,
        h: u16,
        path: &mut Vec<Board>,
        a: Move,
        c: Move,
    ) -> bool {
        if path.contains(p) {
            return false;
        }
        let moves = self.legal_for(p);
        if moves.is_empty() {
            return true;
        }
        if h == 0 {
            return false;
        }
        path.push(p.clone());
        let mut all = true;
        for m in moves {
            let ok = if m == a {
                let q = p.apply(m);
                self.can_mate_free(&q, h - 1, path, c)
            } else {
                self.can_mate(&p.apply(m), h - 1, path)
            };
            if !ok {
                all = false;
                break;
            }
        }
        path.pop();
        all
    }

    fn value_pair(
        &mut self,
        p: &Board,
        path: &mut Vec<Board>,
        a: Move,
        c: Move,
        upper: u32,
    ) -> u32 {
        let mut lo = 0u16;
        let mut hi = upper as u16;
        if !self.can_mate_pair(p, hi, path, a, c) {
            return INF;
        }
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.can_mate_pair(p, mid, path, a, c) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        u32::from(lo)
    }

    fn interposition(&self, p: &Board, m: Move) -> bool {
        p.squares[m.to as usize].is_none() && m.from != p.king_sq(p.turn)
    }

    fn discounted(&mut self, p: &Board, path: &mut Vec<Board>, max: u16) -> Vec<(Move, Move)> {
        let key = (p.position_key(), self.path_key(path), max);
        if let Some(pairs) = self.pairs.get(&key) {
            return pairs.clone();
        }
        let d = self.strict_value(p, path, max);
        let mut out = Vec::new();
        if d < INF {
            for a in self.legal_for(p) {
                if !self.interposition(p, a) {
                    continue;
                }
                let q = p.apply(a);
                for c in self.checks_for(&q) {
                    if c.from.is_none() || c.to != a.to {
                        continue;
                    }
                    let r = q.apply(c);
                    path.push(p.clone());
                    path.push(q.clone());
                    let after = self.strict_value(&r, path, max);
                    path.pop();
                    path.pop();
                    if after == INF {
                        continue;
                    }
                    if self.value_pair(p, path, a, c, d) == d {
                        out.push((a, c));
                    }
                }
            }
        }
        self.pairs.insert(key, out.clone());
        out
    }

    fn can_price(&mut self, b: &Board, h: u16, path: &mut Vec<Board>, free: &[Move]) -> bool {
        if path.contains(b) {
            return false;
        }
        let mut free_key: Vec<String> = free.iter().map(Move::to_usi).collect();
        free_key.sort();
        let key: PriceKey = (b.position_key(), h, self.path_key(path), free_key);
        if let Some(&result) = self.price_memo.get(&key) {
            return result;
        }
        let result = if b.turn == self.attacker {
            let moves = self.checks_for(b);
            path.push(b.clone());
            let mut won = false;
            for m in moves {
                let cost = u16::from(!free.contains(&m));
                if cost <= h && self.can_price(&b.apply(m), h - cost, path, &[]) {
                    won = true;
                    break;
                }
            }
            path.pop();
            won
        } else {
            let moves = self.legal_for(b);
            if moves.is_empty() {
                true
            } else if h == 0 {
                false
            } else {
                // A discounted round still costs one unit, so a position
                // that is priced within h is mated within 2h plies.
                let pairs = self.discounted(b, path, 2 * h);
                path.push(b.clone());
                let mut all = true;
                for m in moves {
                    let free: Vec<Move> = pairs
                        .iter()
                        .filter(|(a, _)| *a == m)
                        .map(|(_, c)| *c)
                        .collect();
                    if !self.can_price(&b.apply(m), h - 1, path, &free) {
                        all = false;
                        break;
                    }
                }
                path.pop();
                all
            }
        };
        self.price_memo.insert(key, result);
        result
    }

    fn price_of(&mut self, root: &Board) -> u32 {
        let mut path = Vec::new();
        for h in 0..=MAX_H {
            if self.can_price(root, h, &mut path, &[]) {
                return u32::from(h);
            }
        }
        INF
    }
}

const POSITIONS: [(&str, bool, u32, u32); 11] = [
    ("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false, 5, 3),
    ("8k/9/6NG1/6R2/9/9/9/9/9 b pls 1", true, 5, 3),
    ("8k/9/6NG1/6R2/9/9/9/9/9 b p 1", true, 3, 2),
    ("8k/9/7G1/6R2/6L2/9/9/9/9 b p 1", true, 3, 3),
    ("7pk/7s1/7G1/6R2/9/9/9/9/9 b - 1", true, 3, 3),
    ("7pk/9/7G1/9/6R2/9/9/9/9 b 3p 1", true, 7, 7),
    ("7lk/9/7G1/6R2/9/9/9/9/9 b sg 1", false, 5, 4),
    ("7lk/7p1/9/6BR1/9/9/9/9/9 b p 1", true, 3, 2),
    ("7lk/7p1/6R2/6B2/9/9/9/9/9 b p 1", true, 3, 3),
    ("7g1/6Sk1/8n/9/9/9/9/9/9 b G 1", false, 5, 5),
    ("8k/9/9/7SB/9/9/9/9/9 b 2S 1", false, 5, 5),
];

#[test]
fn bounds_match_the_independent_price() {
    for (sfen, explicit, strict, price) in POSITIONS {
        let root = parse(sfen, explicit).unwrap();
        let mut calc = Calc::new(&root);
        let d = calc.strict_value(&root, &mut Vec::new(), MAX_H);
        let p = calc.price_of(&root);
        assert_eq!(d, strict, "{sfen}: strict distance");
        assert_eq!(p, price, "{sfen}: price");
        let b = price::bounds(&root, price as u16, 2_000_000);
        assert_eq!(b.lower, price as u16, "{sfen}: lower");
        assert_eq!(b.upper, Some(price as u16), "{sfen}: upper");
    }
}

#[test]
fn cut_bounds_bracket_the_price() {
    for (sfen, explicit, price) in [
        ("7lk/9/7G1/6R2/9/9/9/9/9 b - 1", false, 3u16),
        ("8k/9/6NG1/6R2/9/9/9/9/9 b pls 1", true, 3u16),
    ] {
        let root = parse(sfen, explicit).unwrap();
        let mut budgets: Vec<u64> = (0..=200).collect();
        budgets.extend([500, 2_000, 20_000]);
        for nodes in budgets {
            let b = price::bounds(&root, 7, nodes);
            assert!(b.lower <= price, "{sfen} nodes={nodes}: {:?}", b);
            if let Some(upper) = b.upper {
                assert!(upper >= price, "{sfen} nodes={nodes}: {:?}", b);
            }
        }
        let cut = price::bounds(&root, 7, 0);
        assert!(cut.lower <= price);
        assert_eq!(cut.upper, None);
    }
}

// Only a check that takes the interposed piece can be free.
#[test]
fn bounds_reject_discounts_that_capture_nothing() {
    let positions = [
        // 2c1c P*1b 3b2a: a wrong discount would make 3b2a free although it captures nothing (the pawn stays on 1b).
        ("8k/6+SP1/7R1/9/9/9/9/9/9 b pl 1", 3, 3),
        // 3d3a+ P*2a 2c2b: a wrong discount would make 2c2b free although it captures nothing (the pawn stays on 2a).
        ("8k/9/7G1/6R2/9/9/9/9/9 b pl 1", 3, 3),
        // 5c1c+ P*1b 3a2b: a wrong discount would make 3a2b free although it captures nothing (the pawn stays on 1b).
        ("6+B1k/9/4R4/9/9/9/9/9/9 b ps 1", 3, 3),
        // 3f1f P*1d 3c2c: a wrong discount would make 3c2c free although it captures nothing (the pawn stays on 1d).
        ("9/9/6+P1k/6GP1/9/6+R2/9/9/9 b Np 1", 3, 3),
        // 3b2a 1a1b L*1e L*1c 2a2b: a wrong discount would make 2a2b free although it captures nothing (the lance stays on 1c).
        ("7lk/6G2/9/7L1/9/9/9/9/9 b l 1", 5, 5),
        // 4c5b 6a7a 9e9a+ P*8a 5b6b: a wrong discount would make 5b6b free although it captures nothing (the pawn stays on 8a).
        ("3k5/2p6/4G+P3/9/R8/9/9/9/9 b pl 1", 5, 5),
        // 5c4d P*3c 4d3c 1a2a 3c2b: 4d3c takes the pawn and is rightly free. A wrong discount would also free 5e5a in 5c4d P*2b 5e5a.
        ("8k/9/4+B2+S1/9/4+R4/9/9/9/9 b pl 1", 5, 4),
        // 9c9a P*8a 9a8a L*7a 3c3a: 9a8a takes the pawn and is rightly free. A wrong discount would also free 3c3a, which captures nothing.
        ("4k4/9/R3SPR2/9/9/9/9/9/9 b pl 1", 5, 4),
    ];
    for (sfen, strict, price) in positions {
        let root = parse(sfen, true).unwrap();
        let mut calc = Calc::new(&root);
        let d = calc.strict_value(&root, &mut Vec::new(), MAX_H);
        let p = calc.price_of(&root);
        assert_eq!(d, strict, "{sfen}: strict distance");
        assert_eq!(p, price, "{sfen}: price");
        let b = price::bounds(&root, price as u16, 2_000_000);
        assert_eq!(b.lower, price as u16, "{sfen}: lower");
        assert_eq!(b.upper, Some(price as u16), "{sfen}: upper");
    }
}
