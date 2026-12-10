//! The brain: takes the player's wishes (buy, sell, sleep, upgrade) and the passing of game time,
//! applies the rules, and asks the game side to do the rest through the [`Host`] trait.
//!
//! The mod's own state is written to its file after every change. The game's save is requested
//! after every change of money too, so a crash cannot leave the two far apart.

use std::path::PathBuf;

use super::calendar::{Clock, GameDate};
use super::catalog::{self, Catalog, Property};
use super::events::{self, Context, Event};
use super::options::Options;
use super::persist::{self, Loaded};
use super::skip;
use super::state::{
    BillKind, Payment, Purchase, Refusal, Sale, Settled, State, Work, WorkKind, MAX_CATCH_UP,
};
use super::text::Msg;

/// What the game side offers.
pub trait Host {
    /// Money the mod may use (cash and bank together).
    fn available_money(&mut self) -> i64;
    /// Takes money from the player; `false` if the game did not do it.
    fn charge(&mut self, amount: i64) -> bool;
    /// Gives money to the player.
    fn credit(&mut self, amount: i64) -> bool;
    fn today(&mut self) -> Option<GameDate>;
    fn clock(&mut self) -> Option<Clock>;
    /// Moves the game clock forward.
    fn add_time(&mut self, hours: u32, minutes: u32) -> bool;
    /// Asks the game to save; `false` if it refused or is busy.
    fn autosave(&mut self) -> bool;
    /// Seconds of real time since the game started (for cooldowns).
    fn real_seconds(&mut self) -> u64;
    /// Not wanted and not in a mission.
    fn is_calm(&mut self) -> bool;
    /// 0 to 100: how far the player is in the game.
    fn progress_percent(&mut self) -> u32;
    fn player_position(&mut self) -> Option<[f32; 3]>;
    /// What happened around the player's homes this month.
    fn event_context(&mut self, month_of_year: u32) -> Context;
    fn notify(&mut self, text: &str);
}

/// How close the player must be to a property's entrance to use it.
pub const ENTRANCE_RADIUS: f32 = 25.0;

pub struct Controller {
    pub catalog: Catalog,
    pub options: Options,
    pub state: State,
    path: Option<PathBuf>,
    last_skip: Option<u64>,
    /// Set when the state file belongs to a newer mod: nothing is saved over it.
    frozen: bool,
    rivals: Vec<String>,
    notices: Vec<Msg>,
}

impl Controller {
    /// Starts from the files next to the DLL: the catalog and options are given, the state is
    /// loaded from `path` (None keeps everything in memory, for tests).
    pub fn start(
        catalog: Catalog,
        options: Options,
        path: Option<PathBuf>,
        seed: u64,
        rivals: Vec<String>,
    ) -> Controller {
        let mut notices = Vec::new();
        let mut frozen = false;
        let state = match path.as_deref().map(persist::load) {
            Some(Loaded::Ok(s)) => s,
            Some(Loaded::FromBackup(s, _)) => {
                notices.push(Msg::StateFileRestored);
                s
            }
            Some(Loaded::Reset { .. }) => {
                notices.push(Msg::StateFileDamaged);
                State::new(seed, &catalog)
            }
            Some(Loaded::TooNew(v)) => {
                notices.push(Msg::StateFileTooNew(v));
                frozen = true;
                State::new(seed, &catalog)
            }
            Some(Loaded::Fresh) | None => State::new(seed, &catalog),
        };
        Controller {
            catalog,
            options,
            state,
            path,
            last_skip: None,
            frozen,
            rivals,
            notices,
        }
    }

    /// True while the mod must not act (its file is from a newer version).
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    fn say(&mut self, host: &mut dyn Host, msg: Msg) {
        host.notify(&super::text::render(self.options.language, &msg));
    }

    /// Shows what start-up found (call once, when the game can show text).
    pub fn flush_startup_notices(&mut self, host: &mut dyn Host) {
        for m in std::mem::take(&mut self.notices) {
            self.say(host, m);
        }
    }

