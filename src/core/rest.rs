//! Resting and waiting at a home the player owns or rents: "sleep until morning", "wait 3
//! hours". The rules only decide how many whole hours the clock moves; the game side moves it
//! and gives the recovery effect.
//!
//! The clock moves in whole hours, so "until 06:00" from 22:30 lands at 06:30: the hours are
//! counted from the current hour. A single rest is never longer than
//! [`super::options::MAX_REST_HOURS`], so it can cross at most one month end, and the monthly
//! bills it crosses are run by the controller's normal tick, once.

use super::calendar::Clock;
use super::options::{Options, MAX_REST_HOURS};

/// What the player asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestTarget {
    /// Until the clock shows this hour (0 to 23).
    Until(u32),
    /// This many hours.
    Hours(u32),
}

/// The menu's choices, in order.
pub const PRESETS: [RestTarget; 7] = [
    RestTarget::Until(6),
    RestTarget::Until(12),
    RestTarget::Until(18),
    RestTarget::Until(22),
    RestTarget::Hours(1),
    RestTarget::Hours(3),
    RestTarget::Hours(6),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestRefusal {
    /// Switched off in the options.
    Off,
    /// Not at or inside a home the player owns or rents.
    NotAtHome,
    /// Viewing a property: no rest there.
    Viewing,
    /// Wanted or fighting.
    NotCalm,
    /// Longer than the longest allowed rest.
    TooLong { max_hours: u32 },
    /// It is that hour already.
    AlreadyThere,
    /// Not an hour of the day, or zero hours.
    BadTarget,
    /// The game did not move the clock (or cannot tell the time).
    GameRefused,
}

/// The longest rest the options allow, never above [`MAX_REST_HOURS`].
pub fn max_hours(options: &Options) -> u32 {
    options.rest_max_hours.clamp(1, MAX_REST_HOURS)
}

/// How many whole hours the clock moves for `target` at `now`.
pub fn hours(options: &Options, now: Clock, target: RestTarget) -> Result<u32, RestRefusal> {
    let h = match target {
        RestTarget::Until(hour) if hour < 24 => (hour + 24 - now.hour % 24) % 24,
        RestTarget::Hours(n) if n > 0 => n,
        _ => return Err(RestRefusal::BadTarget),
    };
    if h == 0 {
        return Err(RestRefusal::AlreadyThere);
    }
    let max_hours = max_hours(options);
    if h > max_hours {
        return Err(RestRefusal::TooLong { max_hours });
    }
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::calendar::GameDate;

    fn at(hour: u32, minute: u32) -> Clock {
        Clock {
            date: GameDate::new(2026, 6, 1).unwrap(),
            hour,
            minute,
        }
    }

    #[test]
    fn until_an_hour_counts_whole_hours_across_midnight() {
        let o = Options::default();
        assert_eq!(hours(&o, at(22, 30), RestTarget::Until(6)), Ok(8));
        assert_eq!(hours(&o, at(5, 0), RestTarget::Until(6)), Ok(1));
        assert_eq!(hours(&o, at(8, 0), RestTarget::Until(18)), Ok(10));
        assert_eq!(hours(&o, at(23, 59), RestTarget::Until(0)), Ok(1));
        assert_eq!(
            hours(&o, at(6, 15), RestTarget::Until(6)),
            Err(RestRefusal::AlreadyThere)
        );
    }

    #[test]
    fn nothing_is_longer_than_twelve_hours() {
        let o = Options::default();
        assert_eq!(
            hours(&o, at(8, 0), RestTarget::Until(6)),
            Err(RestRefusal::TooLong { max_hours: 12 })
        );
        assert_eq!(hours(&o, at(8, 0), RestTarget::Hours(12)), Ok(12));
        assert_eq!(
            hours(&o, at(8, 0), RestTarget::Hours(13)),
            Err(RestRefusal::TooLong { max_hours: 12 })
        );
        let wild = Options {
            rest_max_hours: 500,
            ..Options::default()
        };
        assert_eq!(
            max_hours(&wild),
            12,
            "a hand-made option cannot lift the cap"
        );
        assert_eq!(
            hours(&wild, at(8, 0), RestTarget::Hours(24 * 40)),
            Err(RestRefusal::TooLong { max_hours: 12 })
        );
        let short = Options {
            rest_max_hours: 3,
            ..Options::default()
        };
        assert_eq!(hours(&short, at(8, 0), RestTarget::Hours(3)), Ok(3));
        assert_eq!(
            hours(&short, at(8, 0), RestTarget::Hours(6)),
            Err(RestRefusal::TooLong { max_hours: 3 })
        );
        let zero = Options {
            rest_max_hours: 0,
            ..Options::default()
        };
        assert_eq!(max_hours(&zero), 1);
    }

    #[test]
    fn bad_targets_are_refused() {
        let o = Options::default();
        assert_eq!(
            hours(&o, at(8, 0), RestTarget::Until(24)),
            Err(RestRefusal::BadTarget)
        );
        assert_eq!(
            hours(&o, at(8, 0), RestTarget::Hours(0)),
            Err(RestRefusal::BadTarget)
        );
    }

    #[test]
    fn every_preset_is_possible_from_some_hour() {
        let o = Options::default();
        for t in PRESETS {
            assert!((0..24).any(|h| hours(&o, at(h, 0), t).is_ok()), "{t:?}");
        }
    }
}
