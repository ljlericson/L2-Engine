//! Random numbers that are the same on every run.

use glam::Vec3;

/// SplitMix64 by Sebastiano Vigna.
#[derive(Clone, Debug)]
pub(crate) struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to 1.
    pub fn fraction(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1 << 24) as f32
    }

    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.fraction()
    }

    /// Evenly spread in a ball with a radius of 1.
    pub fn in_ball(&mut self) -> Vec3 {
        loop {
            let mut side = || self.between(-1.0, 1.0);
            let point = Vec3::new(side(), side(), side());
            if point.length_squared() <= 1.0 {
                return point;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_the_published_ones() {
        let mut random = Random::new(1_234_567);
        assert_eq!(random.next(), 6_457_827_717_110_365_317);
        assert_eq!(random.next(), 3_203_168_211_198_807_973);
        assert_eq!(random.next(), 9_817_491_932_198_370_423);
    }

    #[test]
    fn numbers_are_spread_evenly() {
        let mut random = Random::new(1);
        let sum: f64 = (0..200_000).map(|_| f64::from(random.fraction())).sum();
        let mean = sum / 200_000.0;
        // More than 4 times the deviation to expect.
        assert!((mean - 0.5).abs() < 0.003, "{mean}");
        let points: Vec<_> = (0..10_000).map(|_| random.in_ball()).collect();
        let center = points.iter().sum::<Vec3>() / 10_000.0;
        assert!(center.length() < 0.02, "{center}");
        // Half of the volume is within this distance.
        let near = points.iter().filter(|p| p.length() < 0.5_f32.cbrt());
        assert!((near.count() as f32 / 10_000.0 - 0.5).abs() < 0.02);
    }
}
