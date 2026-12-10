//! What the player owns and owes, and the two-step way it changes.
//!
//! Money lives in the game, not here. Every change that costs or pays money is split in two: a
//! `prepare_*` call checks the rules and says what must be charged (nothing changes yet), the
//! game side charges it, and only then `commit_*` records the result. If the game refuses the
//! charge, the plan is simply dropped. Monthly bills work the same way through [`State::advance`]
//! and [`State::settle`].

use super::calendar::GameDate;
use super::catalog::{self, Catalog, Property};
use super::economy::{self, Loan, RunningCosts};
use super::market::Market;
use super::options::Options;

/// Months of history kept for the statement.
pub const HISTORY_MONTHS: usize = 36;
/// The most months a single `advance` catches up (a long skip must not freeze the game).
pub const MAX_CATCH_UP: i64 = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owned {
    pub id: String,
    pub bought_month: i64,
    pub bought_price: i64,
    pub condition: u32,
    pub upgrades: Vec<String>,
    pub insured: bool,
    pub loan: Option<Loan>,
    /// Missed payments in a row.
    pub arrears: u32,
    /// Monthly income from an NPC tenant (0: none). Not the rent the player pays for a lease.
    pub tenant_rent: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonthSummary {
    pub month: i64,
    pub income: i64,
    pub expense: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub seed: u64,
    /// The month the bills were last run for.
    pub last_month: Option<i64>,
    pub market: Market,
    pub owned: Vec<Owned>,
    pub history: Vec<MonthSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnknownProperty,
    AlreadyOwned,
    NotOwned,
    NotEnoughMoney { needed: i64, available: i64 },
    DownPaymentTooLow { minimum: i64 },
    BadTerm,
    LoansOff,
    UnknownUpgrade,
    AlreadyInstalled,
    NothingToDo,
    InArrears,
    TooRunDownForTenant,
}

/// How a purchase is paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payment {
    Cash,
    Financed { down: i64, months: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub price: i64,
    pub min_down: i64,
    pub running: RunningCosts,
}

/// A checked purchase: charge `charge`, then `commit_buy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Purchase {
    pub id: String,
    pub price: i64,
    pub charge: i64,
    pub loan: Option<Loan>,
    pub condition: u32,
}

/// A checked sale: credit `net` (charge if negative), then `commit_sell`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sale {
    pub id: String,
    pub value: i64,
    pub fee: i64,
    pub payoff: i64,
    pub net: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Upgrade(&'static str),
    Renovation,
}

/// A checked piece of work on a property: charge `cost`, then `commit_work`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub id: String,
    pub kind: WorkKind,
    pub cost: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BillKind {
    /// Utilities, tax and insurance.
    Running,
    /// A loan instalment.
    Loan,
    /// Income from an NPC tenant coming in.
    TenantIncome,
}

/// One monthly item for the game side: charge `amount` (credit for tenant income), then `settle`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bill {
    pub month: i64,
    pub id: String,
    pub kind: BillKind,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settled {
    Booked,
    /// The payment was missed; this many months in a row now.
    Missed(u32),
    /// The running costs of a financed property were missed; the month is counted by the
    /// instalment, so this one adds no arrears.
    Unpaid,
    /// Too many missed payments: the bank took the property.
    Foreclosed(String),
}

impl State {
    pub fn new(seed: u64, catalog: &Catalog) -> State {
        State {
            seed,
            last_month: None,
            market: Market::new(catalog.districts().iter().map(String::as_str)),
            owned: Vec::new(),
            history: Vec::new(),
        }
    }

    pub fn owned(&self, id: &str) -> Option<&Owned> {
        self.owned.iter().find(|o| o.id == id)
    }

    fn owned_mut(&mut self, id: &str) -> Option<&mut Owned> {
        self.owned.iter_mut().find(|o| o.id == id)
    }

    pub fn garage_slots(&self, catalog: &Catalog, id: &str) -> u32 {
        self.bonus(catalog, id, |p| p.garage_slots, |u| u.garage_bonus)
    }

