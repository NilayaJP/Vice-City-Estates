//! Fast travel between the player's homes: from outside, on foot or in a vehicle, to the door
//! spot of another property the player owns or rents. The game side moves the player (and a
//! vehicle, if it can); cars are never moved by these rules.
//!
//! The cooldown counts game minutes from the last trip. A clock that went backwards (an older
//! game save was loaded) ends the cooldown instead of stretching it.

use super::options::{Options, MAX_TRAVEL_COOLDOWN, MAX_TRAVEL_COST};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TravelRefusal {
    /// Switched off in the options.
    Off,
    /// Viewing a property.
    Viewing,
    /// Wanted or fighting.
    NotCalm,
    /// The destination is not a home the player owns or rents (or the bank is selling it).
    NotHeld,
    /// The destination has no door spot to arrive at.
    NoDoorSpot,
    /// The player is at the destination already.
    AlreadyThere,
    /// The player is inside an interior; travel starts outside.
    Inside,
    /// The last trip was too recent: this many game minutes are left.
    TooSoon { minutes: u32 },
    /// The game cannot tell the time, so the cooldown cannot be checked.
    NoClock,
    /// The fare could not be charged.
    ChargeFailed,
    /// The game did not move the player.
    GameRefused,
    /// The game is still moving the player for the mod.
    Moving,
}

/// The fare, never above [`MAX_TRAVEL_COST`] and never negative.
pub fn cost(options: &Options) -> i64 {
    options.fast_travel_cost.clamp(0, MAX_TRAVEL_COST)
}

/// Game minutes left before the next trip (0: now). `last` and `now` are
/// [`super::calendar::Clock::minute_index`] values.
pub fn cooldown_left(options: &Options, last: Option<i64>, now: i64) -> u32 {
    let cooldown = i64::from(
        options
            .fast_travel_cooldown_minutes
            .min(MAX_TRAVEL_COOLDOWN),
    );
    match last {
        Some(last) if cooldown > 0 && now >= last => {
            (cooldown - now.saturating_sub(last)).clamp(0, cooldown) as u32
        }
        _ => 0,
    }
}

/// Whole metres between two points (`None` if either is not finite).
pub fn metres(a: [f32; 3], b: [f32; 3]) -> Option<u32> {
    let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    d.is_finite().then(|| d.round().min(u32::MAX as f32) as u32)
}

/// The controller's trips against the fake game.
#[cfg(test)]
mod flow {
    use super::*;
    use crate::core::calendar::GameDate;
    use crate::core::catalog;
    use crate::core::controller::tests::{controller, FakeHost};
    use crate::core::controller::Controller;
    use crate::core::economy;
    use crate::core::state::{Payment, Viewing};

    const VILLA_DOOR: [f32; 3] = [-300.0, 395.0, 55.0];
    const PENTHOUSE_DOOR: [f32; 3] = [14.0, 27.0, 3.0];
    /// Far from every made-up house.
    const STREET: [f32; 3] = [600.0, 600.0, 0.0];

    /// Owns the villa (given a made-up door spot) and rents the penthouse; stands in the street.
    fn two_homes() -> (Controller, FakeHost) {
        let mut c = controller(None);
        let text = catalog::SAMPLE.replace(
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\n",
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\ndoor -300.0 395.0 55.0\n",
        );
        c.catalog = catalog::parse(&text).0;
        let mut h = FakeHost::new();
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        c.rent(&mut h, "penthouse_02").unwrap();
        h.position = STREET;
        h.notes.clear();
        (c, h)
    }

