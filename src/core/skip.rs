//! Skipping time from a property: "sleep until 08:00".
//!
//! The rules only decide whether a skip is allowed and how far it goes; the game side then adds
//! the hours and minutes to the clock.

use super::calendar::Clock;
use super::options::Options;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkipPlan {
    pub hours: u32,
    pub minutes: u32,
}

impl SkipPlan {
    pub fn total_minutes(&self) -> u32 {
        self.hours * 60 + self.minutes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipRefusal {
    /// Too soon after the last skip (real seconds still to wait).
    TooSoon(u32),
    /// Wanted by the police or in a mission, and the options forbid skipping then.
    NotCalm,
    /// The target is further away than the longest allowed skip.
    TooLong {
        max_hours: u32,
    },
    /// It is that time already.
    AlreadyThere,
    BadTime,
}

/// The time between now and the next time the clock shows `target` (`(hour, minute)`), today or
/// tomorrow. With `allow_partial`, a skip that is too long is cut to the longest allowed one.
pub fn plan(
    options: &Options,
    now: Clock,
    target: (u32, u32),
    real_seconds: u64,
    last_skip: Option<u64>,
    calm: bool,
    allow_partial: bool,
) -> Result<SkipPlan, SkipRefusal> {
    if target.0 > 23 || target.1 > 59 {
        return Err(SkipRefusal::BadTime);
    }
    if options.skip_needs_calm && !calm {
        return Err(SkipRefusal::NotCalm);
    }
    if let Some(last) = last_skip {
        let since = real_seconds.saturating_sub(last);
        let cooldown = u64::from(options.skip_cooldown_s);
        if since < cooldown {
            return Err(SkipRefusal::TooSoon((cooldown - since) as u32));
        }
    }
    let to = target.0 * 60 + target.1;
    let from = now.minutes_of_day();
    let mut minutes = (to + 1440 - from) % 1440;
    if minutes == 0 {
        return Err(SkipRefusal::AlreadyThere);
    }
    let max = options.skip_max_hours * 60;
    if minutes > max {
        if !allow_partial {
            return Err(SkipRefusal::TooLong {
                max_hours: options.skip_max_hours,
            });
        }
        minutes = max;
    }
    Ok(SkipPlan {
        hours: minutes / 60,
        minutes: minutes % 60,
    })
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

    fn opts() -> Options {
        Options {
            skip_max_hours: 12,
            skip_cooldown_s: 60,
            skip_needs_calm: true,
            ..Options::default()
        }
    }

    #[test]
    fn skips_to_the_next_time_of_day_across_midnight() {
        let p = plan(&opts(), at(22, 30), (6, 0), 1000, None, true, false).unwrap();
        assert_eq!((p.hours, p.minutes, p.total_minutes()), (7, 30, 450));
        let p = plan(&opts(), at(8, 15), (12, 0), 1000, None, true, false).unwrap();
        assert_eq!(p.total_minutes(), 225);
        assert_eq!(
            plan(&opts(), at(8, 0), (8, 0), 1000, None, true, false),
            Err(SkipRefusal::AlreadyThere)
        );
        let p = plan(&opts(), at(8, 1), (8, 0), 1000, None, true, true).unwrap();
        assert_eq!(
            p.total_minutes(),
            12 * 60,
            "almost a full day is cut to the longest skip"
        );
    }

    #[test]
    fn long_skips_are_refused_or_cut() {
        assert_eq!(
            plan(&opts(), at(8, 0), (23, 0), 0, None, true, false),
            Err(SkipRefusal::TooLong { max_hours: 12 })
        );
        let cut = plan(&opts(), at(8, 0), (23, 0), 0, None, true, true).unwrap();
        assert_eq!((cut.hours, cut.minutes), (12, 0));
        let o = Options {
            skip_max_hours: 24,
            ..opts()
        };
        assert!(plan(&o, at(8, 1), (8, 0), 0, None, true, false).is_ok());
    }

    #[test]
    fn cooldown_and_calm_are_enforced_by_the_options() {
        let o = opts();
        assert_eq!(
            plan(&o, at(8, 0), (9, 0), 100, Some(70), true, false),
            Err(SkipRefusal::TooSoon(30))
        );
        assert!(plan(&o, at(8, 0), (9, 0), 130, Some(70), true, false).is_ok());
        assert_eq!(
            plan(&o, at(8, 0), (9, 0), 0, None, false, false),
            Err(SkipRefusal::NotCalm)
        );
        let relaxed = Options {
            skip_needs_calm: false,
            skip_cooldown_s: 0,
            ..opts()
        };
        assert!(plan(&relaxed, at(8, 0), (9, 0), 70, Some(70), false, false).is_ok());
        assert_eq!(
            plan(&o, at(8, 0), (24, 0), 0, None, true, false),
            Err(SkipRefusal::BadTime)
        );
        assert_eq!(
            plan(&o, at(8, 0), (3, 60), 0, None, true, false),
            Err(SkipRefusal::BadTime)
        );
    }
}