    pub fn storage_slots(&self, catalog: &Catalog, id: &str) -> u32 {
        self.bonus(catalog, id, |p| p.storage_slots, |u| u.storage_bonus)
    }

    /// Protection against burglary: from the property's own features and its upgrades.
    pub fn security(&self, catalog: &Catalog, id: &str) -> u32 {
        let own = catalog.get(id).map_or(0, |p| {
            u32::from(p.has("alarm_basic")) + 3 * u32::from(p.has("alarm_pro"))
        });
        own + self.bonus(catalog, id, |_| 0, |u| u.security)
    }

    fn bonus(
        &self,
        catalog: &Catalog,
        id: &str,
        base: fn(&Property) -> u32,
        extra: fn(&catalog::Upgrade) -> u32,
    ) -> u32 {
        let Some(p) = catalog.get(id) else { return 0 };
        let upgrades = self.owned(id).map_or(0, |o| {
            o.upgrades
                .iter()
                .filter_map(|u| catalog::upgrade(u))
                .map(extra)
                .sum()
        });
        base(p) + upgrades
    }

    /// The price today and what a buyer needs to know.
    pub fn quote(
        &self,
        catalog: &Catalog,
        options: &Options,
        id: &str,
        progress: u32,
    ) -> Result<Quote, Refusal> {
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let price = economy::purchase_price(
            p.base_price,
            options,
            progress,
            self.market.get(&p.district),
        );
        Ok(Quote {
            price,
            min_down: price * economy::MIN_DOWN_PERCENT / 100,
            running: economy::running_costs(p.base_price, options.running_costs, true),
        })
    }

    /// Checks a purchase against the rules and the money the player has (`available`).
    pub fn prepare_buy(
        &self,
        catalog: &Catalog,
        options: &Options,
        id: &str,
        progress: u32,
        payment: Payment,
        available: i64,
    ) -> Result<Purchase, Refusal> {
        let quote = self.quote(catalog, options, id, progress)?;
        if self.owned(id).is_some() {
            return Err(Refusal::AlreadyOwned);
        }
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let (charge, loan) = match payment {
            Payment::Cash => (quote.price, None),
            Payment::Financed { down, months } => {
                let rate = economy::annual_rate_bp(options.interest).ok_or(Refusal::LoansOff)?;
                if !(economy::MIN_TERM_MONTHS..=economy::MAX_TERM_MONTHS).contains(&months) {
                    return Err(Refusal::BadTerm);
                }
                if down < quote.min_down {
                    return Err(Refusal::DownPaymentTooLow {
                        minimum: quote.min_down,
                    });
                }
                let down = down.min(quote.price);
                let principal = quote.price - down;
                (
                    down,
                    (principal > 0).then(|| Loan::new(principal, rate, months)),
                )
            }
        };
        if charge > available {
            return Err(Refusal::NotEnoughMoney {
                needed: charge,
                available,
            });
        }
        Ok(Purchase {
            id: id.to_string(),
            price: quote.price,
            charge,
            loan,
            condition: p.condition,
        })
    }

    /// Records a purchase the game side has charged.
    pub fn commit_buy(&mut self, purchase: Purchase, month_index: i64) {
        self.owned.push(Owned {
            id: purchase.id,
            bought_month: month_index,
            bought_price: purchase.price,
            condition: purchase.condition,
            upgrades: Vec::new(),
            insured: true,
            loan: purchase.loan,
            arrears: 0,
            tenant_rent: 0,
        });
    }

