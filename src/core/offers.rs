//! Buyer offers for an owned home: every six game months (January and July) one owned home gets
//! an offer of 90 to 110 percent of its value, valid for 30 days. Which home and how much follow
//! from the month and the property id alone, so a reload gives the same offer and no random
//! source is needed. The player accepts it from the Sell page; otherwise it lapses.

use super::calendar::{days_from_civil, GameDate};
use super::fnv64;

/// An offer comes in months whose index is a multiple of this (January and July).
pub const EVERY_MONTHS: i64 = 6;
/// Days an offer stays open, counted from the first of its month.
pub const VALID_DAYS: i64 = 30;
/// The lowest and highest offer, per cent of the value.
pub const PERCENT_RANGE: (i64, i64) = (90, 110);
/// No offer is higher than this (the same cap as a home's value).
pub const MAX_PRICE: i64 = super::state::MAX_VALUE;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: String,
    pub price: i64,
    /// The last day it can be accepted ([`days_from_civil`]).
    pub expires: i64,
}

impl Offer {
    /// Open on `today` (a day count): until its last day. A clock that went back (an older game
    /// save) keeps it open; it still ends on its last day.
    pub fn open_on(&self, today: i64) -> bool {
        today <= self.expires
    }

    /// Lapsed: `today` is after its last day.
    pub fn lapsed_on(&self, today: i64) -> bool {
        today > self.expires
    }
}

pub fn is_offer_month(month_index: i64) -> bool {
    month_index.rem_euclid(EVERY_MONTHS) == 0
}

/// The offer of a month for one of `homes` (id and value, in a fixed order), or `None` when it
/// is not an offer month or no home has a value. The home and the percentage come from the
/// month and the id.
pub fn make(month_index: i64, homes: &[(String, i64)]) -> Option<Offer> {
    if !is_offer_month(month_index) {
        return None;
    }
    let homes: Vec<&(String, i64)> = homes.iter().filter(|(_, v)| *v > 0).collect();
    if homes.is_empty() {
        return None;
    }
    let pick = fnv64(&month_index.to_le_bytes()) % homes.len() as u64;
    let (id, value) = homes[pick as usize];
    let price = (i128::from(*value) * i128::from(percent(month_index, id)) / 100)
        .clamp(0, i128::from(MAX_PRICE)) as i64;
    let first = GameDate::from_month_index(month_index, 1);
    Some(Offer {
        id: id.clone(),
        price,
        expires: days_from_civil(first) + VALID_DAYS - 1,
    })
}

/// 90 to 110: the share of the value a buyer offers in that month for that home.
pub fn percent(month_index: i64, id: &str) -> i64 {
    let span = (PERCENT_RANGE.1 - PERCENT_RANGE.0 + 1) as u64;
    let h = fnv64(format!("{month_index}:{id}").as_bytes());
    PERCENT_RANGE.0 + (h % span) as i64
}

/// Selling, ending a lease and buyer offers through the controller, against the fake game.
#[cfg(test)]
mod flow {
    use super::*;
    use crate::core::calendar::civil_from_days;
    use crate::core::controller::tests::{controller, FakeHost};
    use crate::core::controller::Controller;
    use crate::core::economy;
    use crate::core::market;
    use crate::core::menu::{Key, Menu};
    use crate::core::parking::Tracked;
    use crate::core::state::{Payment, Refusal, ValueScale, Viewing, MAX_VALUE};
    use crate::core::upgrades::Kind;

    fn at(c: &Controller, h: &mut FakeHost, id: &str) {
        h.position = c.property(id).unwrap().entrance;
    }

    fn date(h: &mut FakeHost, y: i32, m: u32, d: u32) {
        h.date = GameDate::new(y, m, d).unwrap();
    }

    fn select(m: &mut Menu, c: &mut Controller, h: &mut FakeHost, part: &str) {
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
    }

    fn texts(m: &Menu, c: &Controller, h: &mut FakeHost) -> Vec<String> {
        m.screen(c, h).lines.into_iter().map(|l| l.text).collect()
    }

