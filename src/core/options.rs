//! The player's options (`estates.ini` next to the DLL): price level, running costs, which
//! events are on, and the limits of the time skip.
//!
//! ```text
//! price_percent = 100      # 25 to 400: how expensive properties are
//! running_costs = normal   # off, low, normal, high
//! interest = normal        # off (no loans), low, normal, high
//! events = burglary, weather, complaint   # the default; also raid, gang, or: all, none
//! skip_max_hours = 12      # the longest "Sleep until" skip, 1 to 24 (not the Rest page)
//! skip_cooldown_s = 60     # real seconds between two skips
//! skip_needs_calm = on     # no skip while wanted or in a mission
//! time_skip_enabled = on   # resting and waiting at your own or rented home
//! rest_max_hours = 12      # the longest single rest or wait, 1 to 12 (old name: max_skip_hours)
//! rest_effect_enabled = on # resting gives a recovery effect
//! storage_enabled = on     # a stash and a safe at every home you own or rent
//! fast_travel_enabled = on # travel between your homes from the menu
//! fast_travel_cost = 0     # dollars per trip, 0 to 10000
//! fast_travel_cooldown_minutes = 0   # game minutes between two trips, 0 to 1440
//! upgrades_enabled = on    # upgrades and furnishing at your homes
//! upgrade_cost_percent = 100   # upgrade prices, 10 to 300 percent
//! broker_fee_percent = 3  # the agent's cut when you sell, 0 to 10 percent
//! offers_enabled = off     # buyers make offers for your homes twice a game year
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
    /// Rest and wait at a home (see `rest`).
    pub time_skip_enabled: bool,
    /// The longest single rest or wait, 1 to [`MAX_REST_HOURS`].
    pub rest_max_hours: u32,
    pub rest_effect_enabled: bool,
    /// A stash and a safe at every home (see `storage`).
    pub storage_enabled: bool,
    /// Travel between held homes (see `travel`).
    pub fast_travel_enabled: bool,
    /// Dollars per trip, 0 to [`MAX_TRAVEL_COST`].
    pub fast_travel_cost: i64,
    /// Game minutes between two trips, 0 to [`MAX_TRAVEL_COOLDOWN`].
    pub fast_travel_cooldown_minutes: u32,
    /// Upgrade levels and furnishing sets at a home (see `upgrades`).
    pub upgrades_enabled: bool,
    /// Upgrade prices in per cent, within [`super::upgrades::COST_PERCENT_RANGE`].
    pub upgrade_cost_percent: u32,
    /// The agent's cut when the player sells, 0 to [`MAX_BROKER_FEE_PERCENT`].
    pub broker_fee_percent: u32,
    /// Buyer offers every six game months (see `offers`).
    pub offers_enabled: bool,
}

/// The highest agent's cut the options may set.
pub const MAX_BROKER_FEE_PERCENT: u32 = 10;

/// The highest fare the options may set.
pub const MAX_TRAVEL_COST: i64 = 10_000;
/// The longest cooldown between two trips (one game day).
pub const MAX_TRAVEL_COOLDOWN: u32 = 1_440;

/// No single rest is longer than this, whatever the options say, so one skip can never cross
/// more than one month end.
pub const MAX_REST_HOURS: u32 = 12;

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
            time_skip_enabled: true,
            rest_max_hours: MAX_REST_HOURS,
            rest_effect_enabled: true,
            storage_enabled: true,
            fast_travel_enabled: true,
            fast_travel_cost: 0,
            fast_travel_cooldown_minutes: 0,
            upgrades_enabled: true,
            upgrade_cost_percent: 100,
            broker_fee_percent: 3,
            offers_enabled: false,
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
            "skip_needs_calm" => match switch(value) {
                Some(v) => o.skip_needs_calm = v,
                None => bad(&mut notes),
            },
            "time_skip_enabled" => match switch(value) {
                Some(v) => o.time_skip_enabled = v,
                None => bad(&mut notes),
            },
            "rest_effect_enabled" => match switch(value) {
                Some(v) => o.rest_effect_enabled = v,
                None => bad(&mut notes),
            },
            "storage_enabled" => match switch(value) {
                Some(v) => o.storage_enabled = v,
                None => bad(&mut notes),
            },
            "fast_travel_enabled" => match switch(value) {
                Some(v) => o.fast_travel_enabled = v,
                None => bad(&mut notes),
            },
            "fast_travel_cost" => match value.parse::<i64>() {
                Ok(v) if (0..=MAX_TRAVEL_COST).contains(&v) => o.fast_travel_cost = v,
                _ => bad(&mut notes),
            },
            "fast_travel_cooldown_minutes" => match value.parse::<u32>() {
                Ok(v) if v <= MAX_TRAVEL_COOLDOWN => o.fast_travel_cooldown_minutes = v,
                _ => bad(&mut notes),
            },
            "upgrades_enabled" => match switch(value) {
                Some(v) => o.upgrades_enabled = v,
                None => bad(&mut notes),
            },
            "upgrade_cost_percent" => match value.parse::<u32>() {
                Ok(v) if super::upgrades::COST_PERCENT_RANGE.contains(&v) => {
                    o.upgrade_cost_percent = v
                }
                _ => bad(&mut notes),
            },
            "broker_fee_percent" => match value.parse::<u32>() {
                Ok(v) if v <= MAX_BROKER_FEE_PERCENT => o.broker_fee_percent = v,
                _ => bad(&mut notes),
            },
            "offers_enabled" => match switch(value) {
                Some(v) => o.offers_enabled = v,
                None => bad(&mut notes),
            },
            // `max_skip_hours` is the first name of this option, still read
            "rest_max_hours" | "max_skip_hours" => match value.parse::<u32>() {
                Ok(v) if (1..=MAX_REST_HOURS).contains(&v) => o.rest_max_hours = v,
                _ => bad(&mut notes),
            },
            _ => notes.push(format!("line {}: unknown option {key}", n + 1)),
        }
    }
    (o, notes)
}

