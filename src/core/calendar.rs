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
}