    fn temp_path(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("estates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("estates-state.txt");
        (d, path)
    }

    #[test]
    fn a_crash_after_the_credit_finds_the_home_sold_in_the_file() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let (d, path) = temp_path("crash-sale");
        let mut c = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        c.buy(&mut h, "penthouse_02", Payment::Cash).unwrap();
        h.interior = Some("sample_penthouse_room".into());
        h.position = [0.0, 0.0, 120.0];
        h.crash_on_move = true;
        let money = h.money;
        let crashed = catch_unwind(AssertUnwindSafe(|| c.sell(&mut h, "penthouse_02")));
        assert!(
            crashed.is_err(),
            "the fake game crashed while moving the player"
        );
        assert!(h.money > money, "the net was credited before");
        let again = controller(Some(path.clone()));
        assert!(again.state.owned.is_empty(), "the file says sold");
        let _ = std::fs::remove_dir_all(&d);

        // the bank's forced sale: the payout is credited, then the game crashes
        let (d, path) = temp_path("crash-forced");
        let mut c = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        c.buy(&mut h, "penthouse_02", Payment::Cash).unwrap();
        c.tick(&mut h);
        h.refuse_charge = true;
        for month in 6..=8 {
            date(&mut h, 2026, month, 2);
            c.tick(&mut h);
        }
        assert_eq!(c.state.owned[0].arrears, 3);
        h.interior = Some("sample_penthouse_room".into());
        h.crash_on_move = true;
        date(&mut h, 2026, 9, 2);
        let money = h.money;
        let crashed = catch_unwind(AssertUnwindSafe(|| c.tick(&mut h)));
        assert!(crashed.is_err());
        assert!(h.money > money, "the payout was credited before");
        let again = controller(Some(path.clone()));
        assert!(
            again.state.owned.is_empty(),
            "the file says sold by the bank"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn buying_and_selling_at_once_never_profits_from_the_price_options() {
        for pct in [25, 100, 400] {
            let (mut c, mut h) = (controller(None), FakeHost::new());
            c.options.price_percent = pct;
            c.options.broker_fee_percent = 0;
            h.money = 100_000_000;
            c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
            let paid = 100_000_000 - h.money;
            c.state.owned[0].condition = 1000;
            at(&c, &mut h, "villa_07");
            let q = c.sale_quote(&mut h, "villa_07", None).unwrap();
            assert_eq!(
                q.net, paid,
                "at {pct} percent: back what was paid, not more"
            );
            // the progress markup counts the same way on both sides
            let scale = ValueScale {
                price_percent: pct,
                progress: 100,
            };
            let ask = c
                .state
                .quote(&c.catalog, &c.options, "villa_07", 100)
                .unwrap()
                .price;
            assert_eq!(c.state.market_value(&c.catalog, "villa_07", scale), Ok(ask));
            // a worse condition is worth less than the price
            c.state.owned[0].condition = 500;
            assert!(c.sale_quote(&mut h, "villa_07", None).unwrap().net < paid);
        }
    }

    #[test]
    fn a_rising_market_still_pays() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.broker_fee_percent = 0;
        let money = h.money;
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        let paid = money - h.money;
        c.state.owned[0].condition = 1000;
        c.state.market.set("hills", 1_500);
        at(&c, &mut h, "villa_07");
        let before = h.money;
        c.sell(&mut h, "villa_07").unwrap();
        assert_eq!(h.money - before, paid * 3 / 2, "50 percent up");
    }

    #[test]
    fn upgrades_never_sell_for_more_than_they_cost_at_any_cost_option() {
        for pct in [10, 100, 300] {
            let (mut c, mut h) = (controller(None), FakeHost::new());
            c.options.upgrade_cost_percent = pct;
            h.money = 100_000_000;
            c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
            at(&c, &mut h, "villa_07");
            let scale = c.value_scale(&mut h);
            let before = c.state.market_value(&c.catalog, "villa_07", scale).unwrap();
            let money = h.money;
            for _ in 0..3 {
                c.upgrade_level(&mut h, "villa_07", Kind::Comfort).unwrap();
                c.upgrade_level(&mut h, "villa_07", Kind::Alarm).unwrap();
            }
            let spent = money - h.money;
            let after = c.state.market_value(&c.catalog, "villa_07", scale).unwrap();
            assert!(
                after - before <= spent,
                "{pct}: {} > {spent}",
                after - before
            );
            assert!(
                after - before >= spent / 2,
                "{pct}: at least half comes back"
            );
        }
    }
    #[test]
    fn the_value_is_market_price_and_half_the_upgrade_spend() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at(&c, &mut h, "loft_01");
        c.state.market.set("downtown", 1_200);
        // condition 800: 350,000 x 1.2 x 0.9
        assert_eq!(
            c.state
                .market_value(&c.catalog, "loft_01", ValueScale::NEUTRAL),
            Ok(378_000)
        );
        let money = h.money;
        c.upgrade_level(&mut h, "loft_01", Kind::Alarm).unwrap();
        let cost = money - h.money;
        assert_eq!(
            c.state
                .market_value(&c.catalog, "loft_01", ValueScale::NEUTRAL),
            Ok(378_000 + cost / 2)
        );
        // the confirm numbers follow the broker option
        let q = c.sale_quote(&mut h, "loft_01", None).unwrap();
        assert_eq!((q.value, q.payoff), (378_000 + cost / 2, 0));
        assert_eq!(q.fee, q.value * 3 / 100);
        assert_eq!(q.net, q.value - q.fee);
        c.options.broker_fee_percent = 0;
        assert_eq!(c.sale_quote(&mut h, "loft_01", None).unwrap().fee, 0);
        c.options.broker_fee_percent = 10;
        assert_eq!(
            c.sale_quote(&mut h, "loft_01", None).unwrap().fee,
            q.value / 10
        );
        c.options.broker_fee_percent = 1_000; // set by hand past the range
        assert_eq!(
            c.sale_quote(&mut h, "loft_01", None).unwrap().fee,
            q.value / 10
        );
        // a renter's spend never counts, and only owners have a value
        assert_eq!(
            c.state
                .market_value(&c.catalog, "boat_05", ValueScale::NEUTRAL),
            Err(Refusal::NotOwned)
        );
    }