    #[test]
    fn a_trip_puts_the_player_at_the_door_spot_on_foot_or_in_a_vehicle() {
        let (mut c, mut h) = two_homes();
        let money = h.money;
        assert_eq!(c.travel(&mut h, "penthouse_02"), Ok(()));
        assert_eq!((h.position, h.money), (PENTHOUSE_DOOR, money));
        assert!(h
            .notes
            .last()
            .unwrap()
            .contains("travelled to Skyline Penthouse"));
        assert!(c.state.last_travel.is_some());
        h.vehicle = true;
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Ok(()),
            "a vehicle is no reason to refuse"
        );
        assert_eq!(h.travels, vec![PENTHOUSE_DOOR, VILLA_DOOR]);
        let targets = c.travel_targets(&mut h);
        assert_eq!(
            targets
                .iter()
                .map(|(id, _, m)| (id.as_str(), *m))
                .collect::<Vec<_>>(),
            vec![("villa_07", Some(0)), ("penthouse_02", Some(487))]
        );
    }

    #[test]
    fn trips_are_refused_for_every_reason_and_nothing_moves() {
        let (mut c, mut h) = two_homes();
        let (state, money) = (c.state.clone(), h.money);
        let mut expect = |c: &mut Controller, h: &mut FakeHost, id: &str, why: TravelRefusal| {
            assert_eq!(c.travel(h, id), Err(why), "{id}");
        };
        expect(&mut c, &mut h, "loft_01", TravelRefusal::NotHeld);
        expect(&mut c, &mut h, "nowhere", TravelRefusal::NotHeld);
        c.options.fast_travel_enabled = false;
        expect(&mut c, &mut h, "penthouse_02", TravelRefusal::Off);
        c.options.fast_travel_enabled = true;
        h.calm = false;
        expect(&mut c, &mut h, "penthouse_02", TravelRefusal::NotCalm);
        h.calm = true;
        h.position = VILLA_DOOR;
        expect(&mut c, &mut h, "villa_07", TravelRefusal::AlreadyThere);
        h.position = STREET;
        h.interior = Some("sample_loft_room".into());
        expect(&mut c, &mut h, "penthouse_02", TravelRefusal::Inside);
        h.interior = Some("sample_penthouse_room".into());
        expect(&mut c, &mut h, "penthouse_02", TravelRefusal::AlreadyThere);
        h.interior = None;
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [0.0; 3],
        });
        expect(&mut c, &mut h, "penthouse_02", TravelRefusal::Viewing);
        c.state.viewing = None;
        assert!(h.notes.last().unwrap().contains("viewing"));
        assert!(h.travels.is_empty(), "the game was never asked");
        assert_eq!((&c.state, h.money), (&state, money));
        // a home without a door spot, and one the bank is selling
        c.catalog = catalog::parse(catalog::SAMPLE).0;
        expect(&mut c, &mut h, "villa_07", TravelRefusal::NoDoorSpot);
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        expect(&mut c, &mut h, "villa_07", TravelRefusal::NotHeld);
    }

    #[test]
    fn the_fare_is_charged_first_and_given_back_when_the_trip_fails() {
        let (mut c, mut h) = two_homes();
        c.options.fast_travel_cost = 500;
        let money = h.money;
        c.travel(&mut h, "penthouse_02").unwrap();
        assert_eq!(h.money, money - 500);
        assert!(h.notes.last().unwrap().contains("for $500"));
        // too poor: the charge fails before the game is asked to move anyone
        let mut poor = FakeHost {
            money: 499,
            position: STREET,
            ..FakeHost::new()
        };
        assert_eq!(
            c.travel(&mut poor, "villa_07"),
            Err(TravelRefusal::ChargeFailed)
        );
        assert!(poor.travels.is_empty() && poor.money == 499);
        assert!(poor.notes.last().unwrap().contains("could not be paid"));
        // the game refuses the move: the fare comes back
        h.position = STREET;
        h.refuse_travel = true;
        let (state, money) = (c.state.clone(), h.money);
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Err(TravelRefusal::GameRefused)
        );
        assert_eq!((h.money, h.position, &c.state), (money, STREET, &state));
        assert_eq!(h.travels.len(), 2, "asked once more");
        assert!(h.notes.last().unwrap().contains("could not move you"));
        // ... and if the refund fails too, the player is told
        h.refuse_credit = true;
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Err(TravelRefusal::GameRefused)
        );
        assert_eq!(h.money, money - 500);
        assert!(
            h.notes
                .iter()
                .any(|n| n.contains("$500 could not be given back yet")),
            "{:?}",
            h.notes
        );
        assert_eq!(c.state.refund_pending, 500, "kept for later");
        assert_eq!(c.state.last_travel, state.last_travel, "no trip recorded");
    }

    #[test]
    fn a_refused_refund_is_paid_by_a_later_tick_exactly_once_and_survives_a_reload() {
        let dir = std::env::temp_dir().join(format!("estates-refund-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let (two, mut h) = two_homes();
        let mut c = controller(Some(path.clone()));
        c.catalog = two.catalog.clone();
        c.state = two.state.clone();
        c.options.fast_travel_cost = 500;
        c.tick(&mut h);
        h.refuse_travel = true;
        h.refuse_credit = true;
        let money = h.money;
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Err(TravelRefusal::GameRefused)
        );
        assert_eq!((h.money, c.state.refund_pending), (money - 500, 500));
        // still refused: a tick keeps it and says nothing more
        h.notes.clear();
        c.tick(&mut h);
        assert_eq!((h.money, c.state.refund_pending), (money - 500, 500));
        assert!(h.notes.is_empty(), "{:?}", h.notes);
        // a pending refund blocks no other money step: the safe, a purchase, the bills
        h.refuse_credit = false;
        h.refuse_travel = false;
        let mut other = FakeHost {
            refuse_credit: true,
            position: h.position,
            ..FakeHost::new()
        };
        c.buy(&mut other, "loft_01", Payment::Cash).unwrap();
        other.position = c.property("loft_01").unwrap().entrance;
        c.store_cash(&mut other, Some(100)).unwrap();
        other.date = GameDate::new(2026, 6, 2).unwrap();
        let before = other.money;
        c.tick(&mut other);
        assert!(other.money < before, "the bills were charged");
        assert_eq!(c.state.refund_pending, 500);
        // the pending refund is in the file
        let mut again = controller(Some(path.clone()));
        assert_eq!(again.state.refund_pending, 500);
        again.catalog = c.catalog.clone();
        // the game accepts: paid once, never again
        let money = h.money;
        again.tick(&mut h);
        assert_eq!((h.money, again.state.refund_pending), (money + 500, 0));
        assert!(h.notes.iter().any(|n| n.contains("$500 was paid back")));
        again.tick(&mut h);
        again.tick(&mut h);
        assert_eq!(h.money, money + 500, "credited once");
        assert_eq!(controller(Some(path.clone())).state.refund_pending, 0);
        // two failed trips add up
        c.state.refund_pending = 0;
        c.options.fast_travel_cost = 500;
        let mut stuck = FakeHost {
            refuse_travel: true,
            refuse_credit: true,
            position: STREET,
            ..FakeHost::new()
        };
        let _ = c.travel(&mut stuck, "villa_07");
        let _ = c.travel(&mut stuck, "villa_07");
        assert_eq!(c.state.refund_pending, 1_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn any_interior_the_game_reports_refuses_a_trip() {
        let (mut c, mut h) = two_homes();
        h.any_interior = true;
        assert_eq!(c.travel(&mut h, "villa_07"), Err(TravelRefusal::Inside));
        assert!(h.travels.is_empty());
        assert!(h.notes.last().unwrap().contains("Go outside first"));
        h.any_interior = false;
        assert_eq!(c.travel(&mut h, "villa_07"), Ok(()));
    }

    #[test]
    fn the_cooldown_counts_game_minutes_survives_a_reload_and_ends_if_the_clock_goes_back() {
        let dir = std::env::temp_dir().join(format!("estates-travel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let (mut c, mut h) = two_homes();
        let mut c = {
            let mut fresh = controller(Some(path.clone()));
            fresh.catalog = c.catalog.clone();
            fresh.state = std::mem::replace(&mut c.state, fresh.state.clone());
            fresh
        };
        c.options.fast_travel_cooldown_minutes = 60;
        c.travel(&mut h, "penthouse_02").unwrap();
        h.position = STREET;
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Err(TravelRefusal::TooSoon { minutes: 60 })
        );
        assert!(h.notes.last().unwrap().contains("60 more game minutes"));
        h.minutes += 59;
        assert_eq!(
            c.travel(&mut h, "villa_07"),
            Err(TravelRefusal::TooSoon { minutes: 1 })
        );
        // the trip time is in the file: a reload still waits
        let mut again = controller(Some(path.clone()));
        again.catalog = c.catalog.clone();
        again.options.fast_travel_cooldown_minutes = 60;
        assert_eq!(again.state.last_travel, c.state.last_travel);
        assert_eq!(
            again.travel(&mut h, "villa_07"),
            Err(TravelRefusal::TooSoon { minutes: 1 })
        );
        h.minutes += 1;
        assert_eq!(again.travel(&mut h, "penthouse_02"), Ok(()));
        // an older game save is loaded: the clock is a day earlier, the cooldown is over
        h.position = STREET;
        h.date = GameDate::new(2026, 5, 9).unwrap();
        assert_eq!(again.travel(&mut h, "villa_07"), Ok(()));
        // without a clock the cooldown cannot be checked
        h.position = STREET;
        h.no_clock = true;
        let last = again.state.last_travel;
        assert_eq!(
            again.travel(&mut h, "penthouse_02"),
            Err(TravelRefusal::NoClock)
        );
        again.options.fast_travel_cooldown_minutes = 0;
        assert_eq!(again.travel(&mut h, "penthouse_02"), Ok(()));
        assert_eq!(again.state.last_travel, last, "no clock, no new trip time");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(cost: i64, cooldown: u32) -> Options {
        Options {
            fast_travel_cost: cost,
            fast_travel_cooldown_minutes: cooldown,
            ..Options::default()
        }
    }

    #[test]
    fn the_cooldown_counts_game_minutes_and_ends_when_the_clock_goes_back() {
        let o = with(0, 60);
        assert_eq!(cooldown_left(&o, None, 1_000), 0, "never travelled");
        assert_eq!(cooldown_left(&o, Some(1_000), 1_000), 60);
        assert_eq!(cooldown_left(&o, Some(1_000), 1_059), 1);
        assert_eq!(cooldown_left(&o, Some(1_000), 1_060), 0);
        assert_eq!(
            cooldown_left(&o, Some(1_000), 999),
            0,
            "the clock went back"
        );
        assert_eq!(
            cooldown_left(&o, Some(i64::MIN), i64::MAX),
            0,
            "no overflow"
        );
        assert_eq!(cooldown_left(&o, Some(i64::MAX), i64::MIN), 0);
        assert_eq!(cooldown_left(&with(0, 0), Some(1_000), 1_000), 0);
        assert_eq!(
            cooldown_left(&with(0, u32::MAX), Some(0), 0),
            MAX_TRAVEL_COOLDOWN,
            "a hand-made option cannot exceed a day"
        );
    }

    #[test]
    fn the_fare_stays_in_range() {
        assert_eq!(cost(&with(250, 0)), 250);
        assert_eq!(cost(&with(-5, 0)), 0);
        assert_eq!(cost(&with(i64::MAX, 0)), MAX_TRAVEL_COST);
    }

    #[test]
    fn distances_are_whole_metres() {
        assert_eq!(metres([0.0; 3], [3.0, 4.0, 0.0]), Some(5));
        assert_eq!(metres([0.0; 3], [0.4, 0.0, 0.0]), Some(0));
        assert_eq!(metres([f32::NAN, 0.0, 0.0], [0.0; 3]), None);
        assert_eq!(metres([f32::MAX, 0.0, 0.0], [-f32::MAX, 0.0, 0.0]), None);
    }
}
