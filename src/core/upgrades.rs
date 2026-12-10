//! Upgrades with levels and furnishing sets of a home the player holds.
//!
//! Five kinds of upgrade, each bought one level at a time at the home itself: an alarm (fewer
//! burglaries), security (less damage when one happens), comfort (better rest, a higher value),
//! more stash slots and more outdoor parking. A level costs a share of the catalog price; later
//! levels cost more. Nothing is ever refunded; for an owner half of what was spent counts towards
//! the value of the home when it is sold. A renter may only fit the first alarm and comfort level
//! and loses them with the lease.
//!
//! Furnishing sets are named in the catalog (`furnish NAME COST`); the game side switches the
//! matching interior entity sets on and off. Which sets the player bought and which are on is
//! kept here, so the controller can switch them on again after a load.
//!
//! The order of every purchase is the usual one: check here, the game charges, then the state
//! records it.

use super::catalog::{Property, ZoneKind, MAX_FURNISH_COST, MAX_FURNISH_SETS};

/// The kinds of upgrade, in menu order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Alarm,
    Security,
    Comfort,
    Storage,
    Parking,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Alarm,
        Kind::Security,
        Kind::Comfort,
        Kind::Storage,
        Kind::Parking,
    ];

    fn index(self) -> usize {
        match self {
            Kind::Alarm => 0,
            Kind::Security => 1,
            Kind::Comfort => 2,
            Kind::Storage => 3,
            Kind::Parking => 4,
        }
    }

    /// The highest level.
    pub fn max_level(self) -> u8 {
        match self {
            Kind::Parking => 2,
            _ => 3,
        }
    }

    /// The highest level a renter may fit (0: none).
    pub fn renter_max(self) -> u8 {
        match self {
            Kind::Alarm | Kind::Comfort => 1,
            _ => 0,
        }
    }

    /// The first level's price in per cent of the catalog price.
    pub fn first_level_percent(self) -> i64 {
        match self {
            Kind::Alarm | Kind::Storage => 1,
            Kind::Security | Kind::Parking => 2,
            Kind::Comfort => 3,
        }
    }

    /// The word used in the save file.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Alarm => "alarm",
            Kind::Security => "security",
            Kind::Comfort => "comfort",
            Kind::Storage => "storage",
            Kind::Parking => "parking",
        }
    }
}

/// The level of every kind (index by [`Kind`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Levels([u8; 5]);

impl Levels {
    pub fn get(&self, kind: Kind) -> u8 {
        self.0[kind.index()]
    }

    /// Sets a level, at most the kind's highest.
    pub fn set(&mut self, kind: Kind, level: u8) {
        self.0[kind.index()] = level.min(kind.max_level());
    }

    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|l| *l == 0)
    }
}

/// The most money the save file keeps as spent on one home's upgrades.
pub const MAX_SPENT: i64 = 1_000_000_000_000;
/// No single upgrade level costs more than this (agent's call).
pub const MAX_UPGRADE_COST: i64 = 100_000_000;
/// No upgrade level costs less than this, so every purchase is a real charge.
pub const MIN_UPGRADE_COST: i64 = 1;
/// The range of the `upgrade_cost_percent` option.
pub const COST_PERCENT_RANGE: std::ops::RangeInclusive<u32> = 10..=300;
/// Stash slots added at level 1, 2 and 3 (totals, not steps).
pub const STORAGE_SLOTS: [u32; 4] = [0, 4, 8, 16];
/// Outdoor parking places added at level 1 and 2 (totals).
pub const PARKING_PLACES: [u32; 3] = [0, 2, 4];
/// Value bonus of comfort, per cent of the catalog price per level (agent's call).
pub const COMFORT_VALUE_PERCENT: i64 = 1;

/// What one home has had done: upgrade levels, money spent on them, furnishing sets bought and
/// the ones that are switched on. Kept only while the home is held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Improvements {
    pub id: String,
    pub levels: Levels,
    /// Money spent on upgrade levels (not furnishing), at most [`MAX_SPENT`].
    pub spent: i64,
    /// Furnishing sets bought, in the order bought.
    pub sets: Vec<String>,
    /// The bought sets that are switched on.
    pub active: Vec<String>,
}

impl Improvements {
    pub fn is_empty(&self) -> bool {
        self.levels.is_zero() && self.spent == 0 && self.sets.is_empty() && self.active.is_empty()
    }
}

/// Why an upgrade or a furnishing step is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpgradeRefusal {
    /// Switched off in the options (or the mod is paused).
    Off,
    /// Viewing a property.
    Viewing,
    /// The property is not a home the player owns or rents (or the bank is selling it).
    NotHeld,
    /// The player is not at that home.
    NotAtHome,
    /// The kind is at its highest level already.
    MaxLevel,
    /// A renter may not fit this (only the first alarm and comfort level).
    RentersLimit,
    /// The home cannot take it: no stash (`storage 0`) or no outdoor parking zone.
    NotPossibleHere,
    NotEnoughMoney {
        needed: i64,
        available: i64,
    },
    /// The game did not take the money; nothing changed.
    ChargeFailed,
    /// The catalog names no such furnishing set for this home.
    UnknownSet,
    /// The set is bought already.
    SetOwned,
    /// The set must be bought first.
    SetNotOwned,
    /// The home has the most furnishing sets it can keep.
    TooManySets,
    /// The game did not switch the set; nothing changed.
    GameRefused,
}

