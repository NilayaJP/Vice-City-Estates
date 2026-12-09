//! The property market: one price index per district, drifting month by month.
//!
//! An index of 1000 means "as the catalog says"; 1500 is 50 percent dearer. Each month the index
//! moves by a small random step, is pulled back towards 1000, and rises a little for every renovated
//! property of the player in the district (the neighbourhood improves). All of it comes from the
//! seed, so a saved game replays the same market.

use std::collections::BTreeMap;

use super::{fnv64, Rng};

pub const NEUTRAL: i32 = 1000;
pub const FLOOR: i32 = 600;
pub const CEILING: i32 = 1800;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Market {
    index: BTreeMap<String, i32>,
}

impl Market {
    pub fn new<'a>(districts: impl IntoIterator<Item = &'a str>) -> Market {
        Market {
            index: districts
                .into_iter()
                .map(|d| (d.to_string(), NEUTRAL))
                .collect(),
        }
    }

    /// The index of a district (neutral for one the market does not know).
    pub fn get(&self, district: &str) -> i32 {
        self.index.get(district).copied().unwrap_or(NEUTRAL)
    }

    pub fn set(&mut self, district: &str, value: i32) {
        self.index
            .insert(district.to_string(), value.clamp(FLOOR, CEILING));
    }

    pub fn entries(&self) -> impl Iterator<Item = (&String, &i32)> {
        self.index.iter()
    }

    /// One month passes. `improved(district)` is how many renovated player properties the
    /// district has.
    pub fn step(&mut self, seed: u64, month_index: i64, improved: &dyn Fn(&str) -> u32) {
        for (district, value) in self.index.iter_mut() {
            let mut rng = Rng::for_month(seed, month_index, fnv64(district.as_bytes()));
            let drift = rng.range(-30, 30) as i32;
            let pull = (NEUTRAL - *value) / 20;
            let boost = (improved(district) as i32 * 2).min(10);
            *value = (*value + drift + pull + boost).clamp(FLOOR, CEILING);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_districts_are_neutral_and_values_are_clamped() {
        let mut m = Market::new(["a", "b"]);
        assert_eq!(m.get("zzz"), NEUTRAL);
        m.set("a", 5000);
        m.set("b", 1);
        assert_eq!((m.get("a"), m.get("b")), (CEILING, FLOOR));
    }

    #[test]
    fn the_same_seed_replays_the_same_market() {
        let run = |seed| {
            let mut m = Market::new(["downtown", "hills"]);
            for month in 24_000..24_036 {
                m.step(seed, month, &|_| 0);
            }
            (m.get("downtown"), m.get("hills"))
        };
        assert_eq!(run(5), run(5));
        assert_ne!(run(5), run(6));
    }

    #[test]
    fn the_market_wanders_but_stays_in_bounds_and_comes_back() {
        let mut m = Market::new(["d"]);
        let (mut lo, mut hi) = (NEUTRAL, NEUTRAL);
        for month in 0..600 {
            m.step(11, month, &|_| 0);
            lo = lo.min(m.get("d"));
            hi = hi.max(m.get("d"));
        }
        assert!(lo >= FLOOR && hi <= CEILING);
        assert!(hi - lo > 60, "it actually moves: {lo}..{hi}");
        m.set("d", 1700);
        for month in 600..700 {
            m.step(11, month, &|_| 0);
        }
        assert!(
            m.get("d") < 1400,
            "pulled back towards neutral: {}",
            m.get("d")
        );
    }

    #[test]
    fn renovated_neighbours_lift_a_district() {
        let (mut plain, mut improved) = (Market::new(["d"]), Market::new(["d"]));
        for month in 0..60 {
            plain.step(3, month, &|_| 0);
            improved.step(3, month, &|_| 5);
        }
        assert!(
            improved.get("d") > plain.get("d"),
            "{} vs {}",
            improved.get("d"),
            plain.get("d")
        );
    }
}
