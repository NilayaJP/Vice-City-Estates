//! Run 3 of the probe: the player's cash.
//!
//! Money is an item (a stack count) in the player's inventory, and the game changes it through
//! queued transactions that land a frame or more later. Three keys, each one dollar at most:
//!
//! * **NumPad 1** reads the cash: the total the game reports and every cash stack with its raw
//!   header bytes (they show which container group each stack belongs to: wallet or bank).
//! * **NumPad 2** takes one dollar and reads the total again after one and three seconds.
//! * **NumPad 3** gives one dollar back the same way.
//!
//! The plan is plain logic over a [`Purse`], so it is unit-tested without the game; the real
//! purse is [`crate::inventory::GamePurse`].

/// One cash stack in the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    pub count: i64,
    /// The first bytes of the item structure, for working out its container group.
    pub head: Vec<u8>,
}

/// What the purse holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The total the game's own count function reports.
    pub total: i64,
    pub stacks: Vec<Stack>,
}

/// The player's cash as the plan sees it.
pub trait Purse {
    fn read(&mut self) -> Result<Snapshot, String>;
    /// Like [`Purse::read`] without the item headers and the game's total: cheaper, for the bank
    /// checks. The total of such a snapshot is not set.
    /// Asks the game to post its cash event again (sets its one-shot flag); the text says what was
    /// there before.
    fn refresh_displays(&mut self) -> Result<String, String> {
        Err("no refresh path".into())
    }
    /// The refresh flag and the pending-event counter now, for the log.
    fn refresh_state(&mut self) -> Option<String> {
        None
    }
    fn read_counts(&mut self) -> Result<Snapshot, String> {
        self.read()
    }
    /// The wallet: the count the game's own count function keeps for the cash item. Measured
    /// live, it is exactly the cash the screen shows; the stacks also hold the bank and other
    /// groups, so no sum of stacks is the wallet. The host pays from and into this figure only.
    fn wallet(&mut self) -> Result<i64, String> {
        self.read().map(|s| s.total)
    }
    /// The group tag of a stack read with its head: stacks of one group (bank, wallet, others)
    /// share it. `None` when the private file does not say where it sits.
    fn group_tag(&self, _stack: &Stack) -> Option<u32> {
        None
    }
    /// Every item of the player as (item hash, count), one entry per stack (for the live probes).
    fn items(&mut self) -> Result<Vec<(u32, i64)>, String> {
        Err("this purse cannot list items".into())
    }
    /// Queues `n` dollars to be added; `Ok(false)` if the game refused.
    fn give(&mut self, n: u32) -> Result<bool, String>;
    /// Queues `n` dollars to be taken; `Ok(false)` if the game refused.
    fn take(&mut self, n: u32) -> Result<bool, String>;
    /// Changes the count of one cash stack in place (the bank is changed this way, the game's
    /// transactions cannot reach it). Refuses unless the stack still holds `expect`; returns the
    /// count read back right after the write.
    fn adjust_stack(&mut self, index: usize, expect: i64, delta: i64) -> Result<i64, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoneyAction {
    Read,
    Take,
    Give,
    /// One dollar out of / back into the largest cash stack (the bank), by writing its count.
    BankTake,
    BankGive,
    /// Gives one dollar back to the first stack that holds exactly one dollar less than a full
    /// bank stack (the leftover of an interrupted test).
    BankRepair,
    /// Sets the game's refresh flag so HUD, map and phone show the current bank count.
    BankRefresh,
}

/// The experiments never move more than this.
pub const AMOUNT: u32 = 1;
/// When the total is read again after a change.
const RECHECKS_MS: [u64; 2] = [1_000, 3_000];

struct Check {
    due: u64,
    label: &'static str,
    before: i64,
    /// Set for a bank change: the stack to read again and the count it should hold.
    stack: Option<(usize, i64)>,
}

/// A bank stack counts as such from this many dollars (the wallet stacks stay below it).
pub(crate) const BANK_MIN: i64 = 1_000_000;
/// Bank stacks hold round amounts: a repair looks for one a dollar short of a multiple of this.
const BANK_ROUND: i64 = 100_000;

/// A bank stack one dollar short of a round amount (left so by an interrupted bank test).
fn short_by_one(count: i64) -> bool {
    count >= BANK_MIN - 1 && (count + 1) % BANK_ROUND == 0
}

#[derive(Default)]
pub struct MoneyPlan {
    checks: Vec<Check>,
    /// Dollars taken from the bank and not yet given back, and the stack they came from.
    bank_owed: Option<(usize, i64)>,
    /// When the refresh flag is read again to see whether the game took it.
    refresh_checks: Vec<u64>,
}

impl MoneyPlan {
    pub fn new() -> MoneyPlan {
        MoneyPlan::default()
    }

