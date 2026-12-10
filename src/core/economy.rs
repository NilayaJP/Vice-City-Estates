//! Prices, running costs, loans, sales and renovations: pure arithmetic in whole dollars.

use super::options::{Level, Options};

/// The smallest down payment, per cent of the price.
pub const MIN_DOWN_PERCENT: i64 = 20;
pub const MIN_TERM_MONTHS: u32 = 12;
pub const MAX_TERM_MONTHS: u32 = 360;
/// Missed months in a row that are tolerated (with a warning each); the next one evicts the
/// player (a renter loses the lease, an owner gets a forced sale).
pub const GRACE_MONTHS: u32 = 3;
/// Monthly rent per 10,000 of the purchase price (0.30 percent), utilities included.
pub const RENT_PER_10_000: i64 = 30;
/// The deposit of a lease, in monthly rents.
pub const DEPOSIT_MONTHS: i64 = 2;
/// The agent's cut of a sale, per cent.
pub const BROKER_PERCENT: i64 = 3;

/// What a property costs today: the catalog price, the player's price level, the progress of the
/// game (`0..=100`, prices rise up to 50 percent with it so late-game cash does not make
/// everything trivial) and the district's market index. Rounded to ten dollars.
pub fn purchase_price(
    base: i64,
    options: &Options,
    progress_percent: u32,
    market_milli: i32,
) -> i64 {
    list_price(base, options.price_percent, progress_percent, market_milli)
}

