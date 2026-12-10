//! The game's date and clock as plain numbers, and the months between two dates.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GameDate {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
}

impl GameDate {
    pub fn new(year: i32, month: u32, day: u32) -> Option<GameDate> {
        let d = GameDate { year, month, day };
        d.is_valid().then_some(d)
    }

    pub fn is_valid(&self) -> bool {
        (1..=12).contains(&self.month)
            && (1..=days_in_month(self.year, self.month)).contains(&self.day)
    }

    /// Months since year 0: the unit every monthly bill and market step counts in.
    pub fn month_index(&self) -> i64 {
        i64::from(self.year) * 12 + i64::from(self.month) - 1
    }

    pub fn from_month_index(index: i64, day: u32) -> GameDate {
        GameDate {
            year: index.div_euclid(12) as i32,
            month: index.rem_euclid(12) as u32 + 1,
            day,
        }
    }
}

pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Whole months from `from` to `to` (negative if `to` is earlier).
pub fn months_between(from: GameDate, to: GameDate) -> i64 {
    to.month_index() - from.month_index()
}

/// A moment: date plus time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub date: GameDate,
    pub hour: u32,
    pub minute: u32,
}

impl Clock {
    pub fn minutes_of_day(&self) -> u32 {
        self.hour * 60 + self.minute
    }

    /// Minutes since 1970-01-01 00:00 of the game calendar (negative before), for cooldowns on
    /// the game clock. Hours and minutes out of range are clamped to the day.
    pub fn minute_index(&self) -> i64 {
        days_from_civil(self.date) * 1440 + i64::from(self.minutes_of_day().min(1439))
    }
}

/// Days since 1970-01-01 (the proleptic Gregorian calendar; H. Hinnant's algorithm).
pub fn days_from_civil(d: GameDate) -> i64 {
    let (m, day) = (i64::from(d.month), i64::from(d.day));
    let y = i64::from(d.year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day counted by [`days_from_civil`] (the inverse; H. Hinnant's algorithm).
/// Days far outside the calendar's years are clamped to them.
pub fn civil_from_days(days: i64) -> GameDate {
    // about 1.3 billion years either way keeps the year inside i32
    let z = days.clamp(-500_000_000_000, 500_000_000_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    GameDate {
        year: year.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        month,
        day,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_checked_including_leap_years() {
        assert!(GameDate::new(2024, 2, 29).is_some());
        assert!(GameDate::new(2026, 2, 29).is_none());
        assert!(GameDate::new(1900, 2, 29).is_none());
        assert!(GameDate::new(2000, 2, 29).is_some());
        assert!(GameDate::new(2026, 13, 1).is_none());
        assert!(GameDate::new(2026, 4, 31).is_none());
        assert!(GameDate::new(2026, 12, 0).is_none());
    }

    #[test]
    fn month_indices_round_trip_and_count_across_years() {
        let a = GameDate::new(2026, 11, 20).unwrap();
        let b = GameDate::new(2027, 2, 1).unwrap();
        assert_eq!(months_between(a, b), 3);
        assert_eq!(months_between(b, a), -3);
        assert_eq!(GameDate::from_month_index(a.month_index(), 20), a);
        assert_eq!(GameDate::from_month_index(b.month_index(), 1), b);
        assert_eq!(months_between(a, a), 0);
        assert!(a < b);
    }

    #[test]
    fn minutes_of_day() {
        let c = Clock {
            date: GameDate::new(2026, 1, 1).unwrap(),
            hour: 18,
            minute: 30,
        };
        assert_eq!(c.minutes_of_day(), 1110);
    }

    #[test]
    fn minute_indices_count_across_days_months_and_leap_years() {
        let at = |y, m, d, h, min| {
            Clock {
                date: GameDate::new(y, m, d).unwrap(),
                hour: h,
                minute: min,
            }
            .minute_index()
        };
        assert_eq!(at(1970, 1, 1, 0, 0), 0);
        assert_eq!(at(1970, 1, 2, 0, 0), 1440);
        assert_eq!(at(1969, 12, 31, 23, 59), -1);
        assert_eq!(at(2026, 3, 1, 0, 0) - at(2026, 2, 28, 23, 0), 60);
        assert_eq!(at(2024, 3, 1, 0, 0) - at(2024, 2, 28, 0, 0), 2 * 1440);
        assert_eq!(at(2027, 1, 1, 0, 0) - at(2026, 1, 1, 0, 0), 365 * 1440);
        assert_eq!(days_from_civil(GameDate::new(2000, 3, 1).unwrap()), 11_017);
    }

    #[test]
    fn day_counts_turn_back_into_dates() {
        for (y, m, d) in [
            (1970, 1, 1),
            (1969, 12, 31),
            (2000, 2, 29),
            (2026, 12, 31),
            (1600, 3, 1),
            (-44, 3, 15),
        ] {
            let date = GameDate {
                year: y,
                month: m,
                day: d,
            };
            assert_eq!(civil_from_days(days_from_civil(date)), date, "{date:?}");
        }
        let start = days_from_civil(GameDate::new(2023, 1, 1).unwrap());
        for n in 0..(366 * 4) {
            let date = civil_from_days(start + n);
            assert!(date.is_valid(), "{date:?}");
            assert_eq!(days_from_civil(date), start + n);
        }
        // extremes do not panic
        assert!(civil_from_days(i64::MAX).is_valid());
        assert!(civil_from_days(i64::MIN).is_valid());
    }
}
