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
    /// Queues `n` dollars to be added; `Ok(false)` if the game refused.
    fn give(&mut self, n: u32) -> Result<bool, String>;
    /// Queues `n` dollars to be taken; `Ok(false)` if the game refused.
    fn take(&mut self, n: u32) -> Result<bool, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoneyAction {
    Read,
    Take,
    Give,
}

/// The experiments never move more than this.
pub const AMOUNT: u32 = 1;
/// When the total is read again after a change.
const RECHECKS_MS: [u64; 2] = [1_000, 3_000];

struct Check {
    due: u64,
    label: &'static str,
    before: i64,
}

#[derive(Default)]
pub struct MoneyPlan {
    checks: Vec<Check>,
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
            None => {}
        }
        let (due, later): (Vec<Check>, Vec<Check>) = std::mem::take(&mut self.checks)
            .into_iter()
            .partition(|c| now >= c.due);
        self.checks = later;
        for check in due {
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

fn read(purse: &mut dyn Purse, out: &mut Vec<String>) {
    match purse.read() {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A purse where changes land one frame later, like the game's transactions.
    struct Fake {
        total: i64,
        pending: i64,
        refuse: bool,
        broken: bool,
        reads: u32,
    }

    impl Fake {
        fn new(total: i64) -> Fake {
            Fake {
                total,
                pending: 0,
                refuse: false,
                broken: false,
                reads: 0,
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
            Ok(Snapshot {
                total: self.total,
                stacks: vec![
                    Stack {
                        count: self.total - 7,
                        head: vec![0xAB, 0x01],
                    },
                    Stack {
                        count: 7,
                        head: vec![0xCD, 0x02],
                    },
                ],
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