    /// Checks a sale: what the property fetches, the agent's cut and the loan that is paid off.
    pub fn prepare_sell(&self, catalog: &Catalog, id: &str) -> Result<Sale, Refusal> {
        let o = self.owned(id).ok_or(Refusal::NotOwned)?;
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let resale: i64 = o
            .upgrades
            .iter()
            .filter_map(|u| catalog::upgrade(u))
            .map(|u| p.base_price * u.cost_per_mille / 1000 * u.resale_percent / 100)
            .sum();
        let value = economy::sale_value(
            p.base_price,
            self.market.get(&p.district),
            o.condition,
            resale,
        );
        let fee = economy::broker_fee(value);
        let payoff = o.loan.map_or(0, |l| l.left);
        Ok(Sale {
            id: id.to_string(),
            value,
            fee,
            payoff,
            net: value - fee - payoff,
        })
    }

    pub fn commit_sell(&mut self, sale: &Sale) {
        self.owned.retain(|o| o.id != sale.id);
    }

    pub fn prepare_upgrade(
        &self,
        catalog: &Catalog,
        id: &str,
        upgrade_id: &str,
        available: i64,
    ) -> Result<Work, Refusal> {
        let o = self.owned(id).ok_or(Refusal::NotOwned)?;
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let u = catalog::upgrade(upgrade_id).ok_or(Refusal::UnknownUpgrade)?;
        if o.upgrades.iter().any(|x| x == u.id) {
            return Err(Refusal::AlreadyInstalled);
        }
        let cost = p.base_price * u.cost_per_mille / 1000;
        if cost > available {
            return Err(Refusal::NotEnoughMoney {
                needed: cost,
                available,
            });
        }
        Ok(Work {
            id: id.to_string(),
            kind: WorkKind::Upgrade(u.id),
            cost,
        })
    }

    pub fn prepare_renovation(
        &self,
        catalog: &Catalog,
        id: &str,
        available: i64,
    ) -> Result<Work, Refusal> {
        let o = self.owned(id).ok_or(Refusal::NotOwned)?;
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        if o.condition >= 1000 {
            return Err(Refusal::NothingToDo);
        }
        let cost = economy::renovation_cost(p.base_price, o.condition);
        if cost > available {
            return Err(Refusal::NotEnoughMoney {
                needed: cost,
                available,
            });
        }
        Ok(Work {
            id: id.to_string(),
            kind: WorkKind::Renovation,
            cost,
        })
    }

    pub fn commit_work(&mut self, work: &Work) {
        if let Some(o) = self.owned_mut(&work.id) {
            match work.kind {
                WorkKind::Upgrade(u) => o.upgrades.push(u.to_string()),
                WorkKind::Renovation => o.condition = 1000,
            }
        }
    }

    /// Finds a tenant: allowed for a property in decent shape; the rent is 0.35 percent of the
    /// catalog price a month.
    pub fn let_to_tenant(&mut self, catalog: &Catalog, id: &str) -> Result<i64, Refusal> {
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let o = self.owned_mut(id).ok_or(Refusal::NotOwned)?;
        if o.condition < 600 {
            return Err(Refusal::TooRunDownForTenant);
        }
        o.tenant_rent = p.base_price * 35 / 10_000;
        Ok(o.tenant_rent)
    }

    pub fn end_tenancy(&mut self, id: &str) {
        if let Some(o) = self.owned_mut(id) {
            o.tenant_rent = 0;
        }
    }