/// What the next level of `kind` costs at a home with this catalog price (`None`: at the highest
/// level already). Level 1 costs the kind's share, level 2 one and a half times, level 3 twice
/// that, all scaled by `cost_percent` (clamped to [`COST_PERCENT_RANGE`]) and kept between
/// [`MIN_UPGRADE_COST`] and [`MAX_UPGRADE_COST`].
pub fn level_cost(base_price: i64, kind: Kind, current: u8, cost_percent: u32) -> Option<i64> {
    let next = current.checked_add(1).filter(|n| *n <= kind.max_level())?;
    // in halves: 2 (x1), 3 (x1.5), 4 (x2)
    let halves = i128::from(next) + 1;
    let pct =
        i128::from(cost_percent.clamp(*COST_PERCENT_RANGE.start(), *COST_PERCENT_RANGE.end()));
    let raw = i128::from(base_price.max(0)) * i128::from(kind.first_level_percent()) * halves * pct
        / (100 * 2 * 100);
    Some(raw.clamp(i128::from(MIN_UPGRADE_COST), i128::from(MAX_UPGRADE_COST)) as i64)
}

/// Stash slots the storage level adds (none to a home without a stash).
pub fn storage_bonus(p: &Property, level: u8) -> u32 {
    if p.storage_slots == 0 {
        return 0;
    }
    STORAGE_SLOTS[usize::from(level.min(3))]
}

/// Places the parking level adds to the first outdoor zone (none without one).
pub fn parking_bonus(p: &Property, level: u8) -> u32 {
    if !has_outdoor_zone(p) {
        return 0;
    }
    PARKING_PLACES[usize::from(level.min(2))]
}

pub fn has_outdoor_zone(p: &Property) -> bool {
    p.zones.iter().any(|z| z.kind == ZoneKind::Outdoor)
}

/// The share of a burglary's damage (cash and condition) left with this security level, in
/// quarters: 4 (all) at level 0 down to 1 at level 3 (agent's call: a quarter less per level).
pub fn damage_quarters(security: u8) -> i64 {
    4 - i64::from(security.min(3))
}

/// The rest level of a home with this comfort level: one more at comfort 3, never above 3.
pub fn rest_with_comfort(rest: u8, comfort: u8) -> u8 {
    if comfort >= 3 {
        rest.saturating_add(1).min(3)
    } else {
        rest.min(3)
    }
}

/// What the upgrades add to an owner's sale value: half of what was spent, plus the comfort
/// bonus (a per cent of the catalog price per level), but never more than was spent, so buying
/// and selling upgrades cannot make money at any cost option. Never negative.
pub fn value_bonus(base_price: i64, imp: &Improvements) -> i64 {
    let half = i128::from(imp.spent.clamp(0, MAX_SPENT)) / 2;
    let comfort = i128::from(base_price.max(0))
        * i128::from(COMFORT_VALUE_PERCENT)
        * i128::from(imp.levels.get(Kind::Comfort))
        / 100;
    let spent = i128::from(imp.spent.clamp(0, MAX_SPENT));
    (half + comfort).clamp(0, spent) as i64
}

/// Checks the next level for a home (`renter`: leased, not owned). Returns the new level.
pub fn check_level(
    p: &Property,
    levels: &Levels,
    kind: Kind,
    renter: bool,
) -> Result<u8, UpgradeRefusal> {
    let now = levels.get(kind);
    if now >= kind.max_level() {
        return Err(UpgradeRefusal::MaxLevel);
    }
    if renter && now >= kind.renter_max() {
        return Err(UpgradeRefusal::RentersLimit);
    }
    let possible = match kind {
        Kind::Storage => p.storage_slots > 0,
        Kind::Parking => has_outdoor_zone(p),
        _ => true,
    };
    if !possible {
        return Err(UpgradeRefusal::NotPossibleHere);
    }
    Ok(now + 1)
}

/// The catalog price of a furnishing set of the property (`None`: not one of its sets).
pub fn set_cost(p: &Property, set: &str) -> Option<i64> {
    p.furnish
        .iter()
        .find(|f| f.name == set)
        .map(|f| f.cost.clamp(0, MAX_FURNISH_COST))
}

