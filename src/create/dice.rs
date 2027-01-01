//! Random choices that come out the same for the same seed.

/// A xorshift generator.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        // The state must not be 0, and near seeds should differ at once.
        Self(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_add(1).wrapping_mul(0x2545_F491_4F6C_DD1D) | 1)
    }

    pub fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Anything from 0 up to but not including `n`.
    pub fn below(&mut self, n: usize) -> usize {
        ((self.roll() >> 20) % n as u64) as usize
    }

    /// The list in random order, the heavier ones tending to come first: each
    /// next one is drawn with a chance in proportion to its weight.
    pub fn deal<T>(&mut self, from: Vec<(T, f32)>) -> Vec<T> {
        const PARTS: usize = 1 << 24;
        let mut all: Vec<(f32, T)> = from
            .into_iter()
            .map(|(x, weight)| {
                let chance = (self.below(PARTS) + 1) as f32 / (PARTS + 1) as f32;
                (chance.ln() / weight, x)
            })
            .collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        all.into_iter().map(|x| x.1).collect()
    }

    /// Take one out of a list.
    pub fn pick<T>(&mut self, from: &mut Vec<T>) -> Option<T> {
        (!from.is_empty()).then(|| {
            let i = self.below(from.len());
            from.swap_remove(i)
        })
    }
}