    #[test]
    fn values_stay_in_bounds_at_the_extremes() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let i = c
            .catalog
            .properties
            .iter()
            .position(|p| p.id == "loft_01")
            .unwrap();
        c.catalog.properties[i].base_price = i64::MAX;
        c.state.market.set("downtown", i32::MAX);
        assert_eq!(c.state.market.get("downtown"), market::CEILING);
        c.state.with_improvements("loft_01", |imp| {
            imp.spent = i64::MAX;
            imp.levels.set(Kind::Comfort, 3);
        });
        c.state.owned[0].upgrades = vec!["furnishing_premium".into(), "garage_extension".into()];
        let v = c
            .state
            .market_value(&c.catalog, "loft_01", ValueScale::NEUTRAL)
            .unwrap();
        assert_eq!(v, MAX_VALUE);
        let q = c.sale_quote(&mut h, "loft_01", None).unwrap();
        assert!(q.net > 0 && q.net <= MAX_VALUE);
        // the floor and a wreck: still worth something, never negative
        c.catalog.properties[i].base_price = 1;
        c.state.market.set("downtown", i32::MIN);
        c.state.owned[0].condition = 0;
        c.state.improvements.clear();
        c.state.owned[0].upgrades.clear();
        let v = c
            .state
            .market_value(&c.catalog, "loft_01", ValueScale::NEUTRAL)
            .unwrap();
        assert!((0..=1).contains(&v), "{v}");
        // a huge loan: the net is zero, not negative, and nothing overflows
        c.state.owned[0].loan = Some(economy::Loan::new(i64::MAX, 600, 12));
        let q = c.sale_quote(&mut h, "loft_01", Some(i64::MAX)).unwrap();
        assert_eq!((q.value, q.net), (MAX_VALUE, 0));
        assert_eq!(economy::sale_net(i64::MAX, i64::MIN, i64::MIN), i64::MAX);
        assert_eq!(
            economy::sale_value(i64::MIN, market::CEILING, 1000, i64::MIN),
            0
        );
        // NaN and huge numbers never get into the catalog
        for bad in [
            "price nan",
            "price 1e400",
            "price 99999999999999999999",
            "price -5",
        ] {
            let text = format!("property p\ntype villa\ndistrict d\n{bad}\nentrance 1 2 3\nend\n");
            assert!(
                crate::core::catalog::parse(&text).0.properties.is_empty(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_sale_needs_the_owner_at_the_home_calm_and_not_viewing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let refused = |c: &mut Controller, h: &mut FakeHost, id: &str, want: Refusal| {
            let (state, money) = (c.state.clone(), h.money);
            assert_eq!(c.sell(h, id), Err(want.clone()));
            assert_eq!((&c.state, h.money), (&state, money), "{want:?}");
        };
        refused(&mut c, &mut h, "loft_01", Refusal::NotAtEntrance);
        at(&c, &mut h, "loft_01");
        h.calm = false;
        refused(&mut c, &mut h, "loft_01", Refusal::NotCalm);
        h.calm = true;
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [0.0; 3],
        });
        refused(&mut c, &mut h, "loft_01", Refusal::WhileViewing);
        c.state.viewing = None;
        refused(&mut c, &mut h, "villa_07", Refusal::NotOwned);
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        refused(&mut c, &mut h, "loft_01", Refusal::InArrears);
        c.state.owned[0].arrears = 0;
        // inside the bounds of a door house counts as at the home
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = [-300.0, 420.0, 60.0];
        assert_eq!(c.sell(&mut h, "villa_07"), Ok(()));
    }

