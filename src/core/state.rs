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
use super::market::{self, Market};
use super::offers::Offer;
use super::options::Options;
use super::storage::{Capacity, Goods, Stash, MAX_CUSTODY_ENTRIES};
use super::upgrades::{self, Improvements, Kind, UpgradeRefusal};

/// Months of history kept for the statement.
pub const HISTORY_MONTHS: usize = 36;
/// The most months a single `advance` catches up (a long skip must not freeze the game).
pub const MAX_CATCH_UP: i64 = 24;
/// No home is worth more than this, whatever the catalog, the market and the upgrades say.
pub const MAX_VALUE: i64 = 10_000_000_000_000;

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

/// A property the player rents: never owned, cannot be sold or upgraded, can be ended any time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub id: String,
    pub since_month: i64,
    /// Monthly rent, utilities included (fixed when the lease starts).
    pub rent: i64,
    /// Refunded when the lease ends, minus open arrears; kept on eviction.
    pub deposit: i64,
    /// Missed months in a row.
    pub arrears: u32,
}

/// The player is looking around inside a property; `door` is where they stood outside.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewing {
    pub id: String,
    pub door: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonthSummary {
    pub month: i64,
    pub income: i64,
    pub expense: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub seed: u64,
    /// The month the bills were last run for.
    pub last_month: Option<i64>,
    pub market: Market,
    pub owned: Vec<Owned>,
    pub leases: Vec<Lease>,
    /// Set while the player views a property from inside (saved, so a crash can be undone).
    pub viewing: Option<Viewing>,
    pub history: Vec<MonthSummary>,
    /// The stash of each home that has something in it (empty stashes are not kept).
    pub stashes: Vec<Stash>,
    /// Goods of homes the player no longer holds, waiting to be claimed at any home.
    pub custody: Goods,
    /// When the player last travelled between homes ([`super::calendar::Clock::minute_index`]).
    pub last_travel: Option<i64>,
    /// A fast-travel fare the game took but did not give back yet; credited by the next tick.
    pub refund_pending: i64,
    /// A stash or safe change was recorded but the game did not confirm saving afterwards.
    pub game_save_pending: bool,
    /// Upgrade levels and furnishing of held homes (only non-empty ones are kept).
    pub improvements: Vec<Improvements>,
    /// A buyer's offer for an owned home, open until its last day.
    pub offer: Option<Offer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnknownProperty,
    AlreadyOwned,
    NotOwned,
    NotEnoughMoney {
        needed: i64,
        available: i64,
    },
    DownPaymentTooLow {
        minimum: i64,
    },
    BadTerm,
    LoansOff,
    UnknownUpgrade,
    AlreadyInstalled,
    NothingToDo,
    InArrears,
    TooRunDownForTenant,
    AlreadyRented,
    NotRented,
    /// The property has no walkable interior and is not offered.
    NoInterior,
    /// Not offered: nobody has checked yet whether the house is usable.
    NotChecked,
    /// Not offered: a visit found the house is not usable.
    NotUsable,
    /// Not offered: a doorless house without a spot to come back out to.
    NoDoorSpot,
    /// The player must stand at the property's entrance.
    NotAtEntrance,
    /// The game could not move the player in or out right now.
    DoorFailed,
    /// Not while a viewing is open.
    WhileViewing,
    /// Not while the player is wanted or fighting.
    NotCalm,
    /// No buyer's offer is open for that home.
    NoOffer,
    /// The game is still moving the player for the mod.
    Moving,
}

impl From<catalog::Unavailable> for Refusal {
    fn from(u: catalog::Unavailable) -> Refusal {
        match u {
            catalog::Unavailable::NotChecked => Refusal::NotChecked,
            catalog::Unavailable::NotUsable => Refusal::NotUsable,
            catalog::Unavailable::NoInterior => Refusal::NoInterior,
            catalog::Unavailable::NoDoorSpot => Refusal::NoDoorSpot,
        }
    }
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

/// A checked sale: credit `net` (never negative), then `commit_sell`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sale {
    pub id: String,
    pub value: i64,
    pub fee: i64,
    pub payoff: i64,
    pub net: i64,
}

/// A checked lease: charge `deposit` (the first rent comes with the next monthly bill), then
/// `commit_rent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rental {
    pub id: String,
    pub rent: i64,
    pub deposit: i64,
}

/// A checked end of a lease: credit `refund`, then `commit_end_lease`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseEnd {
    pub id: String,
    pub refund: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Upgrade(&'static str),
    Renovation,
}