    /// One frame: runs `action` if there is one and the re-reads that are due.
    pub fn step(
        &mut self,
        purse: &mut dyn Purse,
        action: Option<MoneyAction>,
        now: u64,
        out: &mut Vec<String>,
    ) {
        match action {
            Some(MoneyAction::Read) => read(purse, out),
            Some(MoneyAction::Take) => self.change(purse, true, now, out),
            Some(MoneyAction::Give) => self.change(purse, false, now, out),
            Some(MoneyAction::BankTake) => self.bank(purse, true, now, out),
            Some(MoneyAction::BankGive) => self.bank(purse, false, now, out),
            Some(MoneyAction::BankRefresh) => {
                match purse.refresh_displays() {
                    Ok(s) => out.push(format!("BANK {s}")),
                    Err(e) => out.push(format!("BANK refresh not done: {e}")),
                }
                self.refresh_checks.push(now + 1_000);
                self.refresh_checks.push(now + 3_000);
            }
            Some(MoneyAction::BankRepair) => {
                if self.bank_owed.is_none() {
                    if let Ok(s) = purse.read_counts() {
                        if let Some(i) = s.stacks.iter().position(|k| short_by_one(k.count)) {
                            self.bank_owed = Some((i, i64::from(AMOUNT)));
                            self.bank(purse, false, now, out);
                            return;
                        }
                    }
                    out.push(
                        "BANK repair: no bank stack is one dollar short of a round amount".into(),
                    );
                } else {
                    out.push("BANK repair ignored: a dollar is still owed, use NumPad -".into());
                }
            }
            None => {}
        }
        let (ripe, waiting): (Vec<u64>, Vec<u64>) = std::mem::take(&mut self.refresh_checks)
            .into_iter()
            .partition(|t| now >= *t);
        self.refresh_checks = waiting;
        for _ in ripe {
            if let Some(s) = purse.refresh_state() {
                out.push(format!("BANK {s}"));
            }
        }
        let (due, later): (Vec<Check>, Vec<Check>) = std::mem::take(&mut self.checks)
            .into_iter()
            .partition(|c| now >= c.due);
        self.checks = later;
        for check in due {
            if let Some((index, want)) = check.stack {
                match purse.read_counts() {
                    Ok(s) => out.push(match s.stacks.get(index) {
                        Some(k) => format!(
                            "BANK after {}: stack {index} holds {} (expected {want}, {})",
                            check.label,
                            k.count,
                            if k.count == want {
                                "kept"
                            } else {
                                "CHANGED BY THE GAME"
                            }
                        ),
                        None => format!("BANK after {}: stack {index} is gone", check.label),
                    }),
                    Err(e) => out.push(format!("BANK after {}: cannot read ({e})", check.label)),
                }
                continue;
            }
            match purse.read() {
                Ok(s) => out.push(format!(
                    "MONEY after {}: total {} (was {}, change {:+})",
                    check.label,
                    s.total,
                    check.before,
                    s.total - check.before
                )),
                Err(e) => out.push(format!("MONEY after {}: cannot read ({e})", check.label)),
            }
        }
    }