/// The cost of a furnishing set that may be bought now.
pub fn check_buy_set(p: &Property, imp: &Improvements, set: &str) -> Result<i64, UpgradeRefusal> {
    let cost = set_cost(p, set).ok_or(UpgradeRefusal::UnknownSet)?;
    if imp.sets.iter().any(|s| s == set) {
        return Err(UpgradeRefusal::SetOwned);
    }
    // a saved list can still hold sets the catalog no longer names
    if imp.sets.len() >= MAX_FURNISH_SETS {
        return Err(UpgradeRefusal::TooManySets);
    }
    Ok(cost)
}

/// A set may be switched when the catalog still names it and it was bought.
pub fn check_switch_set(p: &Property, imp: &Improvements, set: &str) -> Result<(), UpgradeRefusal> {
    set_cost(p, set).ok_or(UpgradeRefusal::UnknownSet)?;
    if !imp.sets.iter().any(|s| s == set) {
        return Err(UpgradeRefusal::SetNotOwned);
    }
    Ok(())
}

/// The controller's upgrades and furnishing against the fake game.
#[cfg(test)]
mod flow {
    use super::*;
    use crate::core::controller::tests::{controller, FakeHost};
    use crate::core::controller::Controller;
    use crate::core::events::{self, Context, Event};
    use crate::core::options::EventSwitches;
    use crate::core::rest::RestTarget;
    use crate::core::state::{Payment, Viewing};

    /// Owns the villa (made-up price $4,800,000, two furnishing sets) and stands at its entrance.
    fn villa_owner() -> (Controller, FakeHost) {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = c.property("villa_07").unwrap().entrance;
        h.notes.clear();
        (c, h)
    }

    #[test]
    fn an_owner_buys_levels_at_home_and_pays_first() {
        let (mut c, mut h) = villa_owner();
        let money = h.money;
        assert_eq!(c.upgrade_level(&mut h, "villa_07", Kind::Alarm), Ok(1));
        assert_eq!(money - h.money, 48_000, "1 percent of the price");
        assert_eq!(c.upgrade_level(&mut h, "villa_07", Kind::Alarm), Ok(2));
        assert_eq!(c.upgrade_level(&mut h, "villa_07", Kind::Alarm), Ok(3));
        assert_eq!(money - h.money, 48_000 + 72_000 + 96_000, "x1.5 and x2");
        assert_eq!(
            c.upgrade_level(&mut h, "villa_07", Kind::Alarm),
            Err(UpgradeRefusal::MaxLevel)
        );
        assert_eq!(money - h.money, 216_000, "nothing charged at the top");
        let imp = c.state.improvements("villa_07").unwrap();
        assert_eq!((imp.levels.get(Kind::Alarm), imp.spent), (3, 216_000));
        assert!(h.notes[0].contains("Alarm level 1 fitted"), "{:?}", h.notes);
        assert!(h.saves >= 3, "every purchase asks the game to save");
    }

    #[test]
    fn refusals_change_nothing_and_say_why() {
        let (mut c, mut h) = villa_owner();
        let check = |c: &mut Controller, h: &mut FakeHost, want: UpgradeRefusal, text: &str| {
            let (state, money) = (c.state.clone(), h.money);
            assert_eq!(c.upgrade_level(h, "villa_07", Kind::Comfort), Err(want));
            assert_eq!((&c.state, h.money), (&state, money));
            assert!(h.notes.last().unwrap().contains(text), "{:?}", h.notes);
        };
        h.refuse_charge = true;
        check(
            &mut c,
            &mut h,
            UpgradeRefusal::ChargeFailed,
            "nothing changed",
        );
        h.refuse_charge = false;
        h.money = 100;
        check(
            &mut c,
            &mut h,
            UpgradeRefusal::NotEnoughMoney {
                needed: 144_000,
                available: 100,
            },
            "Not enough money",
        );
        h.money = 10_000_000;
        h.position = [5000.0, 5000.0, 0.0];
        check(&mut c, &mut h, UpgradeRefusal::NotAtHome, "Go to that home");
        h.position = c.property("villa_07").unwrap().entrance;
        c.state.viewing = Some(Viewing {
            id: "loft_01".into(),
            door: [0.0; 3],
        });
        check(&mut c, &mut h, UpgradeRefusal::Viewing, "viewing");
        c.state.viewing = None;
        c.options.upgrades_enabled = false;
        check(&mut c, &mut h, UpgradeRefusal::Off, "switched off");
        c.options.upgrades_enabled = true;
        assert_eq!(
            c.upgrade_level(&mut h, "loft_01", Kind::Alarm),
            Err(UpgradeRefusal::NotHeld)
        );
        // a home the bank is selling is no home any more
        c.state.owned[0].arrears = crate::core::economy::GRACE_MONTHS + 1;
        check(&mut c, &mut h, UpgradeRefusal::NotHeld, "own or rent");
    }

