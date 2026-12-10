//! The mod's own logic: properties, prices, running costs, loans, the market, events and the
//! state file. Everything here is plain Rust over plain data (no game access), so it is tested
//! completely without the game. The game side asks it questions and carries out what it answers
//! (charge this, credit that, show this notice).
//!
//! Money is whole dollars (`i64`); rates are per mille or basis points, so results do not depend
//! on floating point except where a formula needs a power (the loan payment, rounded to dollars).
#![allow(dead_code)] // the game side is wired up step by step

pub mod calendar;
pub mod catalog;
pub mod controller;
pub mod economy;
pub mod events;
pub mod market;
pub mod offers;
pub mod menu;
pub mod options;
pub mod parking;
pub mod persist;
pub mod rest;
pub mod skip;
pub mod state;
pub mod storage;
pub mod text;
pub mod travel;
pub mod upgrades;

/// A small deterministic random number generator (xorshift64*), so market moves and events
/// replay the same from a seed (and tests can pin them).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        // splitmix the seed so that small seeds do not start with long runs of zeros
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Rng((z ^ (z >> 31)).max(1))
    }

    /// A generator for one purpose: the same seed, month and tag always give the same numbers.
    pub fn for_month(seed: u64, month_index: i64, tag: u64) -> Rng {
        Rng::new(
            seed ^ (month_index as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93)
                ^ tag.wrapping_mul(0xA076_1D64_78BD_642F),
        )
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `0..n` (n must be at least 1).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }

    /// `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1).max(1) as u64) as i64
    }

    /// True with probability `per_mille / 1000`.
    pub fn chance(&mut self, per_mille: u32) -> bool {
        self.below(1000) < u64::from(per_mille)
    }
}

/// A hash that stays the same between versions (FNV-1a, 64 bit), for checksums and tags.
pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_numbers_and_ranges_hold() {
        let (mut a, mut b) = (Rng::new(42), Rng::new(42));
        let xs: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        assert_eq!(xs, (0..5).map(|_| b.next_u64()).collect::<Vec<_>>());
        assert_ne!(Rng::new(1).next_u64(), Rng::new(2).next_u64());
        let mut r = Rng::new(7);
        for _ in 0..1000 {
            assert!((-5..=5).contains(&r.range(-5, 5)));
            assert!(r.below(3) < 3);
        }
        let hits = (0..10_000).filter(|_| r.chance(100)).count();
        assert!((800..1200).contains(&hits), "about 10 percent, got {hits}");
        assert!(!Rng::new(3).chance(0));
    }

    #[test]
    fn months_and_tags_give_different_streams_but_repeat() {
        let a = Rng::for_month(9, 24_000, 1).next_u64();
        assert_eq!(a, Rng::for_month(9, 24_000, 1).next_u64());
        assert_ne!(a, Rng::for_month(9, 24_001, 1).next_u64());
        assert_ne!(a, Rng::for_month(9, 24_000, 2).next_u64());
    }

    #[test]
    fn the_checksum_is_stable() {
        assert_eq!(fnv64(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xAF63_DC4C_8601_EC8C);
    }
}