    fn change(&mut self, purse: &mut dyn Purse, take: bool, now: u64, out: &mut Vec<String>) {
        let label = if take { "take" } else { "give" };
        if !self.checks.is_empty() {
            out.push(format!(
                "MONEY {label} ignored: the last change is still being checked"
            ));
            return;
        }
        let before = match purse.read() {
            Ok(s) => s.total,
            Err(e) => {
                out.push(format!(
                    "MONEY {label} not done: cannot read the purse ({e})"
                ));
                return;
            }
        };
        if take && before < i64::from(AMOUNT) {
            out.push(format!("MONEY take not done: the purse holds {before}"));
            return;
        }
        let result = if take {
            purse.take(AMOUNT)
        } else {
            purse.give(AMOUNT)
        };
        match result {
            Ok(true) => {
                out.push(format!(
                    "MONEY {label} ${AMOUNT} accepted (total before {before})"
                ));
                for ms in RECHECKS_MS {
                    self.checks.push(Check {
                        due: now + ms,
                        label,
                        before,
                        stack: None,
                    });
                }
            }
            Ok(false) => out.push(format!(
                "MONEY {label} refused by the game (total {before})"
            )),
            Err(e) => out.push(format!("MONEY {label} failed: {e}")),
        }
    }
}

impl MoneyPlan {
    /// One dollar between the bank stack and nowhere: take it, or give back what was taken.
    /// The stack is the one with the most dollars (all bank stacks are alike), found again from
    /// a fresh read each time and only written while it still holds the count that was read.
    fn bank(&mut self, purse: &mut dyn Purse, take: bool, now: u64, out: &mut Vec<String>) {
        let label = if take { "bank take" } else { "bank give" };
        if !self.checks.is_empty() {
            out.push(format!(
                "BANK {label} ignored: the last change is still being checked"
            ));
            return;
        }
        let snap = match purse.read_counts() {
            Ok(s) => s,
            Err(e) => {
                out.push(format!(
                    "BANK {label} not done: cannot read the purse ({e})"
                ));
                return;
            }
        };
        let (index, delta) = if take {
            if self.bank_owed.is_some() {
                out.push("BANK take not done: give the dollar back first (NumPad -)".into());
                return;
            }
            let Some((i, k)) = snap
                .stacks
                .iter()
                .enumerate()
                .filter(|(_, k)| k.count >= BANK_MIN)
                .max_by_key(|(i, k)| (k.count, std::cmp::Reverse(*i)))
            else {
                out.push(format!(
                    "BANK take not done: no stack holds {BANK_MIN} or more"
                ));
                return;
            };
            let _ = k;
            (i, -i64::from(AMOUNT))
        } else {
            let Some((i, _)) = self.bank_owed else {
                out.push("BANK give not done: nothing was taken from the bank".into());
                return;
            };
            (i, i64::from(AMOUNT))
        };
        let Some(current) = snap.stacks.get(index).map(|k| k.count) else {
            out.push(format!("BANK {label} not done: stack {index} is gone"));
            return;
        };
        match purse.adjust_stack(index, current, delta) {
            Ok(now_count) => {
                out.push(format!(
                    "BANK {label} ${AMOUNT}: stack {index} {current} -> {now_count} (written in place)"
                ));
                self.bank_owed = take.then_some((index, i64::from(AMOUNT)));
                for ms in RECHECKS_MS {
                    self.checks.push(Check {
                        due: now + ms,
                        label: if take { "bank take" } else { "bank give" },
                        before: current,
                        stack: Some((index, current + delta)),
                    });
                }
            }
            Err(e) => out.push(format!("BANK {label} failed: {e}")),
        }
    }
}

fn read(purse: &mut dyn Purse, out: &mut Vec<String>) {
    let started = std::time::Instant::now();
    let result = purse.read();
    let took = started.elapsed().as_millis();
    match result {
        Ok(s) => {
            let counts: Vec<i64> = s.stacks.iter().map(|k| k.count).collect();
            out.push(format!(
                "MONEY total {} in {} stack(s) {counts:?}",
                s.total,
                s.stacks.len()
            ));
            for (i, stack) in s.stacks.iter().enumerate() {
                let hex: Vec<String> = stack.head.iter().map(|b| format!("{b:02X}")).collect();
                out.push(format!("MONEY stack {i} header {}", hex.join(" ")));
            }
        }
        Err(e) => out.push(format!("MONEY cannot read the purse: {e}")),
    }
    out.push(format!("MONEY read took {took} ms"));
}

/// Cash stacks that share a group tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub tag: Option<u32>,
    pub stacks: usize,
    pub sum: i64,
    pub largest: i64,
}