/// The options that scale prices, so a home never sells above what the same options ask for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueScale {
    /// The `price_percent` option.
    pub price_percent: u32,
    /// The player's progress, 0 to 100.
    pub progress: u32,
}

impl ValueScale {
    /// Catalog prices as they are.
    pub const NEUTRAL: ValueScale = ValueScale {
        price_percent: 100,
        progress: 0,
    };

    pub fn new(options: &Options, progress: u32) -> ValueScale {
        ValueScale {
            price_percent: options.price_percent,
            progress,
        }
    }
}

/// A checked upgrade level: charge `cost`, then `commit_level`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelPlan {
    pub id: String,
    pub kind: Kind,
    /// The level reached.
    pub level: u8,
    pub cost: i64,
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
    /// The rent of a property the player leases.
    Lease,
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
    /// Too many missed rents: the lease ended and the deposit is kept.
    Evicted {
        id: String,
    },
    /// Too many missed payments by an owner: the bank sold the property and pays out what is
    /// left after the loan and the agent (`payout`). Prepared only: the property stays until the
    /// game side has credited the payout and called `commit_forced_sale`.
    ForcedSale {
        id: String,
        payout: i64,
    },
}

impl State {
    pub fn new(seed: u64, catalog: &Catalog) -> State {
        State {
            seed,
            last_month: None,
            market: Market::new(catalog.districts().iter().map(String::as_str)),
            owned: Vec::new(),
            leases: Vec::new(),
            viewing: None,
            history: Vec::new(),
            stashes: Vec::new(),
            custody: Goods::default(),
            last_travel: None,
            refund_pending: 0,
            game_save_pending: false,
            improvements: Vec::new(),
            offer: None,
        }
    }

    /// The player owns or rents the property (also while the bank is selling it).
    pub fn holds(&self, id: &str) -> bool {
        self.owned(id).is_some() || self.lease(id).is_some()
    }

    /// What the stash of `id` holds (empty if nothing).
    pub fn stash(&self, id: &str) -> Option<&Goods> {
        self.stashes.iter().find(|s| s.id == id).map(|s| &s.goods)
    }

    /// Changes the stash of `id` (made if missing); an empty stash is dropped afterwards.
    pub fn with_stash<R>(&mut self, id: &str, f: impl FnOnce(&mut Goods) -> R) -> R {
        let at = match self.stashes.iter().position(|s| s.id == id) {
            Some(at) => at,
            None => {
                self.stashes.push(Stash {
                    id: id.to_string(),
                    goods: Goods::default(),
                });
                self.stashes.len() - 1
            }
        };
        let r = f(&mut self.stashes[at].goods);
        if self.stashes[at].goods.is_empty() {
            self.stashes.remove(at);
        }
        r
    }

    /// Stash slots and safe limit of a property: the catalog's, plus the slots of upgrades (an
    /// owner's), at most [`catalog::MAX_STORAGE_SLOTS`]. A property with no slots of its own
    /// (`storage 0`) gets none from upgrades either.
    pub fn stash_capacity(&self, catalog: &Catalog, id: &str) -> Capacity {
        let Some(p) = catalog.get(id) else {
            return Capacity { slots: 0, safe: 0 };
        };
        let slots = if p.storage_slots == 0 {
            0
        } else {
            self.storage_slots(catalog, id)
                .min(catalog::MAX_STORAGE_SLOTS)
        };
        let slots = slots
            .saturating_add(upgrades::storage_bonus(p, self.level(id, Kind::Storage)))
            .min(catalog::MAX_STORAGE_SLOTS);
        Capacity {
            slots,
            safe: p.safe_limit.max(0),
        }
    }

    /// The upgrades and furnishing of a home (`None`: nothing done there).
    pub fn improvements(&self, id: &str) -> Option<&Improvements> {
        self.improvements.iter().find(|i| i.id == id)
    }

    /// Changes the improvements of `id` (made if missing); empty ones are dropped afterwards.
    pub fn with_improvements<R>(&mut self, id: &str, f: impl FnOnce(&mut Improvements) -> R) -> R {
        let at = match self.improvements.iter().position(|i| i.id == id) {
            Some(at) => at,
            None => {
                self.improvements.push(Improvements {
                    id: id.to_string(),
                    ..Improvements::default()
                });
                self.improvements.len() - 1
            }
        };
        let r = f(&mut self.improvements[at]);
        if self.improvements[at].is_empty() {
            self.improvements.remove(at);
        }
        r
    }

