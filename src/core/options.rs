//! The player's options (`estates.ini` next to the DLL): price level, running costs, which
//! events are on, and the limits of the time skip.
//!
//! ```text
//! price_percent = 100      # 25 to 400: how expensive properties are
//! running_costs = normal   # off, low, normal, high
//! interest = normal        # off (no loans), low, normal, high
//! events = burglary, weather, complaint   # the default; also raid, gang, or: all, none
//! skip_max_hours = 12      # the longest single skip, 1 to 24
//! skip_cooldown_s = 60     # real seconds between two skips
//! skip_needs_calm = on     # no skip while wanted or in a mission
//! language = en            # en or de
//! ```

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Off,
    Low,
    Normal,
    High,
}

impl Level {
    pub fn parse(text: &str) -> Option<Level> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "aus" => Some(Level::Off),
            "low" | "niedrig" => Some(Level::Low),
            "normal" | "mittel" => Some(Level::Normal),
            "high" | "hoch" => Some(Level::High),
            _ => None,
        }
    }

    /// The level as a percentage of the standard amount.
    pub fn percent(self) -> i64 {
        match self {
            Level::Off => 0,
            Level::Low => 50,
            Level::Normal => 100,
            Level::High => 150,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventSwitches {
    pub burglary: bool,
    pub raid: bool,
    pub gang: bool,
    pub weather: bool,
    pub complaint: bool,
}

impl EventSwitches {
    pub const ALL: EventSwitches = EventSwitches {
        burglary: true,
        raid: true,
        gang: true,
        weather: true,
        complaint: true,
    };
    pub const NONE: EventSwitches = EventSwitches {
        burglary: false,
        raid: false,
        gang: false,
        weather: false,
        complaint: false,
    };

    /// The mild set that is on by default: burglary, weather damage and neighbour complaints.
    /// Raid and gang attack stay available but must be switched on in the options file.
    pub const fn default_set() -> EventSwitches {
        EventSwitches {
            burglary: true,
            raid: false,
            gang: false,
            weather: true,
            complaint: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub language: super::text::Lang,
    pub price_percent: u32,
    pub running_costs: Level,
    pub interest: Level,
    pub events: EventSwitches,
    pub skip_max_hours: u32,
    pub skip_cooldown_s: u32,
    pub skip_needs_calm: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            language: super::text::Lang::En,
            price_percent: 100,
            running_costs: Level::Normal,
            interest: Level::Normal,
            events: EventSwitches::default_set(),
            skip_max_hours: 12,
            skip_cooldown_s: 60,
            skip_needs_calm: true,
        }
    }
}

/// Reads the options; anything not understood is kept as a note and the default stays.
pub fn parse(text: &str) -> (Options, Vec<String>) {
    let mut o = Options::default();
    let mut notes = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            notes.push(format!("line {}: not key = value", n + 1));
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let bad =
            |notes: &mut Vec<String>| notes.push(format!("line {}: bad value for {key}", n + 1));
        match key.as_str() {
            "language" => match super::text::Lang::parse(value) {
                Some(l) => o.language = l,
                None => bad(&mut notes),
            },
            "price_percent" => match value.parse::<u32>() {
                Ok(v) if (25..=400).contains(&v) => o.price_percent = v,
                _ => bad(&mut notes),
            },
            "running_costs" => match Level::parse(value) {
                Some(l) => o.running_costs = l,
                None => bad(&mut notes),
            },
            "interest" => match Level::parse(value) {
                Some(l) => o.interest = l,
                None => bad(&mut notes),
            },
            "events" => match parse_events(value) {
                Some(e) => o.events = e,
                None => bad(&mut notes),
            },
            "skip_max_hours" => match value.parse::<u32>() {
                Ok(v) if (1..=24).contains(&v) => o.skip_max_hours = v,
                _ => bad(&mut notes),
            },
            "skip_cooldown_s" => match value.parse::<u32>() {
                Ok(v) if v <= 3600 => o.skip_cooldown_s = v,
                _ => bad(&mut notes),
            },
            "skip_needs_calm" => match value.to_ascii_lowercase().as_str() {
                "on" | "true" | "1" | "yes" => o.skip_needs_calm = true,
                "off" | "false" | "0" | "no" => o.skip_needs_calm = false,
                _ => bad(&mut notes),
            },
            _ => notes.push(format!("line {}: unknown option {key}", n + 1)),
        }
    }
    (o, notes)
}

fn parse_events(value: &str) -> Option<EventSwitches> {
    let mut e = EventSwitches::NONE;
    for word in value.split(',').map(|w| w.trim().to_ascii_lowercase()) {
        match word.as_str() {
            "" | "none" => {}
            "all" => e = EventSwitches::ALL,
            "burglary" => e.burglary = true,
            "raid" => e.raid = true,
            "gang" => e.gang = true,
            "weather" => e.weather = true,
            "complaint" => e.complaint = true,
            _ => return None,
        }
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_nothing_is_set() {
        let (o, notes) = parse("# nothing\n");
        assert_eq!(o, Options::default());
        assert!(notes.is_empty());
    }

    #[test]
    fn mild_events_are_on_by_default_and_raid_and_gang_off() {
        let e = Options::default().events;
        assert_eq!(e, EventSwitches::default_set());
        assert!(e.burglary && e.weather && e.complaint);
        assert!(!e.raid && !e.gang);
        assert_eq!(parse("events = all\n").0.events, EventSwitches::ALL);
        let e = parse("events = raid, gang\n").0.events;
        assert!(e.raid && e.gang && !e.burglary);
    }

    #[test]
    fn reads_every_option() {
        let (o, notes) = parse(
            "price_percent = 150\nrunning_costs = HIGH\ninterest = off\nevents = burglary, weather\nskip_max_hours = 6\nskip_cooldown_s = 0\nskip_needs_calm = off\nlanguage = de\n",
        );
        assert_eq!(o.language, super::super::text::Lang::De);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(o.price_percent, 150);
        assert_eq!((o.running_costs, o.interest), (Level::High, Level::Off));
        assert!(o.events.burglary && o.events.weather && !o.events.raid && !o.events.gang);
        assert_eq!(
            (o.skip_max_hours, o.skip_cooldown_s, o.skip_needs_calm),
            (6, 0, false)
        );
        assert_eq!(parse("events = none\n").0.events, EventSwitches::NONE);
        assert_eq!(parse("events = all\n").0.events, EventSwitches::ALL);
    }

    #[test]
    fn bad_values_keep_the_default_and_leave_a_note() {
        let (o, notes) = parse("price_percent = 5\nrunning_costs = lots\nevents = fire\nskip_max_hours = 99\nnonsense\nwhat = 1\n");
        assert_eq!(o, Options::default());
        assert_eq!(notes.len(), 6, "{notes:?}");
    }

    #[test]
    fn german_level_names_work_and_percentages_are_ordered() {
        assert_eq!(Level::parse("Mittel"), Some(Level::Normal));
        assert!(Level::Off.percent() < Level::Low.percent());
        assert!(Level::Low.percent() < Level::Normal.percent());
        assert!(Level::Normal.percent() < Level::High.percent());
    }
}