    #[test]
    fn a_refused_credit_leaves_home_stash_upgrades_and_money_alone() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        at(&c, &mut h, "villa_07");
        c.upgrade_level(&mut h, "villa_07", Kind::Comfort).unwrap();
        c.buy_furnishing(&mut h, "villa_07", "set_modern").unwrap();
        h.inventory = vec![("item_a".into(), 2)];
        c.store_item(&mut h, "item_a", 2).unwrap();
        let (state, money, switched) = (c.state.clone(), h.money, h.furnishing.len());
        h.refuse_credit = true;
        assert_eq!(c.sell(&mut h, "villa_07"), Err(Refusal::NothingToDo));
        assert_eq!((&c.state, h.money), (&state, money));
        assert_eq!(h.furnishing.len(), switched, "nothing switched off");
        assert!(h.notes.last().unwrap().contains("did not go through"));
        // the next try goes through
        h.refuse_credit = false;
        c.sell(&mut h, "villa_07").unwrap();
        assert!(c.state.owned.is_empty() && c.state.improvements.is_empty());
        assert_eq!(c.state.custody.count("item_a"), 2);
        assert!(h.furnishing.last().is_some_and(|(_, _, on, _)| !on));
    }

    #[test]
    fn a_sale_takes_the_player_and_the_cars_outside_and_says_if_it_could_not() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "penthouse_02", Payment::Cash).unwrap();
        h.interior = Some("sample_penthouse_room".into());
        h.position = [0.0, 0.0, 120.0];
        c.sell(&mut h, "penthouse_02").unwrap();
        assert_eq!(
            (h.position, h.interior.clone()),
            ([14.0, 27.0, 3.0], None),
            "at the door spot"
        );
        // the game cannot move the player: the sale stands, the player is told
        h.money = 10_000_000;
        c.buy(&mut h, "penthouse_02", Payment::Cash).unwrap();
        h.interior = Some("sample_penthouse_room".into());
        h.refuse_enter = true;
        let money = h.money;
        c.sell(&mut h, "penthouse_02").unwrap();
        assert!(c.state.owned.is_empty() && h.money > money);
        assert!(
            h.notes
                .iter()
                .any(|n| n.contains("could not take you outside")),
            "{:?}",
            h.notes
        );
        // cars in the parking zones are moved to the entrance
        h.refuse_enter = false;
        h.interior = None;
        c.buy(&mut h, "bungalow_03", Payment::Cash).unwrap();
        let spot = c.property("bungalow_03").unwrap().zones[0].centre;
        h.vehicles = vec![Tracked { key: 7, pos: spot }];
        at(&c, &mut h, "bungalow_03");
        c.sell(&mut h, "bungalow_03").unwrap();
        let entrance = c.property("bungalow_03").unwrap().entrance;
        assert_eq!(h.moves, vec![(7, entrance, true)]);
    }

    #[test]
    fn a_renter_ends_the_lease_from_the_menu_and_loses_the_upgrades() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.rent(&mut h, "bungalow_03").unwrap();
        at(&c, &mut h, "bungalow_03");
        c.upgrade_level(&mut h, "bungalow_03", Kind::Alarm).unwrap();
        h.inventory = vec![("item_a".into(), 1)];
        c.store_item(&mut h, "item_a", 1).unwrap();
        c.state.leases[0].arrears = 1;
        let money = h.money;
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Ocean View Bungalow (rented)");
        select(&mut m, &mut c, &mut h, "End lease");
        assert!(c.state.leases.is_empty() && c.state.improvements.is_empty());
        assert_eq!(
            h.money - money,
            7_500 - 3_750,
            "deposit minus one open rent"
        );
        assert_eq!(c.state.custody.count("item_a"), 1);
        // a refused refund keeps the lease
        c.rent(&mut h, "bungalow_03").unwrap();
        h.refuse_credit = true;
        let state = c.state.clone();
        assert!(c.end_lease(&mut h, "bungalow_03").is_err());
        assert_eq!(c.state, state);
    }

    #[test]
    fn the_sell_page_confirms_the_numbers_before_selling() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(
            &mut h,
            "bungalow_03",
            Payment::Financed {
                down: 250_000,
                months: 120,
            },
        )
        .unwrap();
        at(&c, &mut h, "bungalow_03");
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Ocean View Bungalow");
        select(&mut m, &mut c, &mut h, "Sell (you get $30,625)");
        assert_eq!(
            texts(&m, &c, &mut h),
            vec![
                "Price $1,062,500",
                "Loan payoff $1,000,000",
                "Agent's fee $31,875",
                "You get $30,625",
                "Sell now",
                "Back"
            ]
        );
        c.options.language = crate::core::text::Lang::De;
        assert_eq!(texts(&m, &c, &mut h)[3], "Du erhältst $30,625");
        c.options.language = crate::core::text::Lang::En;
        let money = h.money;
        select(&mut m, &mut c, &mut h, "Sell now");
        assert_eq!(h.money - money, 30_625);
        assert_eq!(m.page(), &crate::core::menu::Page::Owned);
    }

    /// Owns the loft, offers on, the clock in December so the next tick reaches January.
    fn offered() -> (Controller, FakeHost) {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.offers_enabled = true;
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        date(&mut h, 2026, 12, 15);
        c.tick(&mut h);
        (c, h)
    }

    #[test]
    fn a_january_offer_is_told_once_and_accepted_from_the_sell_page() {
        let (mut c, mut h) = offered();
        assert!(c.state.offer.is_none());
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        c.tick(&mut h);
        let o = c.state.offer.clone().expect("an offer in January");
        assert_eq!(o.id, "loft_01");
        let told: Vec<_> = h
            .notes
            .iter()
            .filter(|n| n.contains("A buyer offers"))
            .collect();
        assert_eq!(told.len(), 1, "{:?}", h.notes);
        assert!(told[0].contains("2027-01-30"), "{}", told[0]);
        let value = c
            .state
            .market_value(&c.catalog, "loft_01", ValueScale::NEUTRAL)
            .unwrap();
        assert!(
            o.price * 100 >= value * 89 && o.price * 100 <= value * 111,
            "{o:?} {value}"
        );
        // accepted from the Sell page within the 30 days
        date(&mut h, 2027, 1, 30);
        at(&c, &mut h, "loft_01");
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        select(&mut m, &mut c, &mut h, "Sell (you get");
        let s = texts(&m, &c, &mut h).join("|");
        assert!(s.contains("Buyer's offer until 2027-01-30:"), "{s}");
        let want = c.sale_quote(&mut h, "loft_01", Some(o.price)).unwrap().net;
        let money = h.money;
        select(&mut m, &mut c, &mut h, "Accept the offer");
        assert_eq!(h.money - money, want);
        assert!(c.state.owned.is_empty() && c.state.offer.is_none());
        assert_eq!(c.accept_offer(&mut h), Err(Refusal::NoOffer));
    }

    #[test]
    fn an_offer_lapses_after_thirty_days_and_says_so_once() {
        let (mut c, mut h) = offered();
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        date(&mut h, 2027, 1, 31);
        at(&c, &mut h, "loft_01");
        assert_eq!(
            c.accept_offer(&mut h),
            Err(Refusal::NoOffer),
            "the last day was the 30th"
        );
        c.tick(&mut h);
        c.tick(&mut h);
        assert!(c.state.offer.is_none());
        let lapsed = h.notes.iter().filter(|n| n.contains("has lapsed")).count();
        assert_eq!(lapsed, 1);
    }

    #[test]
    fn a_catch_up_past_an_offer_month_makes_no_stale_offer() {
        let (mut c, mut h) = offered();
        // December to March in one step: January's offer would have lapsed already
        date(&mut h, 2027, 3, 2);
        c.tick(&mut h);
        assert!(c.state.offer.is_none());
        assert!(!h
            .notes
            .iter()
            .any(|n| n.contains("A buyer offers") || n.contains("lapsed")));
        // a catch-up that ends inside July's window gets July's offer
        date(&mut h, 2027, 7, 20);
        c.tick(&mut h);
        let o = c.state.offer.clone().expect("July's offer");
        assert_eq!(
            civil_from_days(o.expires),
            GameDate::new(2027, 7, 30).unwrap()
        );
        // an offer made, then months skipped: it lapses, told once
        date(&mut h, 2027, 11, 1);
        c.tick(&mut h);
        assert!(c.state.offer.is_none());
        assert_eq!(h.notes.iter().filter(|n| n.contains("lapsed")).count(), 1);
    }

    #[test]
    fn a_clock_that_goes_back_keeps_the_offer_and_makes_no_new_one() {
        let (mut c, mut h) = offered();
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        let offer = c.state.offer.clone().expect("January's offer");
        let notes = h.notes.len();
        // one day back (an older game save): still open, nothing said
        date(&mut h, 2027, 1, 4);
        c.tick(&mut h);
        assert_eq!(c.state.offer, Some(offer.clone()));
        // far back, to a July of the past: kept, and the bills keep their last month, so no
        // new offer either
        date(&mut h, 2026, 7, 3);
        c.tick(&mut h);
        assert_eq!(c.state.offer, Some(offer.clone()));
        assert_eq!(h.notes.len(), notes, "nothing to tell");
        // it can still be accepted, and it still ends on its last day
        at(&c, &mut h, "loft_01");
        assert!(c.open_offer(&mut h, "loft_01").is_some());
        date(&mut h, 2027, 1, 31);
        c.tick(&mut h);
        assert!(c.state.offer.is_none());
    }

    #[test]
    fn an_open_offer_cannot_be_taken_once_offers_are_switched_off() {
        let (mut c, mut h) = offered();
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        assert!(c.state.offer.is_some());
        at(&c, &mut h, "loft_01");
        c.options.offers_enabled = false;
        assert!(c.open_offer(&mut h, "loft_01").is_none());
        let (state, money) = (c.state.clone(), h.money);
        assert_eq!(c.accept_offer(&mut h), Err(Refusal::NoOffer));
        assert_eq!((&c.state, h.money), (&state, money));
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        select(&mut m, &mut c, &mut h, "Sell (you get");
        let s = texts(&m, &c, &mut h).join("|");
        assert!(!s.contains("offer"), "{s}");
        // switched on again within the 30 days, it can be taken
        c.options.offers_enabled = true;
        assert_eq!(c.accept_offer(&mut h), Ok(()));
    }
    #[test]
    fn offers_are_off_by_default_and_need_an_owned_home() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        date(&mut h, 2026, 12, 15);
        c.tick(&mut h);
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        assert!(c.state.offer.is_none(), "off by default");
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.offers_enabled = true;
        c.rent(&mut h, "loft_01").unwrap();
        date(&mut h, 2026, 12, 15);
        c.tick(&mut h);
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        assert!(c.state.offer.is_none(), "a renter gets no offer");
    }

    #[test]
    fn an_offer_goes_with_the_home_and_survives_a_reload() {
        let d = std::env::temp_dir().join(format!("estates-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("estates-state.txt");
        let mut c = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        c.options.offers_enabled = true;
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        date(&mut h, 2026, 12, 15);
        c.tick(&mut h);
        date(&mut h, 2027, 1, 5);
        c.tick(&mut h);
        let offer = c.state.offer.clone().unwrap();
        let again = controller(Some(path.clone()));
        assert_eq!(again.state.offer, Some(offer));
        // sold at market value: the offer is gone too
        at(&c, &mut h, "loft_01");
        c.sell(&mut h, "loft_01").unwrap();
        assert!(c.state.offer.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn homes() -> Vec<(String, i64)> {
        vec![("home_a".into(), 1_000_000), ("home_b".into(), 2_000_000)]
    }

    #[test]
    fn offers_come_in_january_and_july_only() {
        let jan = GameDate::new(2027, 1, 1).unwrap().month_index();
        for m in jan..jan + 24 {
            let date = GameDate::from_month_index(m, 1);
            assert_eq!(
                make(m, &homes()).is_some(),
                date.month == 1 || date.month == 7,
                "{date:?}"
            );
        }
        assert!(make(-6, &homes()).is_some(), "negative months too");
    }

    #[test]
    fn the_offer_is_deterministic_and_within_ninety_to_one_hundred_ten_percent() {
        let mut seen = std::collections::BTreeSet::new();
        for m in (0..600).map(|i| i * EVERY_MONTHS) {
            let o = make(m, &homes()).unwrap();
            assert_eq!(make(m, &homes()), Some(o.clone()), "same month, same offer");
            let value = homes().iter().find(|(id, _)| *id == o.id).unwrap().1;
            assert!(
                o.price >= value * 90 / 100 && o.price <= value * 110 / 100,
                "{o:?}"
            );
            seen.insert(percent(m, &o.id));
            let first = days_from_civil(GameDate::from_month_index(m, 1));
            assert_eq!(o.expires - first, 29, "open for 30 days");
        }
        assert!(seen.len() > 15, "the percentages spread: {seen:?}");
        assert!(seen.iter().all(|p| (90..=110).contains(p)));
    }

    #[test]
    fn worthless_homes_get_no_offer_and_huge_values_are_capped() {
        assert_eq!(make(0, &[]), None);
        assert_eq!(make(0, &[("x".into(), 0), ("y".into(), -5)]), None);
        let o = make(0, &[("x".into(), i64::MAX)]).unwrap();
        assert!(o.price > 0 && o.price <= MAX_PRICE);
    }

    #[test]
    fn an_offer_is_open_until_its_last_day() {
        let o = Offer {
            id: "x".into(),
            price: 5,
            expires: 100,
        };
        assert!(o.open_on(100) && o.open_on(71) && o.open_on(-5) && !o.open_on(101));
        assert!(o.lapsed_on(101) && !o.lapsed_on(100) && !o.lapsed_on(70));
        let odd = Offer {
            expires: i64::MIN,
            ..o
        };
        assert!(!odd.open_on(0) && odd.lapsed_on(0), "no overflow");
    }
}
