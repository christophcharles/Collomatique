//! Embedded deterministic PRNG (`SplitMix64` seeding + `Xoshiro256++`), zero dependencies.

/// Fast, deterministic pseudo-random number generator (`Xoshiro256++` seeded via `SplitMix64`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prng {
    s: [u64; 4],
}

impl Prng {
    /// Seed a new generator from a 64-bit seed using `SplitMix64` state expansion.
    pub fn from_seed(mut seed: u64) -> Self {
        let mut s = [0u64; 4];
        for word in &mut s {
            *word = splitmix64(&mut seed);
        }
        // Guard against the mathematically unreachable all-zero Xoshiro state.
        if s == [0, 0, 0, 0] {
            s[0] = 1;
        }
        Self { s }
    }

    /// Draw the next uniformly distributed `u64`.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[0]
            .wrapping_add(self.s[3])
            .rotate_left(23)
            .wrapping_add(self.s[0]);

        let t = self.s[1] << 17;

        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];

        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);

        result
    }

    /// Draw a uniform `f64` in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f64_unit(&mut self) -> f64 {
        const SCALE: f64 = 1.0 / ((1u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * SCALE
    }

    /// Draw an unbiased `usize` uniformly in `0..upper`.
    ///
    /// # Panics
    /// Panics if `upper == 0`.
    #[inline]
    pub fn gen_range_usize(&mut self, upper: usize) -> usize {
        assert!(upper > 0, "gen_range_usize requires upper > 0");
        let bound = upper as u64;
        if bound == 1 {
            return 0;
        }
        // Rejection threshold: (2^64 - bound) % bound == 2^64 % bound.
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let r = self.next_u64();
            if r >= threshold {
                return (r % bound) as usize;
            }
        }
    }
}

#[inline]
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prng_is_deterministic_and_seed_sensitive() {
        let mut a = Prng::from_seed(42);
        let mut b = Prng::from_seed(42);
        let mut c = Prng::from_seed(43);

        let seq_a: Vec<u64> = (0..32).map(|_| a.next_u64()).collect();
        let seq_b: Vec<u64> = (0..32).map(|_| b.next_u64()).collect();
        let seq_c: Vec<u64> = (0..32).map(|_| c.next_u64()).collect();

        assert_eq!(seq_a, seq_b);
        assert_ne!(seq_a, seq_c);
    }

    #[test]
    fn prng_zero_seed_produces_non_degenerate_stream() {
        let mut rng = Prng::from_seed(0);
        let values: Vec<u64> = (0..16).map(|_| rng.next_u64()).collect();
        assert!(values.iter().any(|&v| v != 0));
        assert_ne!(values[0], values[1]);
    }

    #[test]
    fn prng_unit_f64_in_half_open_interval() {
        let mut rng = Prng::from_seed(12345);
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for _ in 0..10_000 {
            let x = rng.next_f64_unit();
            assert!((0.0..1.0).contains(&x), "out of [0, 1): {x}");
            min_v = min_v.min(x);
            max_v = max_v.max(x);
        }
        assert!(min_v < 0.01);
        assert!(max_v > 0.99);
    }

    #[test]
    fn prng_gen_range_bounds_and_coverage() {
        let mut rng = Prng::from_seed(999);
        for _ in 0..100 {
            assert_eq!(rng.gen_range_usize(1), 0);
        }
        let mut counts = [0usize; 7];
        for _ in 0..7_000 {
            let idx = rng.gen_range_usize(7);
            assert!(idx < 7);
            counts[idx] += 1;
        }
        // Each bucket should be reasonably close to 1000.
        for &c in &counts {
            assert!((800..=1200).contains(&c), "skewed bucket count: {c}");
        }
    }
}