    #[test]
    fn the_cost_option_scales_the_price() {
        let (mut c, mut h) = villa_owner();
        c.options.upgrade_cost_percent = 10;
        let money = h.money;
        c.upgrade_level(&mut h, "villa_07", Kind::Comfort).unwrap();
        assert_eq!(money - h.money, 14_400, "3 percent at a tenth");
        // a value set by hand beyond the range is clamped
        c.options.upgrade_cost_percent = 100_000;
        let money = h.money;
        c.upgrade_level(&mut h, "villa_07", Kind::Comfort).unwrap();
        assert_eq!(money - h.money, 4_800_000 * 3 / 100 * 3 / 2 * 3);
    }

    #[test]
    fn a_renter_fits_only_the_first_alarm_and_comfort_and_loses_them_with_the_lease() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.rent(&mut h, "bungalow_03").unwrap();
        h.position = c.property("bungalow_03").unwrap().entrance;
        assert_eq!(c.upgrade_level(&mut h, "bungalow_03", Kind::Alarm), Ok(1));
        assert_eq!(c.upgrade_level(&mut h, "bungalow_03", Kind::Comfort), Ok(1));
        let money = h.money;
        for k in [
            Kind::Alarm,
            Kind::Comfort,
            Kind::Security,
            Kind::Storage,
            Kind::Parking,
        ] {
            assert_eq!(
                c.upgrade_level(&mut h, "bungalow_03", k),
                Err(UpgradeRefusal::RentersLimit),
                "{k:?}"
            );
        }
        assert_eq!(h.money, money);
        assert!(h.notes.last().unwrap().contains("renter"));
        c.end_lease(&mut h, "bungalow_03").unwrap();
        assert!(
            c.state.improvements("bungalow_03").is_none(),
            "lost, not refunded"
        );
        assert_eq!(
            h.money,
            money + c_deposit(&c, "bungalow_03"),
            "only the deposit"
        );
        c.rent(&mut h, "bungalow_03").unwrap();
        assert_eq!(
            c.state.level("bungalow_03", Kind::Alarm),
            0,
            "a new lease starts bare"
        );
    }

    /// The deposit the bungalow's lease returned (its rent never changed here).
    fn c_deposit(_c: &Controller, _id: &str) -> i64 {
        // rent 3,750 a month (0.30 percent of $1,250,000), two months
        7_500
    }

    #[test]
    fn a_renters_levels_beyond_the_limit_do_not_count() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.rent(&mut h, "bungalow_03").unwrap();
        // a hand-edited or old file claims more than a renter may have
        c.state.with_improvements("bungalow_03", |i| {
            i.levels.set(Kind::Alarm, 3);
            i.levels.set(Kind::Storage, 3);
        });
        assert_eq!(c.state.level("bungalow_03", Kind::Alarm), 1);
        assert_eq!(c.state.level("bungalow_03", Kind::Storage), 0);
        assert_eq!(c.state.stash_capacity(&c.catalog, "bungalow_03").slots, 60);
    }

    #[test]
    fn storage_parking_and_comfort_take_effect() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "bungalow_03", Payment::Cash).unwrap();
        h.position = c.property("bungalow_03").unwrap().entrance;
        for _ in 0..3 {
            c.upgrade_level(&mut h, "bungalow_03", Kind::Storage)
                .unwrap();
        }
        assert_eq!(
            c.state.stash_capacity(&c.catalog, "bungalow_03").slots,
            60 + 16
        );
        for _ in 0..2 {
            c.upgrade_level(&mut h, "bungalow_03", Kind::Parking)
                .unwrap();
        }
        assert_eq!(c.state.parking_bonus(&c.catalog, "bungalow_03"), 4);
        // the bungalow rests at level 2 (by price); comfort 3 makes it 3
        for _ in 0..3 {
            c.upgrade_level(&mut h, "bungalow_03", Kind::Comfort)
                .unwrap();
        }
        assert_eq!(c.state.rest_level(&c.catalog, "bungalow_03"), 3);
        c.rest(&mut h, RestTarget::Hours(1)).unwrap();
        assert_eq!(h.rests, vec![3]);
        // the stash never exceeds the cap
        let mut big = c.catalog.get("bungalow_03").unwrap().clone();
        big.storage_slots = crate::core::catalog::MAX_STORAGE_SLOTS;
        assert_eq!(storage_bonus(&big, 3), 16);
        c.catalog.properties.iter_mut().for_each(|p| {
            if p.id == "bungalow_03" {
                p.storage_slots = crate::core::catalog::MAX_STORAGE_SLOTS;
            }
        });
        assert_eq!(
            c.state.stash_capacity(&c.catalog, "bungalow_03").slots,
            crate::core::catalog::MAX_STORAGE_SLOTS
        );
    }

    #[test]
    fn the_alarm_lowers_the_chance_and_security_the_damage() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "fixer_09", Payment::Cash).unwrap();
        c.options.events = EventSwitches::ALL;
        let burglaries = |c: &Controller| -> Vec<(u32, i64)> {
            (0..3000)
                .flat_map(|m| {
                    events::roll_month(
                        &c.state,
                        &c.catalog,
                        &c.options,
                        m,
                        &Context::default(),
                        &[],
                    )
                })
                .filter_map(|e| match e {
                    Event::Burglary { severity, loss, .. } => Some((severity, loss)),
                    _ => None,
                })
                .collect()
        };
        let plain = burglaries(&c);
        c.state
            .with_improvements("fixer_09", |i| i.levels.set(Kind::Security, 3));
        let secured = burglaries(&c);
        assert_eq!(
            plain.len(),
            secured.len(),
            "security does not change the chance"
        );
        for ((s1, a), (s2, b)) in plain.iter().zip(&secured) {
            assert_eq!(s1, s2, "nor how bad it is");
            assert_eq!(*b, a / 4 + a % 4 / 4, "a quarter of the loss is left");
        }
        // the condition damage shrinks the same way
        let before = c.state.owned("fixer_09").unwrap().condition;
        events::apply(
            &mut c.state,
            &Event::Burglary {
                id: "fixer_09".into(),
                severity: 2,
                loss: 0,
            },
        );
        assert_eq!(before - c.state.owned("fixer_09").unwrap().condition, 25);
        c.state.with_improvements("fixer_09", |i| {
            i.levels.set(Kind::Security, 0);
            i.levels.set(Kind::Alarm, 3);
        });
        let alarmed = burglaries(&c);
        assert!(
            plain.len() > alarmed.len() * 3,
            "{} vs {}",
            plain.len(),
            alarmed.len()
        );
    }

    #[test]
    fn eviction_with_upgrades_furnishing_and_a_stash_keeps_the_goods_and_drops_the_rest() {
        let (mut c, mut h) = villa_owner();
        c.upgrade_level(&mut h, "villa_07", Kind::Storage).unwrap();
        c.buy_furnishing(&mut h, "villa_07", "set_modern").unwrap();
        h.inventory = vec![("item_a".into(), 3)];
        c.store_item(&mut h, "item_a", 3).unwrap();
        c.store_cash(&mut h, Some(1_000)).unwrap();
        c.tick(&mut h);
        // four missed months: the bank sells it
        h.refuse_charge = true;
        for month in 6..=9 {
            h.date = crate::core::calendar::GameDate::new(2026, month, 2).unwrap();
            c.tick(&mut h);
        }
        assert!(c.state.owned.is_empty(), "sold by the bank");
        assert!(
            c.state.improvements.is_empty(),
            "upgrades stay with the house"
        );
        assert_eq!(c.state.custody.count("item_a"), 3);
        assert_eq!(c.state.custody.cash, 1_000);
        assert!(
            h.furnishing
                .iter()
                .any(|(p, s, on, _)| p == "villa_07" && s == "set_modern" && !on),
            "the set is switched off: {:?}",
            h.furnishing
        );
    }

    #[test]
    fn furnishing_is_bought_switched_and_refusals_change_nothing() {
        let (mut c, mut h) = villa_owner();
        let money = h.money;
        c.buy_furnishing(&mut h, "villa_07", "set_modern").unwrap();
        assert_eq!(money - h.money, 25_000);
        let imp = c.state.improvements("villa_07").unwrap().clone();
        assert_eq!(
            (imp.sets.clone(), imp.active.clone()),
            (
                vec!["set_modern".to_string()],
                vec!["set_modern".to_string()]
            )
        );
        assert_eq!(imp.spent, 0, "furnishing is not upgrade spend");
        assert_eq!(
            c.buy_furnishing(&mut h, "villa_07", "set_modern"),
            Err(UpgradeRefusal::SetOwned)
        );
        assert_eq!(
            c.buy_furnishing(&mut h, "villa_07", "set_gold"),
            Err(UpgradeRefusal::UnknownSet)
        );
        assert_eq!(
            c.switch_furnishing(&mut h, "villa_07", "set_classic", true),
            Err(UpgradeRefusal::SetNotOwned)
        );
        // a refused charge: not bought, nothing switched
        h.refuse_charge = true;
        let calls = h.furnishing.len();
        assert_eq!(
            c.buy_furnishing(&mut h, "villa_07", "set_classic"),
            Err(UpgradeRefusal::ChargeFailed)
        );
        assert_eq!(h.furnishing.len(), calls);
        h.refuse_charge = false;
        // switching off; a refused switch keeps the state
        c.switch_furnishing(&mut h, "villa_07", "set_modern", false)
            .unwrap();
        assert!(c.state.improvements("villa_07").unwrap().active.is_empty());
        h.refuse_furnish = true;
        assert_eq!(
            c.switch_furnishing(&mut h, "villa_07", "set_modern", true),
            Err(UpgradeRefusal::GameRefused)
        );
        assert!(c.state.improvements("villa_07").unwrap().active.is_empty());
        // bought while the game cannot set it up: kept, switched off, said so
        let money = h.money;
        c.buy_furnishing(&mut h, "villa_07", "set_classic").unwrap();
        assert_eq!(money - h.money, 40_000);
        let imp = c.state.improvements("villa_07").unwrap();
        assert!(imp.sets.contains(&"set_classic".to_string()) && imp.active.is_empty());
        assert!(h.notes.last().unwrap().contains("could not set it up"));
        // away from home nothing can be switched
        h.refuse_furnish = false;
        h.position = [5000.0, 5000.0, 0.0];
        assert_eq!(
            c.switch_furnishing(&mut h, "villa_07", "set_classic", true),
            Err(UpgradeRefusal::NotAtHome)
        );
    }

    #[test]
    fn active_sets_are_set_up_after_a_load_and_on_arrival_and_a_refusal_is_told_once() {
        let d = std::env::temp_dir().join(format!("estates-furnish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("estates-state.txt");
        let mut c = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = c.property("villa_07").unwrap().entrance;
        c.buy_furnishing(&mut h, "villa_07", "set_modern").unwrap();
        // a new start reads the file and sets the set up again
        let mut again = controller(Some(path.clone()));
        let mut h2 = FakeHost::new();
        again.restore_after_load(&mut h2);
        assert_eq!(
            h2.furnishing,
            vec![("villa_07".into(), "set_modern".into(), true, true)]
        );
        // arriving at the home sets it up once more, standing there does not repeat it
        h2.position = again.property("villa_07").unwrap().entrance;
        again.tick(&mut h2);
        again.tick(&mut h2);
        assert_eq!(h2.furnishing.len(), 2);
        // the game refuses: the set stays on in the state, the player is told once
        h2.refuse_furnish = true;
        h2.position = [5000.0, 5000.0, 0.0];
        again.tick(&mut h2);
        for _ in 0..2 {
            h2.position = again.property("villa_07").unwrap().entrance;
            again.tick(&mut h2);
            h2.position = [5000.0, 5000.0, 0.0];
            again.tick(&mut h2);
        }
        let told = h2
            .notes
            .iter()
            .filter(|n| n.contains("could not be set up"))
            .count();
        assert_eq!(told, 1, "{:?}", h2.notes);
        assert_eq!(
            again.state.improvements("villa_07").unwrap().active,
            vec!["set_modern".to_string()]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sets_the_catalog_dropped_are_not_set_up_and_not_reported() {
        let (mut c, mut h) = villa_owner();
        c.buy_furnishing(&mut h, "villa_07", "set_modern").unwrap();
        c.buy_furnishing(&mut h, "villa_07", "set_classic").unwrap();
        let i = c
            .catalog
            .properties
            .iter()
            .position(|p| p.id == "villa_07")
            .unwrap();
        c.catalog.properties[i]
            .furnish
            .retain(|f| f.name != "set_modern");
        h.furnishing.clear();
        c.restore_after_load(&mut h);
        assert_eq!(
            h.furnishing,
            vec![("villa_07".into(), "set_classic".into(), true, true)],
            "only the set the catalog still names"
        );
        // all named sets gone: nothing is tried, nothing is said, even on arrival
        c.catalog.properties[i].furnish.clear();
        h.furnishing.clear();
        h.refuse_furnish = true;
        h.position = [5000.0, 5000.0, 0.0];
        c.tick(&mut h);
        c.restore_after_load(&mut h);
        h.position = c.property("villa_07").unwrap().entrance;
        c.tick(&mut h);
        assert!(h.furnishing.is_empty(), "{:?}", h.furnishing);
        assert!(!h.notes.iter().any(|n| n.contains("could not be set up")));
        // the state still remembers both, in case the catalog names them again
        assert_eq!(c.state.improvements("villa_07").unwrap().active.len(), 2);
    }

    #[test]
    fn the_upgrade_and_furnishing_pages_show_levels_prices_and_sets() {
        use crate::core::menu::{Key, Menu};
        let (mut c, mut h) = villa_owner();
        let mut m = Menu::default();
        let select = |m: &mut Menu, c: &mut Controller, h: &mut FakeHost, part: &str| {
            let s = m.screen(c, h);
            let at = s
                .lines
                .iter()
                .position(|l| l.text.contains(part))
                .unwrap_or_else(|| panic!("no '{part}' in {:?}", s.lines));
            while m.screen(c, h).lines.iter().position(|l| l.selected) != Some(at) {
                m.press(Key::Down, c, h);
            }
            m.press(Key::Select, c, h);
        };
        let texts = |m: &Menu, c: &Controller, h: &mut FakeHost| {
            m.screen(c, h)
                .lines
                .iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
        };
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Hillside Villa");
        select(&mut m, &mut c, &mut h, "Upgrades");
        assert_eq!(
            texts(&m, &c, &mut h),
            vec![
                "Alarm 0/3 - $48,000: fewer burglaries",
                "Security 0/3 - $96,000: less burglary damage",
                "Comfort 0/3 - $144,000: higher value",
                "Storage 0/3 - $48,000: 4 more stash slots",
                "Parking 0/2 - $96,000: 2 more outdoor places",
                "Back"
            ]
        );
        select(&mut m, &mut c, &mut h, "Parking 0/2");
        select(&mut m, &mut c, &mut h, "Parking 1/2");
        assert!(texts(&m, &c, &mut h).contains(&"Parking 2/2 (highest level)".to_string()));
        m.press(Key::Back, &mut c, &mut h);
        let detail = texts(&m, &c, &mut h).join("|");
        assert!(
            detail.contains("Outdoor parking 0 of 10"),
            "6 plus 4: {detail}"
        );
        select(&mut m, &mut c, &mut h, "Furnishing");
        assert_eq!(
            texts(&m, &c, &mut h),
            vec!["set_modern - $25,000", "set_classic - $40,000", "Back"]
        );
        select(&mut m, &mut c, &mut h, "set_modern");
        select(&mut m, &mut c, &mut h, "set_modern (on)");
        assert_eq!(
            texts(&m, &c, &mut h),
            vec!["set_modern (off)", "set_classic - $40,000", "Back"]
        );
        c.options.language = crate::core::text::Lang::De;
        assert_eq!(texts(&m, &c, &mut h)[0], "set_modern (aus)");
        m.press(Key::Back, &mut c, &mut h);
        select(&mut m, &mut c, &mut h, "Ausbauten");
        assert!(texts(&m, &c, &mut h)[0].starts_with("Alarmanlage 0/3"));
        // a renter sees the limits
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.rent(&mut h, "bungalow_03").unwrap();
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Ocean View Bungalow (rented)");
        let s = texts(&m, &c, &mut h).join("|");
        assert!(!s.contains("Furnishing"), "the bungalow has no sets: {s}");
        select(&mut m, &mut c, &mut h, "Upgrades");
        let s = texts(&m, &c, &mut h).join("|");
        assert!(
            s.contains("Security 0/3 (owners only)")
                && s.contains("Comfort 0/3 - $37,500: no effect while renting"),
            "{s}"
        );
        c.options.upgrades_enabled = false;
        m.press(Key::Back, &mut c, &mut h);
        assert!(!texts(&m, &c, &mut h).join("|").contains("Upgrades"));
    }

    #[test]
    fn old_style_upgrades_still_protect() {
        let (mut c, mut h) = villa_owner();
        c.upgrade(&mut h, "villa_07", "storage_extension").unwrap();
        assert_eq!(c.state.stash_capacity(&c.catalog, "villa_07").slots, 160);
        c.upgrade_level(&mut h, "villa_07", Kind::Storage).unwrap();
        assert_eq!(c.state.stash_capacity(&c.catalog, "villa_07").slots, 164);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::catalog::{self, FurnishSet};

    fn property(id: &str) -> Property {
        let (c, notes) = catalog::parse(catalog::SAMPLE);
        assert!(notes.is_empty(), "{notes:?}");
        c.get(id).unwrap().clone()
    }

    #[test]
    fn levels_cost_a_share_of_the_price_and_rise() {
        // a made-up $1,000,000 home at the default 100 percent
        let cost = |kind, level| level_cost(1_000_000, kind, level, 100);
        assert_eq!(cost(Kind::Alarm, 0), Some(10_000));
        assert_eq!(cost(Kind::Alarm, 1), Some(15_000));
        assert_eq!(cost(Kind::Alarm, 2), Some(20_000));
        assert_eq!(cost(Kind::Alarm, 3), None, "at the top");
        assert_eq!(cost(Kind::Security, 0), Some(20_000));
        assert_eq!(cost(Kind::Comfort, 0), Some(30_000));
        assert_eq!(cost(Kind::Storage, 2), Some(20_000));
        assert_eq!(cost(Kind::Parking, 1), Some(30_000));
        assert_eq!(cost(Kind::Parking, 2), None, "parking has two levels");
        assert_eq!(cost(Kind::Comfort, 255), None);
    }

    #[test]
    fn the_cost_option_scales_and_every_cost_is_capped() {
        assert_eq!(level_cost(1_000_000, Kind::Alarm, 0, 10), Some(1_000));
        assert_eq!(level_cost(1_000_000, Kind::Alarm, 0, 300), Some(30_000));
        // out-of-range options are clamped, not trusted
        assert_eq!(level_cost(1_000_000, Kind::Alarm, 0, 0), Some(1_000));
        assert_eq!(
            level_cost(1_000_000, Kind::Alarm, 0, u32::MAX),
            Some(30_000)
        );
        // huge or broken prices never overflow and stay in bounds
        assert_eq!(
            level_cost(i64::MAX, Kind::Comfort, 2, 300),
            Some(MAX_UPGRADE_COST)
        );
        assert_eq!(
            level_cost(catalog::MAX_PRICE, Kind::Alarm, 0, 100),
            Some(MAX_UPGRADE_COST)
        );
        assert_eq!(level_cost(-5, Kind::Alarm, 0, 100), Some(MIN_UPGRADE_COST));
        assert_eq!(level_cost(1, Kind::Alarm, 0, 100), Some(MIN_UPGRADE_COST));
    }

    #[test]
    fn renters_get_only_the_first_alarm_and_comfort_level() {
        let p = property("bungalow_03");
        let mut l = Levels::default();
        assert_eq!(check_level(&p, &l, Kind::Alarm, true), Ok(1));
        assert_eq!(check_level(&p, &l, Kind::Comfort, true), Ok(1));
        for k in [Kind::Security, Kind::Storage, Kind::Parking] {
            assert_eq!(
                check_level(&p, &l, k, true),
                Err(UpgradeRefusal::RentersLimit)
            );
            assert_eq!(check_level(&p, &l, k, false), Ok(1));
        }
        l.set(Kind::Alarm, 1);
        assert_eq!(
            check_level(&p, &l, Kind::Alarm, true),
            Err(UpgradeRefusal::RentersLimit)
        );
        assert_eq!(check_level(&p, &l, Kind::Alarm, false), Ok(2));
        l.set(Kind::Alarm, 200);
        assert_eq!(l.get(Kind::Alarm), 3, "set is capped");
        assert_eq!(
            check_level(&p, &l, Kind::Alarm, false),
            Err(UpgradeRefusal::MaxLevel)
        );
    }

    #[test]
    fn storage_and_parking_need_a_stash_and_an_outdoor_zone() {
        let loft = property("loft_01"); // no zones
        let l = Levels::default();
        assert_eq!(
            check_level(&loft, &l, Kind::Parking, false),
            Err(UpgradeRefusal::NotPossibleHere)
        );
        assert_eq!(parking_bonus(&loft, 2), 0);
        let mut bare = loft.clone();
        bare.storage_slots = 0;
        assert_eq!(
            check_level(&bare, &l, Kind::Storage, false),
            Err(UpgradeRefusal::NotPossibleHere)
        );
        assert_eq!(storage_bonus(&bare, 3), 0);
        assert_eq!(
            [0, 1, 2, 3, 9].map(|lv| storage_bonus(&loft, lv)),
            [0, 4, 8, 16, 16]
        );
        let bungalow = property("bungalow_03");
        assert_eq!(
            [0, 1, 2, 7].map(|lv| parking_bonus(&bungalow, lv)),
            [0, 2, 4, 4]
        );
    }

    #[test]
    fn effects_of_security_comfort_and_the_value_bonus() {
        assert_eq!([0, 1, 2, 3, 9].map(damage_quarters), [4, 3, 2, 1, 1]);
        assert_eq!(rest_with_comfort(2, 2), 2);
        assert_eq!(rest_with_comfort(2, 3), 3);
        assert_eq!(rest_with_comfort(3, 3), 3, "never above 3");
        assert_eq!(rest_with_comfort(0, 3), 1);
        let mut imp = Improvements {
            spent: 30_000,
            ..Improvements::default()
        };
        assert_eq!(value_bonus(1_000_000, &imp), 15_000);
        imp.levels.set(Kind::Comfort, 2);
        assert_eq!(
            value_bonus(1_000_000, &imp),
            30_000,
            "capped at the spend, not 35,000"
        );
        imp.spent = 100_000;
        assert_eq!(value_bonus(1_000_000, &imp), 50_000 + 20_000);
        imp.spent = i64::MAX;
        assert_eq!(
            value_bonus(i64::MAX, &imp),
            MAX_SPENT,
            "capped, no overflow"
        );
        imp.spent = -7;
        imp.levels = Levels::default();
        assert_eq!(value_bonus(-1, &imp), 0, "never negative");
    }

    #[test]
    fn furnishing_sets_are_bought_once_and_switched_only_when_bought() {
        let mut p = property("loft_01");
        p.furnish = vec![
            FurnishSet {
                name: "set_a".into(),
                cost: 5_000,
            },
            FurnishSet {
                name: "set_b".into(),
                cost: 0,
            },
        ];
        let mut imp = Improvements::default();
        assert_eq!(check_buy_set(&p, &imp, "set_a"), Ok(5_000));
        assert_eq!(check_buy_set(&p, &imp, "set_b"), Ok(0), "a free set");
        assert_eq!(
            check_buy_set(&p, &imp, "nope"),
            Err(UpgradeRefusal::UnknownSet)
        );
        assert_eq!(
            check_switch_set(&p, &imp, "set_a"),
            Err(UpgradeRefusal::SetNotOwned)
        );
        imp.sets.push("set_a".into());
        assert_eq!(
            check_buy_set(&p, &imp, "set_a"),
            Err(UpgradeRefusal::SetOwned)
        );
        assert_eq!(check_switch_set(&p, &imp, "set_a"), Ok(()));
        // a set dropped from the catalog cannot be switched any more
        p.furnish.clear();
        assert_eq!(
            check_switch_set(&p, &imp, "set_a"),
            Err(UpgradeRefusal::UnknownSet)
        );
    }
}