    /// The date moves on. Runs every month that has passed since the last call (at most
    /// [`MAX_CATCH_UP`]): the market moves, properties age, and the bills are handed out.
    pub fn advance(&mut self, catalog: &Catalog, options: &Options, today: GameDate) -> Vec<Bill> {
        let now = today.month_index();
        let Some(last) = self.last_month else {
            self.last_month = Some(now);
            return Vec::new();
        };
        if now < last {
            // the clock went back (an older save): do not bill twice
            self.last_month = Some(now);
            return Vec::new();
        }
        let mut bills = Vec::new();
        let from = (last + 1).max(now - MAX_CATCH_UP + 1);
        for month in from..=now {
            let owned_districts: Vec<(String, bool)> = self
                .owned
                .iter()
                .filter_map(|o| {
                    catalog
                        .get(&o.id)
                        .map(|p| (p.district.clone(), o.condition >= 900))
                })
                .collect();
            let improved = |d: &str| {
                owned_districts
                    .iter()
                    .filter(|(x, good)| x == d && *good)
                    .count() as u32
            };
            self.market.step(self.seed, month, &improved);
            for o in &mut self.owned {
                o.condition = economy::decay(o.condition);
                let Some(p) = catalog.get(&o.id) else {
                    continue;
                };
                let costs = economy::running_costs(p.base_price, options.running_costs, o.insured);
                if costs.total() > 0 {
                    bills.push(Bill {
                        month,
                        id: o.id.clone(),
                        kind: BillKind::Running,
                        amount: costs.total(),
                    });
                }
                if let Some(loan) = &o.loan {
                    bills.push(Bill {
                        month,
                        id: o.id.clone(),
                        kind: BillKind::Loan,
                        amount: loan.due(),
                    });
                }
                if o.tenant_rent > 0 {
                    bills.push(Bill {
                        month,
                        id: o.id.clone(),
                        kind: BillKind::TenantIncome,
                        amount: o.tenant_rent,
                    });
                }
            }
        }
        self.last_month = Some(now);
        bills
    }

    fn summary(&mut self, month: i64) -> &mut MonthSummary {
        if !self.history.iter().any(|m| m.month == month) {
            self.history.push(MonthSummary {
                month,
                ..MonthSummary::default()
            });
            self.history.sort_by_key(|m| m.month);
            if self.history.len() > HISTORY_MONTHS {
                self.history.remove(0);
            }
        }
        self.history
            .iter_mut()
            .find(|m| m.month == month)
            .expect("just added")
    }