    /// The level of an upgrade that counts now: an owner's as fitted, a renter's at most what a
    /// renter may fit, 0 for a home not held.
    pub fn level(&self, id: &str, kind: Kind) -> u8 {
        let Some(imp) = self.improvements(id) else {
            return 0;
        };
        let level = imp.levels.get(kind);
        if self.owned(id).is_some() {
            level
        } else if self.lease(id).is_some() {
            level.min(kind.renter_max())
        } else {
            0
        }
    }

    /// How well the player rests at the home: the catalog's level, one more with comfort 3.
    pub fn rest_level(&self, catalog: &Catalog, id: &str) -> u8 {
        catalog.get(id).map_or(0, |p| {
            upgrades::rest_with_comfort(p.rest_level(), self.level(id, Kind::Comfort))
        })
    }

    /// Outdoor parking places the parking upgrade adds to the first outdoor zone.
    pub fn parking_bonus(&self, catalog: &Catalog, id: &str) -> u32 {
        catalog.get(id).map_or(0, |p| {
            upgrades::parking_bonus(p, self.level(id, Kind::Parking))
        })
    }

    /// Drops the improvements of homes the player no longer holds (sold, lease ended, lost) and
    /// returns them, so the game side can switch their furnishing off. Nothing is refunded.
    pub fn sweep_improvements(&mut self) -> Vec<Improvements> {
        let (kept, gone): (Vec<Improvements>, Vec<Improvements>) =
            std::mem::take(&mut self.improvements)
                .into_iter()
                .partition(|i| self.owned(&i.id).is_some() || self.lease(&i.id).is_some());
        self.improvements = kept;
        gone
    }

    /// Checks the next level of an upgrade at a held home (not one the bank is selling): the
    /// level it reaches and what it costs. Nothing changes yet.
    pub fn prepare_level(
        &self,
        catalog: &Catalog,
        options: &Options,
        id: &str,
        kind: Kind,
        available: i64,
    ) -> Result<LevelPlan, UpgradeRefusal> {
        let p = catalog.get(id).ok_or(UpgradeRefusal::NotHeld)?;
        let renter = match (self.owned(id), self.lease(id)) {
            (Some(_), _) if self.in_forced_sale(id) => return Err(UpgradeRefusal::NotHeld),
            (Some(_), _) => false,
            (None, Some(_)) => true,
            (None, None) => return Err(UpgradeRefusal::NotHeld),
        };
        let levels = self.improvements(id).map(|i| i.levels).unwrap_or_default();
        let level = upgrades::check_level(p, &levels, kind, renter)?;
        let cost = upgrades::level_cost(
            p.base_price,
            kind,
            levels.get(kind),
            options.upgrade_cost_percent,
        )
        .ok_or(UpgradeRefusal::MaxLevel)?;
        if cost > available {
            return Err(UpgradeRefusal::NotEnoughMoney {
                needed: cost,
                available,
            });
        }
        Ok(LevelPlan {
            id: id.to_string(),
            kind,
            level,
            cost,
        })
    }

    /// Records a level the game side has charged.
    pub fn commit_level(&mut self, plan: &LevelPlan) {
        self.with_improvements(&plan.id, |i| {
            i.levels.set(plan.kind, plan.level);
            i.spent = i.spent.saturating_add(plan.cost).min(upgrades::MAX_SPENT);
        });
    }

    /// Checks buying a furnishing set at a held home: its price. Nothing changes yet.
    pub fn prepare_set(
        &self,
        catalog: &Catalog,
        id: &str,
        set: &str,
        available: i64,
    ) -> Result<i64, UpgradeRefusal> {
        let p = catalog.get(id).ok_or(UpgradeRefusal::NotHeld)?;
        if !self.holds(id) || self.in_forced_sale(id) {
            return Err(UpgradeRefusal::NotHeld);
        }
        let none = Improvements::default();
        let cost = upgrades::check_buy_set(p, self.improvements(id).unwrap_or(&none), set)?;
        if cost > available {
            return Err(UpgradeRefusal::NotEnoughMoney {
                needed: cost,
                available,
            });
        }
        Ok(cost)
    }

    /// Records a furnishing set the game side has charged (switched off until switched on).
    pub fn commit_set(&mut self, id: &str, set: &str) {
        self.with_improvements(id, |i| {
            if !i.sets.iter().any(|s| s == set) && i.sets.len() < catalog::MAX_FURNISH_SETS {
                i.sets.push(set.to_string());
            }
        });
    }