/// The cash as the host may count it.
///
/// Measured live: the game's own count (the wallet) matched the cash on screen, while the sum of
/// all stacks was the screen's cash plus bank plus a further group of stacks that no display
/// shows. Splitting the stacks by size (the old rule) was wrong both ways, so the host takes the
/// wallet from the game's count only and never touches or counts the bank. The bank figure here
/// is a view for the probes, not used by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyView {
    /// The game's own count of the cash item: the wallet on screen.
    pub wallet: i64,
    /// Every stack together.
    pub all: i64,
    pub stacks: usize,
    /// One entry per group tag, the group of the largest stack first, then by sum.
    pub groups: Vec<Group>,
}

/// Which figure of a [`MoneyView`] equals the bank on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankMatch {
    /// The sum of one group.
    Group(Option<u32>),
    /// The sum of one group less the wallet (the wallet stack sits in that group).
    GroupLessWallet(Option<u32>),
    /// Every stack less the wallet.
    AllLessWallet,
}

impl MoneyView {
    /// `stacks` = (count, group tag) per stack; `wallet` = the game's own count.
    pub fn new(wallet: i64, stacks: &[(i64, Option<u32>)]) -> MoneyView {
        let mut groups: Vec<Group> = Vec::new();
        for (count, tag) in stacks {
            let g = match groups.iter_mut().find(|g| g.tag == *tag) {
                Some(g) => g,
                None => {
                    groups.push(Group {
                        tag: *tag,
                        stacks: 0,
                        sum: 0,
                        largest: i64::MIN,
                    });
                    groups.last_mut().unwrap()
                }
            };
            g.stacks += 1;
            g.sum = g.sum.saturating_add(*count);
            g.largest = g.largest.max(*count);
        }
        groups.sort_by_key(|g| (std::cmp::Reverse(g.largest), std::cmp::Reverse(g.sum)));
        MoneyView {
            wallet,
            all: stacks.iter().fold(0i64, |a, (c, _)| a.saturating_add(*c)),
            stacks: stacks.len(),
            groups,
        }
    }

    /// A full read of the purse (heads included, for the group tags).
    pub fn read(purse: &mut dyn Purse) -> Result<MoneyView, String> {
        let s = purse.read()?;
        let stacks: Vec<(i64, Option<u32>)> = s
            .stacks
            .iter()
            .map(|k| (k.count, purse.group_tag(k)))
            .collect();
        Ok(MoneyView::new(s.total, &stacks))
    }

    /// The bank as inferred from the measurement: the group that holds the largest stack (the
    /// bank's capped stacks), `None` without group tags (then the bank cannot be told apart).
    pub fn bank_guess(&self) -> Option<i64> {
        self.groups
            .first()
            .filter(|g| g.tag.is_some())
            .map(|g| g.sum)
    }

    /// The first figure that equals `screen_bank`: a group, a group less the wallet, every
    /// stack less the wallet.
    pub fn match_bank(&self, screen_bank: i64) -> Option<BankMatch> {
        // without tags there is one untagged group: every stack, covered by the last check
        let tagged = || self.groups.iter().filter(|g| g.tag.is_some());
        if let Some(g) = tagged().find(|g| g.sum == screen_bank) {
            return Some(BankMatch::Group(g.tag));
        }
        if let Some(g) = tagged().find(|g| g.sum.saturating_sub(self.wallet) == screen_bank) {
            return Some(BankMatch::GroupLessWallet(g.tag));
        }
        (self.all.saturating_sub(self.wallet) == screen_bank).then_some(BankMatch::AllLessWallet)
    }
}