    /// The game side reports what happened to a bill.
    pub fn settle(&mut self, bill: &Bill, paid: bool) -> Settled {
        match bill.kind {
            BillKind::TenantIncome => {
                self.summary(bill.month).income += bill.amount;
                return Settled::Booked;
            }
            BillKind::Running | BillKind::Loan if paid => {
                self.summary(bill.month).expense += bill.amount;
                if let Some(o) = self.owned_mut(&bill.id) {
                    if bill.kind == BillKind::Loan {
                        if let Some(loan) = &mut o.loan {
                            loan.pay();
                            if loan.is_paid_off() {
                                o.loan = None;
                            }
                        }
                    }
                    if bill.kind == BillKind::Loan || o.loan.is_none() {
                        o.arrears = 0;
                    }
                }
                return Settled::Booked;
            }
            _ => {}
        }
        // missed: one bill a month counts towards the grace period (the instalment if there is a
        // loan, otherwise the running costs), so the grace is counted in months, not in bills
        let Some(o) = self.owned_mut(&bill.id) else {
            return Settled::Booked;
        };
        if bill.kind == BillKind::Running && o.loan.is_some() {
            return Settled::Unpaid;
        }
        o.arrears += 1;
        let n = o.arrears;
        if n > economy::GRACE_MONTHS {
            self.owned.retain(|x| x.id != bill.id);
            return Settled::Foreclosed(bill.id.clone());
        }
        Settled::Missed(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> (Catalog, Options, State) {
        let (c, notes) = catalog::parse(catalog::SAMPLE);
        assert!(notes.is_empty());
        let s = State::new(99, &c);
        (c, Options::default(), s)
    }

    fn buy(s: &mut State, c: &Catalog, o: &Options, id: &str, payment: Payment) -> Purchase {
        let p = s.prepare_buy(c, o, id, 0, payment, i64::MAX).unwrap();
        s.commit_buy(p.clone(), 24_000);
        p
    }

    #[test]
    fn a_cash_purchase_is_checked_then_recorded() {
        let (c, o, mut s) = world();
        let q = s.quote(&c, &o, "bungalow_03", 0).unwrap();
        assert_eq!((q.price, q.min_down), (1_250_000, 250_000));
        assert_eq!(
            s.prepare_buy(&c, &o, "bungalow_03", 0, Payment::Cash, 1_000_000),
            Err(Refusal::NotEnoughMoney {
                needed: 1_250_000,
                available: 1_000_000
            })
        );
        assert!(s.owned.is_empty(), "preparing changes nothing");
        let p = buy(&mut s, &c, &o, "bungalow_03", Payment::Cash);
        assert_eq!((p.charge, p.loan), (1_250_000, None));
        assert_eq!(s.owned("bungalow_03").unwrap().condition, 700);
        assert_eq!(
            s.prepare_buy(&c, &o, "bungalow_03", 0, Payment::Cash, i64::MAX),
            Err(Refusal::AlreadyOwned)
        );
        assert_eq!(s.quote(&c, &o, "castle", 0), Err(Refusal::UnknownProperty));
    }

    #[test]
    fn financing_needs_a_down_payment_a_sane_term_and_loans_switched_on() {
        let (c, mut o, s) = world();
        let ok = Payment::Financed {
            down: 300_000,
            months: 120,
        };
        let p = s
            .prepare_buy(&c, &o, "bungalow_03", 0, ok, 300_000)
            .unwrap();
        let loan = p.loan.unwrap();
        assert_eq!(
            (p.charge, loan.left, loan.months_left),
            (300_000, 950_000, 120)
        );
        assert!(loan.payment > 10_000);
        let low = Payment::Financed {
            down: 100_000,
            months: 120,
        };
        assert_eq!(
            s.prepare_buy(&c, &o, "bungalow_03", 0, low, i64::MAX),
            Err(Refusal::DownPaymentTooLow { minimum: 250_000 })
        );
        let short = Payment::Financed {
            down: 300_000,
            months: 3,
        };
        assert_eq!(
            s.prepare_buy(&c, &o, "bungalow_03", 0, short, i64::MAX),
            Err(Refusal::BadTerm)
        );
        let all = Payment::Financed {
            down: 5_000_000,
            months: 60,
        };
        let p = s
            .prepare_buy(&c, &o, "bungalow_03", 0, all, i64::MAX)
            .unwrap();
        assert_eq!(
            (p.charge, p.loan),
            (1_250_000, None),
            "a down payment above the price is just cash"
        );
        o.interest = crate::core::options::Level::Off;
        assert_eq!(
            s.prepare_buy(&c, &o, "bungalow_03", 0, ok, i64::MAX),
            Err(Refusal::LoansOff)
        );
    }

    #[test]
    fn selling_pays_off_the_loan_and_the_agent() {
        let (c, o, mut s) = world();
        buy(
            &mut s,
            &c,
            &o,
            "bungalow_03",
            Payment::Financed {
                down: 250_000,
                months: 120,
            },
        );
        let sale = s.prepare_sell(&c, "bungalow_03").unwrap();
        // condition 700: value = 1,250,000 * (500 + 350)/1000 = 1,062,500
        assert_eq!(sale.value, 1_062_500);
        assert_eq!((sale.fee, sale.payoff), (31_875, 1_000_000));
        assert_eq!(sale.net, 1_062_500 - 31_875 - 1_000_000);
        s.commit_sell(&sale);
        assert!(s.owned.is_empty());
        assert_eq!(s.prepare_sell(&c, "bungalow_03"), Err(Refusal::NotOwned));
    }

    #[test]
    fn upgrades_add_space_and_security_and_come_back_on_sale() {
        let (c, o, mut s) = world();
        buy(&mut s, &c, &o, "loft_01", Payment::Cash);
        assert_eq!(
            (
                s.garage_slots(&c, "loft_01"),
                s.storage_slots(&c, "loft_01"),
                s.security(&c, "loft_01")
            ),
            (2, 20, 1)
        );
        let w = s
            .prepare_upgrade(&c, "loft_01", "garage_extension", i64::MAX)
            .unwrap();
        assert_eq!(w.cost, 21_000);
        s.commit_work(&w);
        assert_eq!(s.garage_slots(&c, "loft_01"), 6);
        assert_eq!(
            s.prepare_upgrade(&c, "loft_01", "garage_extension", i64::MAX),
            Err(Refusal::AlreadyInstalled)
        );
        assert_eq!(
            s.prepare_upgrade(&c, "loft_01", "moat", i64::MAX),
            Err(Refusal::UnknownUpgrade)
        );
        assert_eq!(
            s.prepare_upgrade(&c, "loft_01", "alarm_pro", 10),
            Err(Refusal::NotEnoughMoney {
                needed: 8_750,
                available: 10
            })
        );
        let w = s
            .prepare_upgrade(&c, "loft_01", "alarm_pro", i64::MAX)
            .unwrap();
        s.commit_work(&w);
        assert_eq!(s.security(&c, "loft_01"), 4);
        let with = s.prepare_sell(&c, "loft_01").unwrap().value;
        s.owned_mut("loft_01").unwrap().upgrades.clear();
        assert!(with > s.prepare_sell(&c, "loft_01").unwrap().value);
        assert_eq!(
            s.prepare_upgrade(&c, "castle", "alarm_pro", 1),
            Err(Refusal::NotOwned)
        );
    }

    #[test]
    fn renovation_restores_the_condition_once() {
        let (c, o, mut s) = world();
        buy(&mut s, &c, &o, "fixer_09", Payment::Cash);
        let w = s.prepare_renovation(&c, "fixer_09", i64::MAX).unwrap();
        assert_eq!(w.cost, 6_300);
        s.commit_work(&w);
        assert_eq!(s.owned("fixer_09").unwrap().condition, 1000);
        assert_eq!(
            s.prepare_renovation(&c, "fixer_09", i64::MAX),
            Err(Refusal::NothingToDo)
        );
        assert_eq!(
            s.prepare_renovation(&c, "loft_01", i64::MAX),
            Err(Refusal::NotOwned)
        );
    }

    #[test]
    fn tenants_need_a_decent_property_and_pay_rent() {
        let (c, o, mut s) = world();
        buy(&mut s, &c, &o, "fixer_09", Payment::Cash);
        assert_eq!(
            s.let_to_tenant(&c, "fixer_09"),
            Err(Refusal::TooRunDownForTenant)
        );
        buy(&mut s, &c, &o, "bungalow_03", Payment::Cash);
        assert_eq!(s.let_to_tenant(&c, "bungalow_03"), Ok(4_375));
        s.end_tenancy("bungalow_03");
        assert_eq!(s.owned("bungalow_03").unwrap().tenant_rent, 0);
    }

    fn date(y: i32, m: u32) -> GameDate {
        GameDate::new(y, m, 10).unwrap()
    }

    #[test]
    fn months_pass_with_bills_a_moving_market_and_ageing() {
        let (c, o, mut s) = world();
        assert!(
            s.advance(&c, &o, date(2026, 5)).is_empty(),
            "the first call only sets the month"
        );
        buy(
            &mut s,
            &c,
            &o,
            "bungalow_03",
            Payment::Financed {
                down: 250_000,
                months: 120,
            },
        );
        s.let_to_tenant(&c, "bungalow_03").unwrap();
        assert!(
            s.advance(&c, &o, date(2026, 5)).is_empty(),
            "same month: nothing"
        );
        let bills = s.advance(&c, &o, date(2026, 7));
        assert_eq!(bills.len(), 6, "two months, three bills each: {bills:?}");
        assert_eq!(
            bills.iter().filter(|b| b.kind == BillKind::Running).count(),
            2
        );
        assert_eq!(
            bills
                .iter()
                .find(|b| b.kind == BillKind::Running)
                .unwrap()
                .amount,
            1_125
        );
        assert_eq!(
            bills
                .iter()
                .find(|b| b.kind == BillKind::TenantIncome)
                .unwrap()
                .amount,
            4_375
        );
        assert_eq!(
            s.owned("bungalow_03").unwrap().condition,
            696,
            "two months of ageing"
        );
        assert_eq!(s.last_month, Some(date(2026, 7).month_index()));
        assert_ne!(s.market.get("ocean_view"), 1000, "the market moved");
        assert!(
            s.advance(&c, &o, date(2026, 6)).is_empty(),
            "an older date does not bill again"
        );
        assert_eq!(s.last_month, Some(date(2026, 6).month_index()));
    }

    #[test]
    fn a_long_skip_catches_up_at_most_two_years() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2020, 1));
        buy(&mut s, &c, &o, "loft_01", Payment::Cash);
        let bills = s.advance(&c, &o, date(2030, 1));
        assert_eq!(
            bills.len() as i64,
            MAX_CATCH_UP,
            "one running bill a month, capped"
        );
    }

    #[test]
    fn paid_bills_reduce_the_loan_and_fill_the_statement() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        buy(
            &mut s,
            &c,
            &o,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 12,
            },
        );
        let bills = s.advance(&c, &o, date(2026, 2));
        let loan_before = s.owned("loft_01").unwrap().loan.unwrap().left;
        for b in &bills {
            assert_eq!(s.settle(b, true), Settled::Booked);
        }
        assert!(s.owned("loft_01").unwrap().loan.unwrap().left < loan_before);
        let h = s.history.last().unwrap();
        assert_eq!(h.expense, bills.iter().map(|b| b.amount).sum::<i64>());
        assert_eq!(h.income, 0);
        // twelve payments pay the loan off completely and clear it from the record
        for m in 3..=14 {
            let year = 2026 + (m - 1) / 12;
            let month = (m - 1) % 12 + 1;
            for b in s.advance(&c, &o, date(year, month as u32)) {
                s.settle(&b, true);
            }
        }
        assert!(s.owned("loft_01").unwrap().loan.is_none());
    }

    #[test]
    fn three_missed_payments_are_tolerated_and_the_fourth_loses_the_property() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        buy(
            &mut s,
            &c,
            &o,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        );
        let mut results = Vec::new();
        for m in 2..=5 {
            for b in s.advance(&c, &o, date(2026, m)) {
                if b.kind == BillKind::Loan {
                    results.push(s.settle(&b, false));
                } else {
                    s.settle(&b, true);
                }
            }
        }
        assert_eq!(
            results,
            vec![
                Settled::Missed(1),
                Settled::Missed(2),
                Settled::Missed(3),
                Settled::Foreclosed("loft_01".into())
            ]
        );
        assert!(s.owned.is_empty());
    }

    #[test]
    fn a_month_with_two_missed_bills_counts_once() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        buy(
            &mut s,
            &c,
            &o,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        );
        let results: Vec<Settled> = s
            .advance(&c, &o, date(2026, 2))
            .iter()
            .map(|b| s.settle(b, false))
            .collect();
        assert_eq!(results, vec![Settled::Unpaid, Settled::Missed(1)]);
        assert_eq!(s.owned("loft_01").unwrap().arrears, 1);
    }

    #[test]
    fn a_paid_instalment_clears_the_arrears() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        buy(
            &mut s,
            &c,
            &o,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        );
        let bill = s
            .advance(&c, &o, date(2026, 2))
            .into_iter()
            .find(|b| b.kind == BillKind::Loan)
            .unwrap();
        assert_eq!(s.settle(&bill, false), Settled::Missed(1));
        let bill = s
            .advance(&c, &o, date(2026, 3))
            .into_iter()
            .find(|b| b.kind == BillKind::Loan)
            .unwrap();
        s.settle(&bill, true);
        assert_eq!(s.owned("loft_01").unwrap().arrears, 0);
    }

    #[test]
    fn the_history_keeps_three_years() {
        let (_, _, mut s) = world();
        for m in 0..50 {
            s.summary(m).income += 1;
        }
        assert_eq!(s.history.len(), HISTORY_MONTHS);
        assert_eq!(s.history[0].month, 14);
    }
}