    /// Records that the game switched a bought set on or off.
    pub fn record_set_active(&mut self, id: &str, set: &str, active: bool) {
        self.with_improvements(id, |i| {
            let owned = i.sets.iter().any(|s| s == set);
            i.active.retain(|s| s != set);
            if active && owned {
                i.active.push(set.to_string());
            }
        });
    }

    /// Moves the stashes of properties the player no longer holds into custody. Returns the ids
    /// moved and the ids custody could not take (its limits); those stay where they are, to try
    /// again later.
    pub fn sweep_to_custody(&mut self) -> (Vec<String>, Vec<String>) {
        let (mut moved, mut refused, mut kept) = (Vec::new(), Vec::new(), Vec::new());
        for s in std::mem::take(&mut self.stashes) {
            if self.holds(&s.id) {
                kept.push(s);
            } else if self.custody.absorb(&s.goods, MAX_CUSTODY_ENTRIES) {
                moved.push(s.id);
            } else {
                refused.push(s.id.clone());
                kept.push(s);
            }
        }
        self.stashes = kept;
        (moved, refused)
    }

    pub fn owned(&self, id: &str) -> Option<&Owned> {
        self.owned.iter().find(|o| o.id == id)
    }

    pub fn lease(&self, id: &str) -> Option<&Lease> {
        self.leases.iter().find(|l| l.id == id)
    }

    fn lease_mut(&mut self, id: &str) -> Option<&mut Lease> {
        self.leases.iter_mut().find(|l| l.id == id)
    }