/// A group tag as text (`?` when the private file does not name it).
pub fn tag_text(tag: Option<u32>) -> String {
    tag.map_or("?".into(), |t| format!("{t:08x}"))
}

/// The measured shape with made-up tags and order: 665 capped bank stacks, a round bank stack
/// and a bank remainder; five stacks of a further group worth 2,000,000 together that no display
/// shows; the wallet stack and an empty stack. The screen showed cash 831 and the bank alone
/// (998,621,805).
#[cfg(test)]
pub(crate) fn measured_shape() -> Vec<(i64, Option<u32>)> {
    const BANK: Option<u32> = Some(0x1111_0001);
    const OTHER: Option<u32> = Some(0x2222_0002);
    let mut s: Vec<(i64, Option<u32>)> = vec![(600_000, OTHER), (90_000, OTHER)];
    s.extend((0..665).map(|_| (1_500_000, BANK)));
    s.extend([
        (121_805, BANK),
        (300_000, OTHER),
        (10_000, OTHER),
        (1_000_000, BANK),
        (1_000_000, OTHER),
        (831, BANK),
        (0, BANK),
    ]);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_of_the_measured_shape_finds_the_screen_figures() {
        let stacks = measured_shape();
        assert_eq!(stacks.len(), 674);
        let v = MoneyView::new(831, &stacks);
        assert_eq!(v.wallet, 831, "the wallet is the game's own count");
        assert_eq!(v.all, 831 + 998_621_805 + 2_000_000);
        assert_eq!(v.groups.len(), 2);
        assert_eq!(v.groups[0].stacks, 669);
        assert_eq!(v.groups[0].largest, 1_500_000);
        assert_eq!(v.groups[1].sum, 2_000_000);
        // the wallet stack sits in the bank group here, so the bank is that group less the wallet
        assert_eq!(v.bank_guess(), Some(998_621_805 + 831));
        assert_eq!(
            v.match_bank(998_621_805),
            Some(BankMatch::GroupLessWallet(Some(0x1111_0001)))
        );
        assert_eq!(
            v.match_bank(998_622_636),
            Some(BankMatch::Group(Some(0x1111_0001)))
        );
        assert_eq!(v.match_bank(1), None);
        // the old split by stack size: 1,122,636 in the wallet, far from the 831 on screen
        let below: i64 = stacks
            .iter()
            .map(|s| s.0)
            .filter(|c| (0..BANK_MIN).contains(c))
            .sum();
        assert_eq!(below, 1_122_636);
        let wide: i64 = stacks.iter().map(|s| s.0).filter(|c| *c >= BANK_MIN).sum();
        assert_eq!(wide, 999_500_000, "and the bank 878,195 too high");
    }

    #[test]
    fn without_group_tags_the_bank_cannot_be_told_apart() {
        let stacks: Vec<(i64, Option<u32>)> = measured_shape()
            .into_iter()
            .map(|(c, _)| (c, None))
            .collect();
        let v = MoneyView::new(831, &stacks);
        assert_eq!(v.groups.len(), 1);
        assert_eq!(v.bank_guess(), None);
        assert_eq!(
            v.match_bank(998_621_805),
            None,
            "the other group is in the sum"
        );
        assert_eq!(v.match_bank(1_000_621_805), Some(BankMatch::AllLessWallet));
        assert_eq!(tag_text(None), "?");
        assert_eq!(tag_text(Some(0xAB)), "000000ab");
    }

    /// A purse where changes land one frame later, like the game's transactions.
    struct Fake {
        total: i64,
        pending: i64,
        refuse: bool,
        broken: bool,
        reads: u32,
        /// Bank stacks, listed after the two wallet stacks.
        bank: Vec<i64>,
    }

    impl Fake {
        fn new(total: i64) -> Fake {
            Fake {
                total,
                pending: 0,
                refuse: false,
                broken: false,
                reads: 0,
                bank: Vec::new(),
            }
        }
    }

    impl Purse for Fake {
        fn read(&mut self) -> Result<Snapshot, String> {
            self.reads += 1;
            if self.broken {
                return Err("no inventory".into());
            }
            self.total += std::mem::take(&mut self.pending);
            let mut stacks = vec![
                Stack {
                    count: self.total - 7,
                    head: vec![0xAB, 0x01],
                },
                Stack {
                    count: 7,
                    head: vec![0xCD, 0x02],
                },
            ];
            stacks.extend(self.bank.iter().map(|c| Stack {
                count: *c,
                head: vec![0xEE],
            }));
            Ok(Snapshot {
                total: self.total,
                stacks,
            })
        }
        fn give(&mut self, n: u32) -> Result<bool, String> {
            self.pending += i64::from(n);
            Ok(!self.refuse)
        }
        fn take(&mut self, n: u32) -> Result<bool, String> {
            self.pending -= i64::from(n);
            Ok(!self.refuse)
        }
        fn adjust_stack(&mut self, index: usize, expect: i64, delta: i64) -> Result<i64, String> {
            let stack = index
                .checked_sub(2)
                .and_then(|i| self.bank.get_mut(i))
                .ok_or("no such stack")?;
            if *stack != expect {
                return Err(format!("stack {index} holds {stack}, not {expect}"));
            }
            *stack += delta;
            Ok(*stack)
        }
    }

    fn run(
        plan: &mut MoneyPlan,
        purse: &mut Fake,
        action: Option<MoneyAction>,
        now: u64,
    ) -> Vec<String> {
        let mut out = Vec::new();
        plan.step(purse, action, now, &mut out);
        out
    }

    #[test]
    fn read_shows_the_total_the_stacks_and_their_headers() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(500));
        let out = run(&mut plan, &mut purse, Some(MoneyAction::Read), 0);
        assert!(
            out[0].contains("total 500 in 2 stack(s) [493, 7]"),
            "{out:?}"
        );
        assert!(
            out[1].contains("stack 0 header AB 01") && out[2].contains("stack 1 header CD 02"),
            "{out:?}"
        );
    }

    #[test]
    fn taking_a_dollar_is_checked_after_one_and_three_seconds() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(500));
        let out = run(&mut plan, &mut purse, Some(MoneyAction::Take), 100);
        assert!(
            out[0].contains("take $1 accepted (total before 500)"),
            "{out:?}"
        );
        assert!(run(&mut plan, &mut purse, None, 600).is_empty());
        let out = run(&mut plan, &mut purse, None, 1100);
        assert!(
            out[0].contains("after take: total 499 (was 500, change -1)"),
            "{out:?}"
        );
        let out = run(&mut plan, &mut purse, None, 3100);
        assert!(
            out[0].contains("total 499") && out[0].contains("change -1"),
            "{out:?}"
        );
        assert!(
            run(&mut plan, &mut purse, None, 9000).is_empty(),
            "only twice"
        );
    }

    #[test]
    fn giving_a_dollar_back_restores_the_total() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(499));
        run(&mut plan, &mut purse, Some(MoneyAction::Give), 0);
        let out = run(&mut plan, &mut purse, None, 1000);
        assert!(
            out[0].contains("total 500") && out[0].contains("change +1"),
            "{out:?}"
        );
    }

    #[test]
    fn nothing_is_taken_from_an_empty_purse_or_while_a_check_runs() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(0));
        let out = run(&mut plan, &mut purse, Some(MoneyAction::Take), 0);
        assert!(out[0].contains("not done: the purse holds 0"), "{out:?}");
        let mut purse = Fake::new(10);
        run(&mut plan, &mut purse, Some(MoneyAction::Take), 0);
        let out = run(&mut plan, &mut purse, Some(MoneyAction::Take), 10);
        assert!(out[0].contains("ignored"), "{out:?}");
        assert_eq!(
            purse.pending + purse.total,
            9,
            "only one dollar was ever taken"
        );
    }

    fn bank_purse() -> Fake {
        let mut p = Fake::new(0);
        p.total = 0;
        p.bank = vec![2_500_000, 2_500_000, 1_000_000];
        p
    }

    // The wallet stacks of the fake hold total-7 and 7; with total 0 the first is -7, never a
    // bank candidate, so only the three bank stacks matter below (indices 2, 3, 4).
    #[test]
    fn the_bank_dollar_is_written_in_place_checked_and_given_back() {
        let (mut plan, mut purse) = (MoneyPlan::new(), bank_purse());
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankTake), 0);
        assert!(
            out[0].contains("stack 2 2500000 -> 2499999"),
            "first of the equal largest stacks: {out:?}"
        );
        assert_eq!(purse.bank, vec![2_499_999, 2_500_000, 1_000_000]);
        let out = run(&mut plan, &mut purse, None, 1000);
        assert!(
            out[0].contains("stack 2 holds 2499999 (expected 2499999, kept)"),
            "{out:?}"
        );
        run(&mut plan, &mut purse, None, 3000);
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankTake), 4000);
        assert!(out[0].contains("give the dollar back first"), "{out:?}");
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankGive), 5000);
        assert!(out[0].contains("2499999 -> 2500000"), "{out:?}");
        assert_eq!(purse.bank, vec![2_500_000, 2_500_000, 1_000_000]);
        let out = run(&mut plan, &mut purse, None, 6000);
        assert!(out[0].contains("kept"), "{out:?}");
    }

    #[test]
    fn nothing_is_given_to_the_bank_that_was_not_taken() {
        let (mut plan, mut purse) = (MoneyPlan::new(), bank_purse());
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankGive), 0);
        assert!(out[0].contains("nothing was taken"), "{out:?}");
        assert_eq!(purse.bank, vec![2_500_000, 2_500_000, 1_000_000]);
    }

    #[test]
    fn repair_gives_back_the_dollar_an_interrupted_test_left_missing() {
        let (mut plan, mut purse) = (MoneyPlan::new(), bank_purse());
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankRepair), 0);
        assert!(out[0].contains("one dollar short"), "{out:?}");
        purse.bank[1] = 2_499_999;
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankRepair), 10);
        assert!(out[0].contains("stack 3 2499999 -> 2500000"), "{out:?}");
        assert_eq!(purse.bank, vec![2_500_000, 2_500_000, 1_000_000]);
    }

    #[test]
    fn a_purse_without_a_refresh_path_says_so() {
        let (mut plan, mut purse) = (MoneyPlan::new(), bank_purse());
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankRefresh), 0);
        assert!(
            out[0].contains("refresh not done: no refresh path"),
            "{out:?}"
        );
        assert!(run(&mut plan, &mut purse, None, 5000).is_empty());
    }

    #[test]
    fn a_purse_without_a_bank_stack_is_left_alone() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(500));
        let out = run(&mut plan, &mut purse, Some(MoneyAction::BankTake), 0);
        assert!(out[0].contains("no stack holds"), "{out:?}");
    }

    #[test]
    fn a_game_overwrite_of_the_bank_count_is_reported() {
        let (mut plan, mut purse) = (MoneyPlan::new(), bank_purse());
        run(&mut plan, &mut purse, Some(MoneyAction::BankTake), 0);
        purse.bank[0] = 2_500_000;
        let out = run(&mut plan, &mut purse, None, 1000);
        assert!(out[0].contains("CHANGED BY THE GAME"), "{out:?}");
    }

    #[test]
    fn refusals_and_a_broken_purse_are_reported() {
        let (mut plan, mut purse) = (MoneyPlan::new(), Fake::new(10));
        purse.refuse = true;
        assert!(run(&mut plan, &mut purse, Some(MoneyAction::Give), 0)[0].contains("refused"));
        assert!(
            run(&mut plan, &mut purse, None, 5000).is_empty(),
            "no re-read after a refusal"
        );
        purse.broken = true;
        assert!(run(&mut plan, &mut purse, Some(MoneyAction::Read), 0)[0].contains("cannot read"));
        assert!(run(&mut plan, &mut purse, Some(MoneyAction::Take), 0)[0]
            .contains("cannot read the purse"));
    }
}