/// [`purchase_price`] with the price level given directly (the sale value uses it too, so a
/// home never sells above what the same options ask for it). Counted in `i128`, never
/// negative, at most `i64::MAX`.
pub fn list_price(base: i64, price_percent: u32, progress_percent: u32, market_milli: i32) -> i64 {
    let progress = i128::from(progress_percent.min(100));
    let scaled = i128::from(base) * i128::from(price_percent) / 100;
    let scaled = scaled * (100 + progress / 2) / 100;
    let scaled = scaled * i128::from(market_milli) / 1000;
    ((scaled + 5) / 10 * 10).clamp(0, i128::from(i64::MAX)) as i64
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunningCosts {
    pub utilities: i64,
    pub tax: i64,
    pub insurance: i64,
}

impl RunningCosts {
    pub fn total(&self) -> i64 {
        self.utilities + self.tax + self.insurance
    }
}

/// The monthly costs of a property worth `base`: utilities 0.04 percent, property tax 0.03
/// percent, insurance 0.02 percent (only if insured), all scaled by the player's level.
pub fn running_costs(base: i64, level: Level, insured: bool) -> RunningCosts {
    let part = |per_10_000: i64| base * per_10_000 / 10_000 * level.percent() / 100;
    RunningCosts {
        utilities: part(4),
        tax: part(3),
        insurance: if insured { part(2) } else { 0 },
    }
}

/// The yearly interest in basis points for a loan, `None` when the player turned loans off.
pub fn annual_rate_bp(level: Level) -> Option<i64> {
    match level {
        Level::Off => None,
        Level::Low => Some(350),
        Level::Normal => Some(600),
        Level::High => Some(900),
    }
}

/// The fixed monthly payment (interest and repayment) of an annuity loan, rounded up to a dollar.
pub fn annuity(principal: i64, rate_bp: i64, months: u32) -> i64 {
    let months = months.max(1);
    if rate_bp == 0 {
        return (principal + i64::from(months) - 1) / i64::from(months);
    }
    let r = rate_bp as f64 / 10_000.0 / 12.0;
    let pay = principal as f64 * r / (1.0 - (1.0 + r).powi(-(months as i32)));
    pay.ceil() as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loan {
    pub left: i64,
    pub rate_bp: i64,
    pub payment: i64,
    pub months_left: u32,
}

impl Loan {
    pub fn new(principal: i64, rate_bp: i64, months: u32) -> Loan {
        Loan {
            left: principal,
            rate_bp,
            payment: annuity(principal, rate_bp, months),
            months_left: months,
        }
    }

    /// This month's interest.
    pub fn interest(&self) -> i64 {
        (self.left * self.rate_bp + 60_000) / 120_000
    }

    /// The amount due this month (the last one pays off what is left).
    pub fn due(&self) -> i64 {
        if self.months_left <= 1 {
            self.left + self.interest()
        } else {
            self.payment.min(self.left + self.interest())
        }
    }

    /// Books one payment of `due()`: returns (interest, repayment).
    pub fn pay(&mut self) -> (i64, i64) {
        let interest = self.interest();
        let repaid = (self.due() - interest).min(self.left);
        self.left -= repaid;
        self.months_left = self.months_left.saturating_sub(1);
        (interest, repaid)
    }

    pub fn is_paid_off(&self) -> bool {
        self.left <= 0
    }
}

/// What the property is worth on the market today, before the agent's cut: the catalog price with
/// the district's index, reduced for a poor condition (0 to 1000: at 0 half the price), plus what
/// the upgrades give back.
/// Never negative and never above `i64::MAX` (counted in a wider type, then clamped).
pub fn sale_value(base: i64, market_milli: i32, condition: u32, upgrades_resale: i64) -> i64 {
    let by_market = i128::from(base) * i128::from(market_milli) / 1000;
    let by_condition = by_market * (500 + i128::from(condition.min(1000)) / 2) / 1000;
    (by_condition + i128::from(upgrades_resale)).clamp(0, i128::from(i64::MAX)) as i64
}

/// The agent's cut at the standard [`BROKER_PERCENT`].
pub fn broker_fee(value: i64) -> i64 {
    broker_fee_at(value, BROKER_PERCENT)
}

/// The agent's cut at `percent` (clamped to 0 to 100) of a value (none of a negative one).
pub fn broker_fee_at(value: i64, percent: i64) -> i64 {
    (i128::from(value.max(0)) * i128::from(percent.clamp(0, 100)) / 100) as i64
}

/// What the seller receives: the price minus the loan paid off and the agent's cut, never below
/// zero (a loan larger than that is settled by the sale, like a forced sale).
pub fn sale_net(price: i64, payoff: i64, fee: i64) -> i64 {
    (i128::from(price) - i128::from(payoff.max(0)) - i128::from(fee.max(0)))
        .clamp(0, i128::from(i64::MAX)) as i64
}

/// The monthly rent of a property that costs `price` today, utilities included, scaled by the
/// player's running-cost level. Below owning on a loan, above the bare costs of owning in cash.
pub fn monthly_rent(price: i64, level: Level) -> i64 {
    price * RENT_PER_10_000 / 10_000 * level.percent() / 100
}

/// The deposit for a lease with this monthly rent.
pub fn deposit(rent: i64) -> i64 {
    rent * DEPOSIT_MONTHS
}

/// What an evicted owner receives from the forced sale: the sale value minus the loan that is
/// paid off and the agent's cut, never below zero.
pub fn eviction_payout(value: i64, debt: i64) -> i64 {
    sale_net(value, debt, broker_fee(value))
}

/// What it costs to bring a property back to perfect condition: 4 percent of the base price for
/// a complete wreck, in proportion to the damage.
pub fn renovation_cost(base: i64, condition: u32) -> i64 {
    base * i64::from(1000 - condition.min(1000)) / 1000 * 40 / 1000
}

/// The condition after a month without work (it slips two per mille a month).
pub fn decay(condition: u32) -> u32 {
    condition.saturating_sub(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_price_follows_level_progress_and_market() {
        let o = Options::default();
        assert_eq!(purchase_price(1_250_000, &o, 0, 1000), 1_250_000);
        assert_eq!(
            purchase_price(1_250_000, &o, 100, 1000),
            1_875_000,
            "up to +50 percent"
        );
        assert_eq!(purchase_price(1_000_000, &o, 0, 1200), 1_200_000);
        let cheap = Options {
            price_percent: 50,
            ..Options::default()
        };
        assert_eq!(purchase_price(1_000_000, &cheap, 0, 1000), 500_000);
        assert_eq!(
            purchase_price(12_345, &o, 0, 1000),
            12_350,
            "rounded to ten"
        );
        assert_eq!(
            purchase_price(1_000, &o, 500, 1000),
            1_500,
            "progress is capped at 100"
        );
    }

    #[test]
    fn running_costs_scale_with_the_level_and_insurance() {
        let c = running_costs(1_250_000, Level::Normal, true);
        assert_eq!(
            (c.utilities, c.tax, c.insurance, c.total()),
            (500, 375, 250, 1125)
        );
        assert_eq!(running_costs(1_250_000, Level::Normal, false).total(), 875);
        assert_eq!(running_costs(1_250_000, Level::Off, true).total(), 0);
        assert_eq!(running_costs(1_250_000, Level::High, false).total(), 1312);
        assert!(running_costs(1_250_000, Level::Low, false).total() < 875);
    }

    #[test]
    fn the_loan_payment_matches_the_textbook_value() {
        // 100,000 at 6 percent over 120 months: 1,110.21 a month
        assert_eq!(annuity(100_000, 600, 120), 1111);
        assert_eq!(annuity(120_000, 0, 12), 10_000);
        assert_eq!(annuity(100, 0, 3), 34, "rounded up");
        assert_eq!(annual_rate_bp(Level::Off), None);
        assert!(annual_rate_bp(Level::Low) < annual_rate_bp(Level::High));
    }

    #[test]
    fn a_loan_is_paid_off_to_the_last_dollar() {
        let mut loan = Loan::new(100_000, 600, 120);
        let mut paid = 0;
        let mut months = 0;
        while !loan.is_paid_off() {
            assert!(loan.due() > 0);
            let (interest, repaid) = loan.pay();
            assert!(interest >= 0 && repaid > 0);
            paid += interest + repaid;
            months += 1;
            assert!(months <= 120, "no more than the term");
        }
        assert_eq!(months, 120);
        assert!(
            (130_000..140_000).contains(&paid),
            "about 133k in total, got {paid}"
        );
        assert_eq!(loan.months_left, 0);
    }

    #[test]
    fn a_zero_rate_loan_just_divides() {
        let mut loan = Loan::new(1200, 0, 12);
        assert_eq!((loan.interest(), loan.due()), (0, 100));
        for _ in 0..12 {
            loan.pay();
        }
        assert!(loan.is_paid_off());
    }

    #[test]
    fn sale_value_follows_market_condition_and_upgrades() {
        assert_eq!(sale_value(1_000_000, 1000, 1000, 0), 1_000_000);
        assert_eq!(sale_value(1_000_000, 1000, 0, 0), 500_000);
        assert_eq!(sale_value(1_000_000, 1200, 1000, 0), 1_200_000);
        assert_eq!(sale_value(1_000_000, 1000, 1000, 40_000), 1_040_000);
        assert_eq!(broker_fee(1_000_000), 30_000);
    }

    #[test]
    fn rent_deposit_and_eviction_payout() {
        assert_eq!(monthly_rent(350_000, Level::Normal), 1_050);
        assert_eq!(monthly_rent(350_000, Level::Low), 525);
        assert_eq!(monthly_rent(350_000, Level::High), 1_575);
        assert_eq!(monthly_rent(350_000, Level::Off), 0);
        assert_eq!(deposit(1_050), 2_100);
        assert_eq!(
            eviction_payout(1_000_000, 200_000),
            1_000_000 - 200_000 - broker_fee(1_000_000)
        );
        assert_eq!(eviction_payout(100_000, 500_000), 0, "never below zero");
        assert_eq!(GRACE_MONTHS, 3);
        // rent sits between the bare running costs of owning in cash and owning on a loan
        let price = 350_000;
        let rent = monthly_rent(price, Level::Normal);
        assert!(rent > running_costs(price, Level::Normal, true).total());
        let loan = Loan::new(price * 80 / 100, 600, 240);
        assert!(rent < loan.payment + running_costs(price, Level::Normal, true).total());
    }

    #[test]
    fn renovating_a_wreck_costs_four_percent_and_a_clean_house_nothing() {
        assert_eq!(renovation_cost(1_000_000, 0), 40_000);
        assert_eq!(renovation_cost(1_000_000, 500), 20_000);
        assert_eq!(renovation_cost(1_000_000, 1000), 0);
        assert_eq!(decay(10), 8);
        assert_eq!(decay(1), 0);
    }
}