fn switch(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Some(true),
        "off" | "false" | "0" | "no" => Some(false),
        _ => None,
    }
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
    fn rest_options_have_defaults_and_limits() {
        let d = Options::default();
        assert!(d.time_skip_enabled && d.rest_effect_enabled);
        assert_eq!(d.rest_max_hours, 12);
        let (o, notes) =
            parse("time_skip_enabled = off\nrest_max_hours = 1\nrest_effect_enabled = no\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert!(!o.time_skip_enabled && !o.rest_effect_enabled);
        assert_eq!(o.rest_max_hours, 1);
        let (o, notes) = parse(
            "rest_max_hours = 13\nmax_skip_hours = 0\nmax_skip_hours = x\ntime_skip_enabled = maybe\n",
        );
        assert_eq!(o, Options::default());
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert_eq!(parse("rest_max_hours = 12\n").0.rest_max_hours, 12);
        assert_eq!(
            parse("max_skip_hours = 4\n").0.rest_max_hours,
            4,
            "the old name still works"
        );
        assert_eq!(
            parse("skip_max_hours = 20\n").0.rest_max_hours,
            12,
            "the sleep option is a different one"
        );
    }

    #[test]
    fn storage_is_on_by_default_and_can_be_switched_off() {
        assert!(Options::default().storage_enabled);
        let (o, notes) = parse("storage_enabled = off\n");
        assert!(notes.is_empty() && !o.storage_enabled);
        let (o, notes) = parse("storage_enabled = sometimes\n");
        assert!(o.storage_enabled && notes.len() == 1);
    }

    #[test]
    fn fast_travel_options_have_defaults_and_limits() {
        let d = Options::default();
        assert!(d.fast_travel_enabled);
        assert_eq!((d.fast_travel_cost, d.fast_travel_cooldown_minutes), (0, 0));
        let (o, notes) = parse(
            "fast_travel_enabled = off\nfast_travel_cost = 10000\nfast_travel_cooldown_minutes = 1440\n",
        );
        assert!(notes.is_empty(), "{notes:?}");
        assert!(!o.fast_travel_enabled);
        assert_eq!(
            (o.fast_travel_cost, o.fast_travel_cooldown_minutes),
            (10_000, 1_440)
        );
        let (o, notes) = parse(
            "fast_travel_cost = 10001\nfast_travel_cost = -1\nfast_travel_cost = 99999999999999999999\nfast_travel_cooldown_minutes = 1441\nfast_travel_cooldown_minutes = -5\nfast_travel_enabled = later\n",
        );
        assert_eq!(o, Options::default());
        assert_eq!(notes.len(), 6, "{notes:?}");
    }

    #[test]
    fn upgrade_options_have_defaults_and_limits() {
        let d = Options::default();
        assert!(d.upgrades_enabled);
        assert_eq!(d.upgrade_cost_percent, 100);
        let (o, notes) = parse("upgrades_enabled = off\nupgrade_cost_percent = 10\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert!(!o.upgrades_enabled);
        assert_eq!(o.upgrade_cost_percent, 10);
        assert_eq!(
            parse("upgrade_cost_percent = 300\n").0.upgrade_cost_percent,
            300
        );
        let (o, notes) = parse(
            "upgrade_cost_percent = 9\nupgrade_cost_percent = 301\nupgrade_cost_percent = -1\nupgrade_cost_percent = x\nupgrades_enabled = soon\n",
        );
        assert_eq!(o, Options::default());
        assert_eq!(notes.len(), 5, "{notes:?}");
    }

    #[test]
    fn sale_options_have_defaults_and_limits() {
        let d = Options::default();
        assert_eq!((d.broker_fee_percent, d.offers_enabled), (3, false));
        let (o, notes) = parse("broker_fee_percent = 0\noffers_enabled = on\n");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!((o.broker_fee_percent, o.offers_enabled), (0, true));
        assert_eq!(parse("broker_fee_percent = 10\n").0.broker_fee_percent, 10);
        let (o, notes) = parse(
            "broker_fee_percent = 11\nbroker_fee_percent = -1\nbroker_fee_percent = 2.5\noffers_enabled = often\n",
        );
        assert_eq!(o, Options::default());
        assert_eq!(notes.len(), 4, "{notes:?}");
    }

    #[test]
    fn german_level_names_work_and_percentages_are_ordered() {
        assert_eq!(Level::parse("Mittel"), Some(Level::Normal));
        assert!(Level::Off.percent() < Level::Low.percent());
        assert!(Level::Low.percent() < Level::Normal.percent());
        assert!(Level::Normal.percent() < Level::High.percent());
    }
}