    /// The player holds the property, owned or leased: refused if so.
    fn check_free(&self, catalog: &Catalog, id: &str) -> Result<(), Refusal> {
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        p.availability().map_err(Refusal::from)?;
        if self.owned(id).is_some() {
            return Err(Refusal::AlreadyOwned);
        }
        if self.lease(id).is_some() {
            return Err(Refusal::AlreadyRented);
        }
        Ok(())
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
        self.check_free(catalog, id)?;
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

    /// Checks a lease: the rent follows today's price, the deposit is charged now.
    pub fn prepare_rent(
        &self,
        catalog: &Catalog,
        options: &Options,
        id: &str,
        progress: u32,
        available: i64,
    ) -> Result<Rental, Refusal> {
        let quote = self.quote(catalog, options, id, progress)?;
        self.check_free(catalog, id)?;
        let rent = economy::monthly_rent(quote.price, options.running_costs);
        let deposit = economy::deposit(rent);
        if deposit > available {
            return Err(Refusal::NotEnoughMoney {
                needed: deposit,
                available,
            });
        }
        Ok(Rental {
            id: id.to_string(),
            rent,
            deposit,
        })
    }

    /// Records a lease whose deposit the game side has charged.
    pub fn commit_rent(&mut self, rental: Rental, month_index: i64) {
        self.leases.push(Lease {
            id: rental.id,
            since_month: month_index,
            rent: rental.rent,
            deposit: rental.deposit,
            arrears: 0,
        });
    }

    /// Checks the end of a lease: the deposit comes back minus the rents still open.
    pub fn prepare_end_lease(&self, id: &str) -> Result<LeaseEnd, Refusal> {
        let l = self.lease(id).ok_or(Refusal::NotRented)?;
        let open = l.rent.saturating_mul(i64::from(l.arrears));
        Ok(LeaseEnd {
            id: id.to_string(),
            refund: (l.deposit - open).max(0),
        })
    }

    pub fn commit_end_lease(&mut self, end: &LeaseEnd) {
        self.leases.retain(|l| l.id != end.id);
    }

    /// What an owned home is worth on the market today: what the same options would ask for it
    /// ([`economy::list_price`]: catalog price, price level, progress, the district's market
    /// index), reduced for a poor condition (never above that price), plus what old-style
    /// upgrades give back and the upgrade bonus (at most what the upgrades cost). Never
    /// negative, at most [`MAX_VALUE`].
    pub fn market_value(
        &self,
        catalog: &Catalog,
        id: &str,
        scale: ValueScale,
    ) -> Result<i64, Refusal> {
        let o = self.owned(id).ok_or(Refusal::NotOwned)?;
        let p = catalog.get(id).ok_or(Refusal::UnknownProperty)?;
        let resale: i128 = o
            .upgrades
            .iter()
            .filter_map(|u| catalog::upgrade(u))
            .map(|u| {
                i128::from(p.base_price) * i128::from(u.cost_per_mille) / 1000
                    * i128::from(u.resale_percent)
                    / 100
            })
            .sum();
        let resale = resale.clamp(0, i128::from(MAX_VALUE)) as i64;
        let list = economy::list_price(
            p.base_price,
            scale.price_percent,
            scale.progress,
            self.market.get(&p.district),
        );
        let value = economy::sale_value(list, market::NEUTRAL, o.condition, resale);
        let bonus = self
            .improvements(id)
            .map_or(0, |i| upgrades::value_bonus(p.base_price, i));
        Ok(value.saturating_add(bonus).clamp(0, MAX_VALUE))
    }

    /// Checks a sale at the standard agent's cut and neutral prices (100 percent, no progress).
    pub fn prepare_sell(&self, catalog: &Catalog, id: &str) -> Result<Sale, Refusal> {
        self.prepare_sale(
            catalog,
            id,
            ValueScale::NEUTRAL,
            economy::BROKER_PERCENT,
            None,
        )
    }

    /// Checks a sale: what the property fetches (its market value, or `price` when a buyer's
    /// offer is accepted), the agent's cut at `fee_percent` and the loan that is paid off. The
    /// player receives the rest, never less than nothing; a larger loan is settled by the sale.
    pub fn prepare_sale(
        &self,
        catalog: &Catalog,
        id: &str,
        scale: ValueScale,
        fee_percent: i64,
        price: Option<i64>,
    ) -> Result<Sale, Refusal> {
        let o = self.owned(id).ok_or(Refusal::NotOwned)?;
        let value = match price {
            Some(p) => p.clamp(0, MAX_VALUE),
            None => self.market_value(catalog, id, scale)?,
        };
        let fee = economy::broker_fee_at(value, fee_percent);
        let payoff = o.loan.map_or(0, |l| l.left.max(0));
        Ok(Sale {
            id: id.to_string(),
            value,
            fee,
            payoff,
            net: economy::sale_net(value, payoff, fee),
        })
    }
    pub fn commit_sell(&mut self, sale: &Sale) {
        self.owned.retain(|o| o.id != sale.id);
        if self.offer.as_ref().is_some_and(|o| o.id == sale.id) {
            self.offer = None;
        }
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
            // the clock went back (an older save or a bad read): bill nothing and keep the last
            // month, so a later good date cannot trigger a long catch-up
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
                    // no more instalments than are left; the amount is today's and the game side
                    // charges the loan's current `due()` when it gets to the bill
                    let billed = bills
                        .iter()
                        .filter(|b| b.kind == BillKind::Loan && b.id == o.id)
                        .count();
                    if (billed as u64) < u64::from(loan.months_left) {
                        bills.push(Bill {
                            month,
                            id: o.id.clone(),
                            kind: BillKind::Loan,
                            amount: loan.due(),
                        });
                    }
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
            for l in &self.leases {
                if l.rent > 0 {
                    bills.push(Bill {
                        month,
                        id: l.id.clone(),
                        kind: BillKind::Lease,
                        amount: l.rent,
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

    /// True while the bill's property is still held the way the bill assumes (a lease bill needs
    /// the lease, the others the ownership). Bills of a property lost earlier in the same batch
    /// are not due any more: the game side must not charge them.
    pub fn still_due(&self, bill: &Bill) -> bool {
        match bill.kind {
            BillKind::Lease => self.lease(&bill.id).is_some(),
            BillKind::Loan => {
                self.owned(&bill.id).is_some_and(|o| o.loan.is_some())
                    && !self.in_forced_sale(&bill.id)
            }
            _ => self.owned(&bill.id).is_some() && !self.in_forced_sale(&bill.id),
        }
    }

    /// The owner missed more months than the grace allows: the bank sells the property as soon
    /// as the payout is credited. Nothing more is billed for it meanwhile.
    pub fn in_forced_sale(&self, id: &str) -> bool {
        self.owned(id)
            .is_some_and(|o| o.arrears > economy::GRACE_MONTHS)
    }

    /// The payout of a pending forced sale (`None` if there is none): credit it, then
    /// `commit_forced_sale`.
    pub fn prepare_forced_sale(&self, catalog: &Catalog, id: &str) -> Option<i64> {
        self.prepare_forced_sale_at(catalog, id, ValueScale::NEUTRAL)
    }

    /// [`State::prepare_forced_sale`] at the player's price level and progress.
    pub fn prepare_forced_sale_at(
        &self,
        catalog: &Catalog,
        id: &str,
        scale: ValueScale,
    ) -> Option<i64> {
        self.in_forced_sale(id)
            .then(|| self.forced_sale_payout(catalog, id, scale))
    }

    pub fn commit_forced_sale(&mut self, id: &str) {
        self.owned.retain(|o| o.id != id);
        if self.offer.as_ref().is_some_and(|o| o.id == id) {
            self.offer = None;
        }
    }

    /// What the bank pays an evicted owner: the sale value minus the loan and the agent's cut.
    /// A property missing from the catalog is valued at its purchase price and condition.
    fn forced_sale_payout(&self, catalog: &Catalog, id: &str, scale: ValueScale) -> i64 {
        let (value, debt) =
            match self.prepare_sale(catalog, id, scale, economy::BROKER_PERCENT, None) {
                Ok(sale) => (sale.value, sale.payoff),
                Err(_) => self.owned(id).map_or((0, 0), |o| {
                    (
                        economy::sale_value(o.bought_price, 1000, o.condition, 0),
                        o.loan.map_or(0, |l| l.left),
                    )
                }),
            };
        economy::eviction_payout(value, debt)
    }

    /// The game side reports what happened to a bill. A bill that is no longer due (see
    /// [`State::still_due`]) changes nothing.
    pub fn settle(&mut self, catalog: &Catalog, bill: &Bill, paid: bool) -> Settled {
        if !self.still_due(bill) {
            return Settled::Booked;
        }
        match bill.kind {
            BillKind::TenantIncome => {
                // only money that arrived is income
                if paid {
                    self.summary(bill.month).income += bill.amount;
                }
                return Settled::Booked;
            }
            BillKind::Lease => {
                if paid {
                    self.summary(bill.month).expense += bill.amount;
                }
                let Some(l) = self.lease_mut(&bill.id) else {
                    return Settled::Booked;
                };
                if paid {
                    l.arrears = 0;
                    return Settled::Booked;
                }
                l.arrears += 1;
                let n = l.arrears;
                if n > economy::GRACE_MONTHS {
                    self.leases.retain(|x| x.id != bill.id);
                    return Settled::Evicted {
                        id: bill.id.clone(),
                    };
                }
                return Settled::Missed(n);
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
            // prepared only: the game side credits the payout, then `commit_forced_sale`
            let payout = self.forced_sale_payout(catalog, &bill.id, ValueScale::NEUTRAL);
            return Settled::ForcedSale {
                id: bill.id.clone(),
                payout,
            };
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
        assert_eq!(
            s.last_month,
            Some(date(2026, 7).month_index()),
            "an older date does not move the clock back"
        );
    }

    #[test]
    fn a_backwards_tick_does_not_cause_a_later_catch_up() {
        let (c, o, mut s) = world();
        buy(&mut s, &c, &o, "loft_01", Payment::Cash);
        s.last_month = Some(100);
        assert!(s
            .advance(&c, &o, GameDate::from_month_index(40, 10))
            .is_empty());
        assert_eq!(s.last_month, Some(100));
        let bills = s.advance(&c, &o, GameDate::from_month_index(101, 10));
        assert!(!bills.is_empty());
        assert!(bills.iter().all(|b| b.month == 101), "{bills:?}");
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
            assert_eq!(s.settle(&c, b, true), Settled::Booked);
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
                s.settle(&c, &b, true);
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
        let mut last_sale = None;
        for m in 2..=5 {
            for b in s.advance(&c, &o, date(2026, m)) {
                if b.kind == BillKind::Loan {
                    last_sale = s.prepare_sell(&c, "loft_01").ok();
                    results.push(s.settle(&c, &b, false));
                } else {
                    s.settle(&c, &b, true);
                }
            }
        }
        let sale = last_sale.unwrap();
        let payout = economy::eviction_payout(sale.value, sale.payoff);
        assert!(payout > 0, "the owner is not left with nothing");
        assert_eq!(
            results,
            vec![
                Settled::Missed(1),
                Settled::Missed(2),
                Settled::Missed(3),
                Settled::ForcedSale {
                    id: "loft_01".into(),
                    payout
                }
            ]
        );
        // prepared only: the property stays until the payout is credited
        assert!(s.in_forced_sale("loft_01"));
        assert_eq!(s.prepare_forced_sale(&c, "loft_01"), Some(payout));
        assert!(
            s.advance(&c, &o, date(2026, 6))
                .iter()
                .all(|b| !s.still_due(b)),
            "nothing more is billed while the sale is pending"
        );
        s.commit_forced_sale("loft_01");
        assert!(s.owned.is_empty());
        assert_eq!(s.prepare_forced_sale(&c, "loft_01"), None);
    }

    #[test]
    fn a_forced_sale_with_a_loan_above_the_value_pays_nothing() {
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
        s.owned_mut("loft_01").unwrap().loan.as_mut().unwrap().left = 5_000_000;
        s.owned_mut("loft_01").unwrap().arrears = GRACE;
        let bill = s
            .advance(&c, &o, date(2026, 2))
            .into_iter()
            .find(|b| b.kind == BillKind::Loan)
            .unwrap();
        assert_eq!(
            s.settle(&c, &bill, false),
            Settled::ForcedSale {
                id: "loft_01".into(),
                payout: 0
            }
        );
    }

    const GRACE: u32 = economy::GRACE_MONTHS;

    fn rent(s: &mut State, c: &Catalog, o: &Options, id: &str) -> Rental {
        let r = s.prepare_rent(c, o, id, 0, i64::MAX).unwrap();
        s.commit_rent(r.clone(), 24_000);
        r
    }

    #[test]
    fn renting_charges_the_deposit_and_blocks_a_second_rent_or_a_buy() {
        let (c, o, mut s) = world();
        let want_rent = economy::monthly_rent(350_000, o.running_costs);
        assert_eq!(
            s.prepare_rent(&c, &o, "loft_01", 0, 100),
            Err(Refusal::NotEnoughMoney {
                needed: economy::deposit(want_rent),
                available: 100
            })
        );
        assert!(s.leases.is_empty(), "preparing changes nothing");
        let r = rent(&mut s, &c, &o, "loft_01");
        assert_eq!(
            (r.rent, r.deposit),
            (want_rent, economy::deposit(want_rent))
        );
        assert_eq!(s.lease("loft_01").unwrap().since_month, 24_000);
        assert_eq!(
            s.prepare_rent(&c, &o, "loft_01", 0, i64::MAX),
            Err(Refusal::AlreadyRented)
        );
        assert_eq!(
            s.prepare_buy(&c, &o, "loft_01", 0, Payment::Cash, i64::MAX),
            Err(Refusal::AlreadyRented)
        );
        buy(&mut s, &c, &o, "villa_07", Payment::Cash);
        assert_eq!(
            s.prepare_rent(&c, &o, "villa_07", 0, i64::MAX),
            Err(Refusal::AlreadyOwned)
        );
        assert_eq!(
            s.prepare_rent(&c, &o, "castle", 0, i64::MAX),
            Err(Refusal::UnknownProperty)
        );
    }

    #[test]
    fn a_property_without_interior_is_not_offered() {
        let (_, o, s) = world();
        let text = catalog::SAMPLE.replace("interior sample_loft_room\n", "");
        let c = catalog::parse(&text).0;
        assert_eq!(
            s.prepare_rent(&c, &o, "loft_01", 0, i64::MAX),
            Err(Refusal::NoInterior)
        );
        assert_eq!(
            s.prepare_buy(&c, &o, "loft_01", 0, Payment::Cash, i64::MAX),
            Err(Refusal::NoInterior)
        );
    }

    #[test]
    fn a_property_not_checked_unusable_or_without_a_way_out_is_not_offered() {
        let (_, o, s) = world();
        for (replacement, refusal) in [
            ("", Refusal::NotChecked),
            ("usable no\n", Refusal::NotUsable),
            ("usable yes\naccess teleport\n", Refusal::NoDoorSpot),
        ] {
            let text = catalog::SAMPLE.replacen(
                "interior sample_loft_room\nusable yes\n",
                &format!("interior sample_loft_room\n{replacement}"),
                1,
            );
            let c = catalog::parse(&text).0;
            assert_eq!(
                s.prepare_rent(&c, &o, "loft_01", 0, i64::MAX),
                Err(refusal.clone())
            );
            assert_eq!(
                s.prepare_buy(&c, &o, "loft_01", 0, Payment::Cash, i64::MAX),
                Err(refusal)
            );
        }
    }

    #[test]
    fn three_missed_rents_are_tolerated_and_the_fourth_evicts() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        let r = rent(&mut s, &c, &o, "loft_01");
        let bills = s.advance(&c, &o, date(2026, 2));
        assert_eq!(bills.len(), 1);
        assert_eq!((bills[0].kind, bills[0].amount), (BillKind::Lease, r.rent));
        assert_eq!(s.settle(&c, &bills[0], false), Settled::Missed(1));
        // a paid month resets the count
        let b = s.advance(&c, &o, date(2026, 3)).remove(0);
        assert_eq!(s.settle(&c, &b, true), Settled::Booked);
        assert_eq!(s.lease("loft_01").unwrap().arrears, 0);
        assert_eq!(s.history.last().unwrap().expense, r.rent);
        let mut results = Vec::new();
        for m in 4..=7 {
            for b in s.advance(&c, &o, date(2026, m)) {
                results.push(s.settle(&c, &b, false));
            }
        }
        assert_eq!(
            results,
            vec![
                Settled::Missed(1),
                Settled::Missed(2),
                Settled::Missed(3),
                Settled::Evicted {
                    id: "loft_01".into()
                }
            ]
        );
        assert!(s.leases.is_empty());
    }

    #[test]
    fn ending_a_lease_refunds_the_deposit_minus_arrears() {
        let (c, o, mut s) = world();
        assert_eq!(s.prepare_end_lease("loft_01"), Err(Refusal::NotRented));
        let r = rent(&mut s, &c, &o, "loft_01");
        let end = s.prepare_end_lease("loft_01").unwrap();
        assert_eq!(end.refund, r.deposit);
        s.leases[0].arrears = 1;
        assert_eq!(
            s.prepare_end_lease("loft_01").unwrap().refund,
            r.deposit - r.rent
        );
        s.leases[0].arrears = 3;
        assert_eq!(s.prepare_end_lease("loft_01").unwrap().refund, 0);
        assert_eq!(s.leases.len(), 1, "preparing changes nothing");
        let end = s.prepare_end_lease("loft_01").unwrap();
        s.commit_end_lease(&end);
        assert!(s.lease("loft_01").is_none());
    }

    #[test]
    fn a_thirty_month_jump_bills_two_years_and_evicts_once() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2020, 1));
        rent(&mut s, &c, &o, "loft_01");
        buy(&mut s, &c, &o, "fixer_09", Payment::Cash);
        let bills = s.advance(&c, &o, date(2022, 7));
        let months: std::collections::BTreeSet<i64> = bills.iter().map(|b| b.month).collect();
        assert_eq!(months.len() as i64, MAX_CATCH_UP);
        let mut outcomes = Vec::new();
        for b in &bills {
            if s.still_due(b) {
                outcomes.push(s.settle(&c, b, false));
            }
        }
        let evictions = outcomes
            .iter()
            .filter(|r| matches!(r, Settled::Evicted { .. }))
            .count();
        let sales = outcomes
            .iter()
            .filter(|r| matches!(r, Settled::ForcedSale { .. }))
            .count();
        assert_eq!((evictions, sales), (1, 1));
        assert!(s.leases.is_empty() && s.in_forced_sale("fixer_09"));
        // settling a bill of a property that is gone books nothing and evicts nothing
        let before = s.clone();
        for b in &bills {
            assert_eq!(s.settle(&c, b, false), Settled::Booked);
        }
        assert_eq!(s, before);
    }

    #[test]
    fn a_catch_up_bills_no_more_instalments_than_are_left() {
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
        s.owned_mut("loft_01")
            .unwrap()
            .loan
            .as_mut()
            .unwrap()
            .months_left = 2;
        let bills = s.advance(&c, &o, date(2026, 5));
        let loans: Vec<&Bill> = bills.iter().filter(|b| b.kind == BillKind::Loan).collect();
        assert_eq!(loans.len(), 2, "{bills:?}");
        assert_eq!(
            bills.iter().filter(|b| b.kind == BillKind::Running).count(),
            4
        );
    }

    #[test]
    fn tenant_income_that_did_not_arrive_is_not_booked() {
        let (c, o, mut s) = world();
        s.advance(&c, &o, date(2026, 1));
        buy(&mut s, &c, &o, "bungalow_03", Payment::Cash);
        s.let_to_tenant(&c, "bungalow_03").unwrap();
        let bill = s
            .advance(&c, &o, date(2026, 2))
            .into_iter()
            .find(|b| b.kind == BillKind::TenantIncome)
            .unwrap();
        assert_eq!(s.settle(&c, &bill, false), Settled::Booked);
        assert_eq!(s.history.iter().map(|m| m.income).sum::<i64>(), 0);
        s.settle(&c, &bill, true);
        assert_eq!(s.history.iter().map(|m| m.income).sum::<i64>(), bill.amount);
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
            .map(|b| s.settle(&c, b, false))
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
        assert_eq!(s.settle(&c, &bill, false), Settled::Missed(1));
        let bill = s
            .advance(&c, &o, date(2026, 3))
            .into_iter()
            .find(|b| b.kind == BillKind::Loan)
            .unwrap();
        s.settle(&c, &bill, true);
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