    fn save_state(&mut self) {
        if self.frozen {
            return;
        }
        if let Some(path) = &self.path {
            let _ = persist::save(path, &self.state);
        }
    }

    fn after_money_change(&mut self, host: &mut dyn Host) {
        self.save_state();
        let _ = host.autosave();
    }

    pub fn property(&self, id: &str) -> Option<&Property> {
        self.catalog.get(id)
    }

    /// The property whose entrance the player stands at, if any (any in the catalog).
    pub fn property_here(&self, host: &mut dyn Host) -> Option<String> {
        let at = host.player_position()?;
        self.catalog
            .properties
            .iter()
            .find(|p| distance(p.entrance, at) <= ENTRANCE_RADIUS)
            .map(|p| p.id.clone())
    }

    fn name(&self, id: &str) -> String {
        self.catalog
            .get(id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    }

    fn refuse(&mut self, host: &mut dyn Host, r: Refusal) {
        self.say(host, Msg::Refused(r));
    }

    pub fn buy(&mut self, host: &mut dyn Host, id: &str, payment: Payment) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let available = host.available_money();
        let progress = host.progress_percent();
        let plan: Purchase = match self.state.prepare_buy(
            &self.catalog,
            &self.options,
            id,
            progress,
            payment,
            available,
        ) {
            Ok(p) => p,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if plan.charge > 0 && !host.charge(plan.charge) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NotEnoughMoney {
                needed: plan.charge,
                available,
            });
        }
        let month = host.today().map_or(0, |d| d.month_index());
        let (name, price, financed) = (self.name(id), plan.price, plan.loan.is_some());
        self.state.commit_buy(plan, month);
        self.say(
            host,
            Msg::Bought {
                name,
                price,
                financed,
            },
        );
        self.after_money_change(host);
        Ok(())
    }

    pub fn sell(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let sale: Sale = match self.state.prepare_sell(&self.catalog, id) {
            Ok(s) => s,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if sale.net < 0 {
            let available = host.available_money();
            if available < -sale.net {
                let r = Refusal::NotEnoughMoney {
                    needed: -sale.net,
                    available,
                };
                self.refuse(host, r.clone());
                return Err(r);
            }
        }
        let paid = match sale.net {
            n if n > 0 => host.credit(n),
            n if n < 0 => host.charge(-n),
            _ => true,
        };
        if !paid {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NothingToDo);
        }
        let name = self.name(id);
        self.state.commit_sell(&sale);
        self.say(
            host,
            Msg::Sold {
                name,
                net: sale.net,
            },
        );
        self.after_money_change(host);
        Ok(())
    }

    fn do_work(&mut self, host: &mut dyn Host, work: Result<Work, Refusal>) -> Result<(), Refusal> {
        let work = match work {
            Ok(w) => w,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if !host.charge(work.cost) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NotEnoughMoney {
                needed: work.cost,
                available: 0,
            });
        }
        self.state.commit_work(&work);
        let name = self.name(&work.id);
        match work.kind {
            WorkKind::Upgrade(u) => self.say(
                host,
                Msg::Upgraded {
                    name,
                    upgrade: u.to_string(),
                },
            ),
            WorkKind::Renovation => self.say(host, Msg::Renovated { name }),
        }
        self.after_money_change(host);
        Ok(())
    }

    pub fn upgrade(&mut self, host: &mut dyn Host, id: &str, upgrade: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        if catalog::upgrade(upgrade).is_none() {
            self.refuse(host, Refusal::UnknownUpgrade);
            return Err(Refusal::UnknownUpgrade);
        }
        let available = host.available_money();
        let work = self
            .state
            .prepare_upgrade(&self.catalog, id, upgrade, available);
        self.do_work(host, work)
    }

    pub fn renovate(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let available = host.available_money();
        let work = self.state.prepare_renovation(&self.catalog, id, available);
        self.do_work(host, work)
    }

    /// Sleep at one of the player's own properties until `target` (hour, minute): skips the time,
    /// then saves the game.
    pub fn sleep_until(
        &mut self,
        host: &mut dyn Host,
        target: (u32, u32),
        allow_partial: bool,
    ) -> bool {
        if self.frozen {
            return false;
        }
        let here = self.property_here(host);
        if !here
            .as_deref()
            .is_some_and(|id| self.state.owned(id).is_some())
        {
            self.say(host, Msg::NotAtAProperty);
            return false;
        }
        let Some(now) = host.clock() else {
            return false;
        };
        let (real, calm) = (host.real_seconds(), host.is_calm());
        match skip::plan(
            &self.options,
            now,
            target,
            real,
            self.last_skip,
            calm,
            allow_partial,
        ) {
            Err(r) => {
                self.say(host, Msg::SkipRefused(r));
                false
            }
            Ok(plan) => {
                if !host.add_time(plan.hours, plan.minutes) {
                    self.say(host, Msg::SaveFailed);
                    return false;
                }
                self.last_skip = Some(real);
                self.say(
                    host,
                    Msg::Slept {
                        hours: plan.hours,
                        minutes: plan.minutes,
                    },
                );
                let saved = host.autosave();
                self.say(host, if saved { Msg::Saved } else { Msg::SaveFailed });
                true
            }
        }
    }

    /// Save the game from one of the player's own properties.
    pub fn save_game(&mut self, host: &mut dyn Host) -> bool {
        let here = self.property_here(host);
        if !here
            .as_deref()
            .is_some_and(|id| self.state.owned(id).is_some())
        {
            self.say(host, Msg::NotAtAProperty);
            return false;
        }
        self.save_state();
        let ok = host.autosave();
        self.say(host, if ok { Msg::Saved } else { Msg::SaveFailed });
        ok
    }

    /// Call every now and then (once a second is plenty): lets game time pass in the rules.
    pub fn tick(&mut self, host: &mut dyn Host) {
        if self.frozen {
            return;
        }
        let Some(today) = host.today() else { return };
        let before = self.state.last_month;
        let bills = self.state.advance(&self.catalog, &self.options, today);
        let mut changed = before != self.state.last_month;
        for bill in bills {
            if !self.state.still_due(&bill) {
                continue; // the property was lost earlier in this batch
            }
            let paid = match bill.kind {
                BillKind::TenantIncome => host.credit(bill.amount),
                _ => host.charge(bill.amount),
            };
            let name = self.name(&bill.id);
            let had_loan = self.state.owned(&bill.id).is_some_and(|o| o.loan.is_some());
            match self.state.settle(&self.catalog, &bill, paid) {
                Settled::Booked => {
                    if bill.kind == BillKind::Loan
                        && had_loan
                        && self.state.owned(&bill.id).is_some_and(|o| o.loan.is_none())
                    {
                        self.say(host, Msg::LoanPaidOff { name });
                    }
                }
                Settled::Missed(n) => self.say(host, Msg::MissedPayment { name, in_a_row: n }),
                Settled::Unpaid => {}
                // interim until the eviction flow: the payout is credited, the old notice shown
                Settled::ForcedSale { payout, .. } => {
                    if payout > 0 {
                        let _ = host.credit(payout);
                    }
                    self.say(host, Msg::Foreclosed { name });
                }
                Settled::Evicted { .. } => self.say(host, Msg::Foreclosed { name }),
            }
            changed = true;
        }
        if let Some(from) = before {
            let now = today.month_index();
            for month in (from + 1).max(now - MAX_CATCH_UP + 1)..=now {
                self.roll_events(host, month);
            }
        }
        if changed {
            self.save_state();
        }
    }

    fn roll_events(&mut self, host: &mut dyn Host, month: i64) {
        let month_of_year = GameDate::from_month_index(month, 1).month;
        let ctx = host.event_context(month_of_year);
        let rivals: Vec<&str> = self.rivals.iter().map(String::as_str).collect();
        let list = events::roll_month(
            &self.state,
            &self.catalog,
            &self.options,
            month,
            &ctx,
            &rivals,
        );
        for event in list {
            let name = self.name(event.property());
            let cost = events::cost(&event);
            if cost > 0 {
                let _ = host.charge(cost);
            }
            events::apply(&mut self.state, &event);
            let msg = match &event {
                Event::Burglary { severity, .. } => Msg::Burglary {
                    name,
                    severity: *severity,
                },
                Event::Raid { .. } => Msg::Raid { name },
                Event::GangAttack { .. } => Msg::GangAttack { name },
                Event::WeatherDamage { cost, .. } => Msg::Storm { name, cost: *cost },
                Event::Complaint { fine, .. } => Msg::Complaint { name, fine: *fine },
            };
            self.say(host, msg);
        }
    }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A game with a wallet, a clock and a place to stand.
    pub struct FakeHost {
        pub money: i64,
        pub date: GameDate,
        pub minutes: u32,
        pub position: [f32; 3],
        pub calm: bool,
        pub seconds: u64,
        pub saves: u32,
        pub refuse_charge: bool,
        pub refuse_save: bool,
        pub ctx: Context,
        pub notes: Vec<String>,
    }

    impl FakeHost {
        pub fn new() -> FakeHost {
            FakeHost {
                money: 10_000_000,
                date: GameDate::new(2026, 5, 10).unwrap(),
                minutes: 22 * 60,
                position: [9999.0, 9999.0, 0.0],
                calm: true,
                seconds: 1000,
                saves: 0,
                refuse_charge: false,
                refuse_save: false,
                ctx: Context::default(),
                notes: Vec::new(),
            }
        }
    }

    impl Host for FakeHost {
        fn available_money(&mut self) -> i64 {
            self.money
        }
        fn charge(&mut self, amount: i64) -> bool {
            if self.refuse_charge || amount > self.money {
                return false;
            }
            self.money -= amount;
            true
        }
        fn credit(&mut self, amount: i64) -> bool {
            self.money += amount;
            true
        }
        fn today(&mut self) -> Option<GameDate> {
            Some(self.date)
        }
        fn clock(&mut self) -> Option<Clock> {
            Some(Clock {
                date: self.date,
                hour: self.minutes / 60,
                minute: self.minutes % 60,
            })
        }
        fn add_time(&mut self, hours: u32, minutes: u32) -> bool {
            self.minutes += hours * 60 + minutes;
            while self.minutes >= 1440 {
                self.minutes -= 1440;
                self.date.day += 1;
                if self.date.day
                    > super::super::calendar::days_in_month(self.date.year, self.date.month)
                {
                    self.date.day = 1;
                    self.date.month += 1;
                    if self.date.month > 12 {
                        self.date.month = 1;
                        self.date.year += 1;
                    }
                }
            }
            true
        }
        fn autosave(&mut self) -> bool {
            if self.refuse_save {
                return false;
            }
            self.saves += 1;
            true
        }
        fn real_seconds(&mut self) -> u64 {
            self.seconds
        }
        fn is_calm(&mut self) -> bool {
            self.calm
        }
        fn progress_percent(&mut self) -> u32 {
            0
        }
        fn player_position(&mut self) -> Option<[f32; 3]> {
            Some(self.position)
        }
        fn event_context(&mut self, month_of_year: u32) -> Context {
            Context {
                month_of_year,
                ..self.ctx
            }
        }
        fn notify(&mut self, text: &str) {
            self.notes.push(text.to_string());
        }
    }

    pub fn controller(path: Option<PathBuf>) -> Controller {
        let (c, notes) = catalog::parse(catalog::SAMPLE);
        assert!(notes.is_empty());
        Controller::start(c, Options::default(), path, 77, vec![])
    }

    #[test]
    fn buying_charges_records_notifies_and_saves() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        assert_eq!(c.buy(&mut h, "bungalow_03", Payment::Cash), Ok(()));
        assert_eq!(h.money, 10_000_000 - 1_250_000);
        assert!(c.state.owned("bungalow_03").is_some());
        assert_eq!(h.saves, 1);
        assert!(
            h.notes[0].contains("Ocean View Bungalow") && h.notes[0].contains("$1,250,000"),
            "{:?}",
            h.notes
        );
        // not enough money: nothing is charged or recorded
        let mut poor = FakeHost {
            money: 1000,
            ..FakeHost::new()
        };
        let before = c.state.clone();
        assert!(matches!(
            c.buy(&mut poor, "villa_07", Payment::Cash),
            Err(Refusal::NotEnoughMoney { .. })
        ));
        assert_eq!((poor.money, &c.state), (1000, &before));
        assert!(poor.notes[0].contains("Not enough money"));
        // the game refuses the charge: the same
        let mut stubborn = FakeHost {
            refuse_charge: true,
            ..FakeHost::new()
        };
        assert!(c.buy(&mut stubborn, "villa_07", Payment::Cash).is_err());
        assert_eq!(&c.state, &before);
        assert!(stubborn.notes[0].contains("did not go through"));
    }

    #[test]
    fn selling_credits_the_net_and_a_loan_can_make_it_negative() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let money = h.money;
        c.sell(&mut h, "loft_01").unwrap();
        assert!(h.money > money && c.state.owned.is_empty());
        // financed with the smallest down payment: selling at once is a loss that must be covered
        c.buy(
            &mut h,
            "fixer_09",
            Payment::Financed {
                down: 42_000,
                months: 120,
            },
        )
        .unwrap();
        let mut broke = FakeHost {
            money: 0,
            ..FakeHost::new()
        };
        assert!(matches!(
            c.sell(&mut broke, "fixer_09"),
            Err(Refusal::NotEnoughMoney { .. })
        ));
        assert!(c.state.owned("fixer_09").is_some(), "still owned");
        let money = h.money;
        c.sell(&mut h, "fixer_09").unwrap();
        assert!(h.money < money, "the shortfall was charged");
    }

    #[test]
    fn upgrades_and_renovation_cost_money_once() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "fixer_09", Payment::Cash).unwrap();
        let money = h.money;
        c.renovate(&mut h, "fixer_09").unwrap();
        assert_eq!(money - h.money, 6_300);
        assert_eq!(c.renovate(&mut h, "fixer_09"), Err(Refusal::NothingToDo));
        c.upgrade(&mut h, "fixer_09", "alarm_basic").unwrap();
        assert_eq!(
            c.upgrade(&mut h, "fixer_09", "alarm_basic"),
            Err(Refusal::AlreadyInstalled)
        );
        assert_eq!(
            c.upgrade(&mut h, "fixer_09", "moat"),
            Err(Refusal::UnknownUpgrade)
        );
    }

    #[test]
    fn sleeping_needs_an_own_property_at_hand_and_a_calm_player() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        h.position = c.property("loft_01").unwrap().entrance;
        assert!(
            !c.sleep_until(&mut h, (6, 0), false),
            "standing at a property that is not yours"
        );
        assert!(h
            .notes
            .last()
            .unwrap()
            .contains("not at one of your properties"));
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let saves = h.saves;
        h.calm = false;
        assert!(!c.sleep_until(&mut h, (6, 0), false));
        assert!(h.notes.last().unwrap().contains("wanted"));
        h.calm = true;
        assert!(c.sleep_until(&mut h, (6, 0), false));
        assert_eq!(
            (h.minutes, h.date.day),
            (6 * 60, 11),
            "slept into the next morning"
        );
        assert_eq!(h.saves, saves + 1);
        assert!(
            h.notes.iter().any(|n| n.contains("slept for 8 h")),
            "{:?}",
            h.notes
        );
        assert!(!c.sleep_until(&mut h, (7, 0), false), "the cooldown");
        assert!(h.notes.last().unwrap().contains("wait"));
        h.position = [9999.0, 0.0, 0.0];
        h.seconds += 100;
        assert!(
            !c.sleep_until(&mut h, (7, 0), false),
            "away from every property"
        );
    }

    #[test]
    fn saving_from_a_property_is_only_possible_at_home() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.saves = 0;
        assert!(!c.save_game(&mut h), "not there");
        h.position = c.property("loft_01").unwrap().entrance;
        assert!(c.save_game(&mut h));
        assert_eq!(h.saves, 1);
        h.refuse_save = true;
        assert!(!c.save_game(&mut h));
        assert!(h.notes.last().unwrap().contains("not possible"));
    }

    #[test]
    fn game_months_bill_the_player_and_a_poor_player_loses_a_financed_home() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h); // sets the month
        c.buy(
            &mut h,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        )
        .unwrap();
        let money = h.money;
        h.date = GameDate::new(2026, 6, 10).unwrap();
        c.tick(&mut h);
        assert!(
            h.money < money,
            "the instalment and the running costs were charged"
        );
        h.refuse_charge = true;
        h.date = GameDate::new(2026, 7, 10).unwrap();
        c.tick(&mut h);
        assert!(
            c.state.owned("loft_01").is_some(),
            "a missed month is tolerated"
        );
        for m in 8..=9 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert!(
            c.state.owned("loft_01").is_some(),
            "three missed months are tolerated"
        );
        h.date = GameDate::new(2026, 10, 10).unwrap();
        c.tick(&mut h);
        assert!(
            c.state.owned.is_empty(),
            "lost after more than three missed payments"
        );
        assert!(
            h.notes.iter().any(|n| n.contains("missed"))
                && h.notes
                    .iter()
                    .any(|n| n.contains("took Downtown Loft back")),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn rent_is_credited_and_events_roll_each_passed_month() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(&mut h, "bungalow_03", Payment::Cash).unwrap();
        c.state.let_to_tenant(&c.catalog, "bungalow_03").unwrap();
        h.ctx = Context {
            disturbance: 5,
            ..Context::default()
        };
        let money = h.money;
        h.date = GameDate::new(2026, 5 + 6, 10).unwrap();
        c.tick(&mut h);
        let spent = money - h.money;
        assert!(spent < 6 * 1125 + 5_000_000, "sanity");
        assert!(
            c.state.history.iter().map(|m| m.income).sum::<i64>() >= 6 * 4_375,
            "six months of rent booked"
        );
        assert!(
            h.notes.iter().any(|n| n.contains("complained")),
            "noisy living brings complaints: {:?}",
            h.notes
        );
    }

    #[test]
    fn the_state_file_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("estates-controller-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        {
            let (mut c, mut h) = (controller(Some(path.clone())), FakeHost::new());
            c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        }
        let again = controller(Some(path.clone()));
        assert!(again.state.owned("villa_07").is_some());
        // a damaged file is reported at start-up and moved aside
        std::fs::write(&path, "junk").unwrap();
        let _ = std::fs::remove_file(path.with_file_name("estates-state.txt.bak"));
        let mut broken = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        broken.flush_startup_notices(&mut h);
        assert!(h.notes[0].contains("damaged"), "{:?}", h.notes);
        assert!(broken.state.owned.is_empty());
        // a newer file freezes the mod and is never overwritten
        let newer = persist::to_text(&again.state).replace("vce-state 1", "vce-state 9");
        std::fs::write(&path, &newer).unwrap();
        let mut frozen = controller(Some(path.clone()));
        assert!(frozen.is_frozen());
        frozen.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        assert!(frozen.state.owned.is_empty(), "no purchase while frozen");
        frozen.tick(&mut h);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
