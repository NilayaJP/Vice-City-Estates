//! Storage at a home: a stash of items and a safe for cash at every property the player owns or
//! rents, and a custody list for the goods of a home the player lost or gave up.
//!
//! Item ids are opaque words: the game side maps them to the game's inventory. A slot holds one
//! kind of item, at most [`MAX_STACK`] of it. The rules here only check a move; the controller
//! asks the game to take or give first and records the move only when the game did it.

/// The most of one item a stash slot holds.
pub const MAX_STACK: u32 = 999;
/// The longest item id.
pub const MAX_ITEM_ID_LEN: usize = 64;
/// The most stashes the save file holds (one per property).
pub const MAX_STASHES: usize = 1_000;
/// The most kinds of item in custody.
pub const MAX_CUSTODY_ENTRIES: usize = 10_000;
/// The most of one item in custody.
pub const MAX_CUSTODY_COUNT: u32 = 1_000_000;
/// The most cash in custody.
pub const MAX_CUSTODY_CASH: i64 = 1_000_000_000_000;
/// The fixed cash amounts the menu offers (besides "all").
pub const CASH_STEPS: [i64; 3] = [100, 1_000, 10_000];

/// Cash and items, kept in the order they were first stored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Goods {
    pub cash: i64,
    pub items: Vec<(String, u32)>,
}

impl Goods {
    pub fn is_empty(&self) -> bool {
        self.cash == 0 && self.items.is_empty()
    }

    pub fn count(&self, item: &str) -> u32 {
        self.items
            .iter()
            .find(|(id, _)| id == item)
            .map_or(0, |(_, n)| *n)
    }

    /// Kinds of item, each using one slot.
    pub fn slots_used(&self) -> u32 {
        self.items.len() as u32
    }

    /// Adds `count` of `item` (the caller has checked the limits).
    fn add(&mut self, item: &str, count: u32) {
        match self.items.iter_mut().find(|(id, _)| id == item) {
            Some((_, n)) => *n = n.saturating_add(count),
            None => self.items.push((item.to_string(), count)),
        }
    }

    /// Removes `count` of `item`; an empty slot disappears (the caller has checked the count).
    fn remove(&mut self, item: &str, count: u32) {
        if let Some(at) = self.items.iter().position(|(id, _)| id == item) {
            let left = self.items[at].1.saturating_sub(count);
            if left == 0 {
                self.items.remove(at);
            } else {
                self.items[at].1 = left;
            }
        }
    }

    /// Moves everything of `other` in, if custody can hold it all; `false` changes nothing.
    pub fn absorb(&mut self, other: &Goods, max_entries: usize) -> bool {
        let Some(cash) = self
            .cash
            .checked_add(other.cash)
            .filter(|c| *c <= MAX_CUSTODY_CASH)
        else {
            return false;
        };
        let mut new_kinds = 0;
        for (id, n) in &other.items {
            let have = self.count(id);
            if have == 0 {
                new_kinds += 1;
            }
            if have.checked_add(*n).is_none_or(|t| t > MAX_CUSTODY_COUNT) {
                return false;
            }
        }
        if self.items.len() + new_kinds > max_entries {
            return false;
        }
        self.cash = cash;
        for (id, n) in &other.items {
            self.add(id, *n);
        }
        true
    }

    /// Takes one item kind out of custody (after the game gave it to the player).
    pub fn take_all_of(&mut self, item: &str) {
        self.items.retain(|(id, _)| id != item);
    }
}

/// The stash of one property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub id: String,
    pub goods: Goods,
}

/// What a property can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub slots: u32,
    pub safe: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageRefusal {
    /// Switched off in the options.
    Off,
    /// Viewing a property: nothing to store there.
    Viewing,
    /// Not at or inside a home the player owns or rents.
    NotAtHome,
    /// This home has no stash (or no safe, for cash).
    NoStorage,
    /// Not an item id the mod can keep.
    BadItem,
    /// Zero items or no money.
    Nothing,
    /// The player carries fewer than that.
    NotCarried { have: u32 },
    /// Every slot is taken by another item.
    SlotsFull { slots: u32 },
    /// The slot would hold more than [`MAX_STACK`].
    StackFull { room: u32 },
    /// The safe would hold more than its limit.
    SafeFull { room: i64 },
    /// The stash has fewer than that.
    NotStored { have: u32 },
    /// The safe has less than that.
    NotEnoughInSafe { have: i64 },
    /// The player has less money than that.
    NotEnoughMoney { have: i64 },
    /// The game did not take or give it.
    GameRefused,
    /// Nothing is waiting in custody.
    NothingInCustody,
}

/// An item id the mod keeps: 1 to [`MAX_ITEM_ID_LEN`] letters, digits, `_`, `-` or `.`, so it
/// fits a save file line.
pub fn valid_item(item: &str) -> bool {
    !item.is_empty()
        && item.len() <= MAX_ITEM_ID_LEN
        && item
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Checks storing `count` of `item` in `goods`.
pub fn check_store_item(
    goods: &Goods,
    cap: Capacity,
    item: &str,
    count: u32,
) -> Result<(), StorageRefusal> {
    if cap.slots == 0 {
        return Err(StorageRefusal::NoStorage);
    }
    if !valid_item(item) {
        return Err(StorageRefusal::BadItem);
    }
    if count == 0 {
        return Err(StorageRefusal::Nothing);
    }
    let have = goods.count(item);
    if have == 0 && goods.slots_used() >= cap.slots {
        return Err(StorageRefusal::SlotsFull { slots: cap.slots });
    }
    if have.checked_add(count).is_none_or(|t| t > MAX_STACK) {
        return Err(StorageRefusal::StackFull {
            room: MAX_STACK.saturating_sub(have),
        });
    }
    Ok(())
}

/// Checks taking `count` of `item` out of `goods`.
pub fn check_take_item(goods: &Goods, item: &str, count: u32) -> Result<(), StorageRefusal> {
    if count == 0 {
        return Err(StorageRefusal::Nothing);
    }
    let have = goods.count(item);
    if have < count {
        return Err(StorageRefusal::NotStored { have });
    }
    Ok(())
}

/// Checks putting `amount` dollars in the safe.
pub fn check_store_cash(goods: &Goods, cap: Capacity, amount: i64) -> Result<(), StorageRefusal> {
    if cap.safe <= 0 {
        return Err(StorageRefusal::NoStorage);
    }
    if amount <= 0 {
        return Err(StorageRefusal::Nothing);
    }
    let room = (cap.safe - goods.cash).max(0);
    if amount > room {
        return Err(StorageRefusal::SafeFull { room });
    }
    Ok(())
}

/// Checks taking `amount` dollars out of the safe.
pub fn check_take_cash(goods: &Goods, amount: i64) -> Result<(), StorageRefusal> {
    if amount <= 0 {
        return Err(StorageRefusal::Nothing);
    }
    if amount > goods.cash {
        return Err(StorageRefusal::NotEnoughInSafe { have: goods.cash });
    }
    Ok(())
}

/// Records a stored item (after the game took it from the player).
pub fn commit_store_item(goods: &mut Goods, item: &str, count: u32) {
    goods.add(item, count);
}

/// Records a taken item (after the game gave it to the player).
pub fn commit_take_item(goods: &mut Goods, item: &str, count: u32) {
    goods.remove(item, count);
}

/// The controller's storage actions against the fake game.
#[cfg(test)]
mod flow {
    use super::*;
    use crate::core::calendar::GameDate;
    use crate::core::catalog;
    use crate::core::controller::tests::{controller, FakeHost};
    use crate::core::controller::Controller;
    use crate::core::economy;
    use crate::core::events::Context;
    use crate::core::state::{Payment, Viewing};

    fn at_door(c: &Controller, h: &mut FakeHost, id: &str) {
        let e = c.property(id).unwrap().entrance;
        h.position = [e[0] + 1.0, e[1], e[2]];
    }

    /// A player who owns the loft, stands at it and carries 10 of `item_a` and 2 of `item_b`.
    fn at_home() -> (Controller, FakeHost) {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        h.inventory = vec![("item_a".into(), 10), ("item_b".into(), 2)];
        h.notes.clear();
        (c, h)
    }

    fn stash(c: &Controller, id: &str) -> Goods {
        c.state.stash(id).cloned().unwrap_or_default()
    }

    #[test]
    fn items_move_between_the_player_and_the_stash() {
        let (mut c, mut h) = at_home();
        let saves = h.saves;
        assert_eq!(c.store_item(&mut h, "item_a", 4), Ok(()));
        assert_eq!(
            (h.carried("item_a"), stash(&c, "loft_01").count("item_a")),
            (6, 4)
        );
        assert!(h.notes.last().unwrap().contains("Stored: 4 x item_a"));
        assert_eq!(h.saves, saves + 1, "the game is saved with the stash");
        c.store_item(&mut h, "item_b", 2).unwrap();
        assert_eq!(h.carried("item_b"), 0);
        assert_eq!(c.take_item(&mut h, "item_a", 3), Ok(()));
        assert_eq!(
            (h.carried("item_a"), stash(&c, "loft_01").count("item_a")),
            (9, 1)
        );
        c.take_item(&mut h, "item_a", 1).unwrap();
        c.take_item(&mut h, "item_b", 2).unwrap();
        assert!(c.state.stashes.is_empty(), "an empty stash is not kept");
        assert_eq!((h.carried("item_a"), h.carried("item_b")), (10, 2));
    }

    #[test]
    fn storage_needs_a_held_home_and_no_viewing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        h.inventory = vec![("item_a".into(), 10)];
        at_door(&c, &mut h, "loft_01");
        assert_eq!(
            c.store_item(&mut h, "item_a", 1),
            Err(StorageRefusal::NotAtHome),
            "not held"
        );
        assert!(h.notes.last().unwrap().contains("own or rent"));
        c.view(&mut h, "loft_01").unwrap();
        assert_eq!(
            c.store_item(&mut h, "item_a", 1),
            Err(StorageRefusal::Viewing)
        );
        c.rent(&mut h, "loft_01").unwrap();
        assert_eq!(c.store_item(&mut h, "item_a", 1), Ok(()), "a rented home");
        c.options.storage_enabled = false;
        assert_eq!(c.store_item(&mut h, "item_a", 1), Err(StorageRefusal::Off));
        assert_eq!(c.take_cash(&mut h, None), Err(StorageRefusal::Off));
        c.options.storage_enabled = true;
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [0.0; 3],
        });
        assert_eq!(
            c.take_item(&mut h, "item_a", 1),
            Err(StorageRefusal::Viewing)
        );
        c.state.viewing = None;
        h.position = [5000.0, 5000.0, 0.0];
        h.interior = None;
        assert_eq!(
            c.take_item(&mut h, "item_a", 1),
            Err(StorageRefusal::NotAtHome),
            "away from home"
        );
        assert_eq!(stash(&c, "loft_01").count("item_a"), 1);
    }

    #[test]
    fn a_home_in_a_pending_forced_sale_has_no_storage() {
        let (mut c, mut h) = at_home();
        c.store_item(&mut h, "item_a", 2).unwrap();
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        assert_eq!(
            c.take_item(&mut h, "item_a", 1),
            Err(StorageRefusal::NotAtHome)
        );
        assert_eq!(stash(&c, "loft_01").count("item_a"), 2);
    }

    #[test]
    fn refused_or_impossible_item_moves_change_nothing() {
        let (mut c, mut h) = at_home();
        c.store_item(&mut h, "item_a", 5).unwrap();
        let (state, inventory) = (c.state.clone(), h.inventory.clone());
        let cases: [(&str, u32, StorageRefusal); 4] = [
            ("item_a", 6, StorageRefusal::NotCarried { have: 5 }),
            ("item_z", 1, StorageRefusal::NotCarried { have: 0 }),
            ("item_a", 0, StorageRefusal::Nothing),
            ("", 1, StorageRefusal::BadItem),
        ];
        for (item, n, why) in cases {
            assert_eq!(c.store_item(&mut h, item, n), Err(why), "{item} {n}");
        }
        assert_eq!(
            c.take_item(&mut h, "item_a", 6),
            Err(StorageRefusal::NotStored { have: 5 })
        );
        assert_eq!(
            c.take_item(&mut h, "item_a", 0),
            Err(StorageRefusal::Nothing)
        );
        h.refuse_take = true;
        assert_eq!(
            c.store_item(&mut h, "item_a", 1),
            Err(StorageRefusal::GameRefused)
        );
        assert!(h.notes.last().unwrap().contains("nothing changed"));
        h.refuse_give = true;
        assert_eq!(
            c.take_item(&mut h, "item_a", 1),
            Err(StorageRefusal::GameRefused)
        );
        assert_eq!((&c.state, &h.inventory), (&state, &inventory));
    }

    #[test]
    fn a_full_stash_refuses_new_kinds_and_stacks_stop_at_999() {
        let mut c = controller(None);
        let text = catalog::SAMPLE.replacen("storage 20", "storage 1", 1);
        c.catalog = catalog::parse(&text).0;
        let mut h = FakeHost::new();
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        h.inventory = vec![("item_a".into(), 2_000), ("item_b".into(), 1)];
        assert_eq!(c.store_item(&mut h, "item_a", 999), Ok(()));
        assert_eq!(
            c.store_item(&mut h, "item_a", 1),
            Err(StorageRefusal::StackFull { room: 0 })
        );
        assert_eq!(
            c.store_item(&mut h, "item_b", 1),
            Err(StorageRefusal::SlotsFull { slots: 1 })
        );
        assert_eq!(
            c.store_item(&mut h, "item_a", u32::MAX),
            Err(StorageRefusal::StackFull { room: 0 })
        );
        assert_eq!(h.carried("item_a"), 1_001);
        // storage 0: no stash at all
        let text = catalog::SAMPLE.replacen("storage 20", "storage 0", 1);
        c.catalog = catalog::parse(&text).0;
        assert_eq!(
            c.store_item(&mut h, "item_b", 1),
            Err(StorageRefusal::NoStorage)
        );
    }

    #[test]
    fn upgrades_add_slots_up_to_the_cap() {
        let (mut c, mut h) = at_home();
        assert_eq!(c.state.stash_capacity(&c.catalog, "loft_01").slots, 20);
        c.upgrade(&mut h, "loft_01", "storage_extension").unwrap();
        assert_eq!(c.state.stash_capacity(&c.catalog, "loft_01").slots, 60);
        let text = catalog::SAMPLE.replacen("storage 20", "storage 190", 1);
        c.catalog = catalog::parse(&text).0;
        assert_eq!(
            c.state.stash_capacity(&c.catalog, "loft_01").slots,
            catalog::MAX_STORAGE_SLOTS
        );
        let text = catalog::SAMPLE.replacen("storage 20", "storage 0", 1);
        c.catalog = catalog::parse(&text).0;
        assert_eq!(c.state.stash_capacity(&c.catalog, "loft_01").slots, 0);
        assert_eq!(
            c.state.stash_capacity(&c.catalog, "nowhere"),
            Capacity { slots: 0, safe: 0 }
        );
    }

    #[test]
    fn cash_goes_into_the_safe_up_to_its_limit_and_back() {
        let (mut c, mut h) = at_home();
        let money = h.money;
        assert_eq!(c.store_cash(&mut h, Some(1_000)), Ok(1_000));
        assert_eq!((h.money, stash(&c, "loft_01").cash), (money - 1_000, 1_000));
        // "all" fills the cheap loft's safe ($10,000) and no more
        assert_eq!(c.store_cash(&mut h, None), Ok(9_000));
        assert_eq!(h.money, money - 10_000);
        assert_eq!(
            c.store_cash(&mut h, Some(1)),
            Err(StorageRefusal::SafeFull { room: 0 })
        );
        assert_eq!(c.store_cash(&mut h, None), Err(StorageRefusal::Nothing));
        assert_eq!(
            c.take_cash(&mut h, Some(10_001)),
            Err(StorageRefusal::NotEnoughInSafe { have: 10_000 })
        );
        assert_eq!(c.take_cash(&mut h, Some(0)), Err(StorageRefusal::Nothing));
        assert_eq!(c.take_cash(&mut h, Some(-5)), Err(StorageRefusal::Nothing));
        assert_eq!(c.take_cash(&mut h, Some(100)), Ok(100));
        assert_eq!(c.take_cash(&mut h, None), Ok(9_900));
        assert_eq!(h.money, money);
        assert!(c.state.stashes.is_empty());
        assert_eq!(c.take_cash(&mut h, None), Err(StorageRefusal::Nothing));
    }

    #[test]
    fn refused_cash_moves_change_nothing() {
        let (mut c, mut h) = at_home();
        c.store_cash(&mut h, Some(500)).unwrap();
        let (state, money) = (c.state.clone(), h.money);
        h.refuse_charge = true;
        assert_eq!(
            c.store_cash(&mut h, Some(100)),
            Err(StorageRefusal::GameRefused)
        );
        h.refuse_credit = true;
        assert_eq!(
            c.take_cash(&mut h, Some(100)),
            Err(StorageRefusal::GameRefused)
        );
        assert_eq!((&c.state, h.money), (&state, money));
        let mut poor = FakeHost {
            money: 50,
            position: h.position,
            ..FakeHost::new()
        };
        assert_eq!(
            c.store_cash(&mut poor, Some(100)),
            Err(StorageRefusal::NotEnoughMoney { have: 50 })
        );
        assert_eq!(c.store_cash(&mut poor, None), Ok(50), "all of it");
        let mut broke = FakeHost {
            money: 0,
            position: h.position,
            ..FakeHost::new()
        };
        assert_eq!(c.store_cash(&mut broke, None), Err(StorageRefusal::Nothing));
    }

    #[test]
    fn a_burglary_takes_wallet_cash_never_the_safe() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        for id in ["loft_01", "fixer_09"] {
            c.buy(&mut h, id, Payment::Cash).unwrap();
            at_door(&c, &mut h, id);
            c.store_cash(&mut h, Some(5_000)).unwrap();
        }
        h.ctx = Context {
            disturbance: 5,
            max_wanted: 5,
            ..Context::default()
        };
        let mut burgled = false;
        for month in 0..60 {
            h.date = GameDate::from_month_index(h.date.month_index() + 1, 10);
            c.tick(&mut h);
            burgled |= h.notes.iter().any(|n| n.contains("Burglary"));
            if burgled && month > 0 {
                break;
            }
        }
        assert!(burgled, "the check needs a burglary");
        for id in ["loft_01", "fixer_09"] {
            assert_eq!(stash(&c, id).cash, 5_000, "{id}");
        }
    }

    /// Rents the loft, fills its stash and safe, then misses rent until the lease is lost.
    fn evicted_with_a_full_stash() -> (Controller, FakeHost) {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.rent(&mut h, "loft_01").unwrap();
        at_door(&c, &mut h, "loft_01");
        h.inventory = (0..20).map(|i| (format!("item_{i}"), 999)).collect();
        for i in 0..20 {
            c.store_item(&mut h, &format!("item_{i}"), 999).unwrap();
        }
        assert_eq!(
            c.store_item(&mut h, "item_x", 1),
            Err(StorageRefusal::SlotsFull { slots: 20 })
        );
        c.store_cash(&mut h, None).unwrap();
        c.state.leases[0].arrears = economy::GRACE_MONTHS;
        h.money = 0;
        h.notes.clear();
        h.date = GameDate::from_month_index(h.date.month_index() + 1, 2);
        c.tick(&mut h);
        assert!(c.state.lease("loft_01").is_none(), "{:?}", h.notes);
        (c, h)
    }

    #[test]
    fn eviction_puts_a_full_stash_into_custody() {
        let (c, h) = evicted_with_a_full_stash();
        assert!(c.state.stashes.is_empty());
        assert_eq!(c.state.custody.items.len(), 20);
        assert_eq!(c.state.custody.count("item_7"), 999);
        assert_eq!(c.state.custody.cash, 10_000);
        assert!(
            h.notes.iter().any(|n| n.contains("kept in custody")),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn custody_is_claimed_at_any_home_and_a_full_inventory_keeps_the_rest() {
        let (mut c, mut h) = evicted_with_a_full_stash();
        h.money = 10_000_000;
        at_door(&c, &mut h, "loft_01");
        assert_eq!(
            c.claim_custody(&mut h),
            Err(StorageRefusal::NotAtHome),
            "the lost home is no home"
        );
        c.buy(&mut h, "fixer_09", Payment::Cash).unwrap();
        at_door(&c, &mut h, "fixer_09");
        let custody = c.state.custody.clone();
        h.refuse_give = true;
        h.refuse_credit = true;
        h.notes.clear();
        assert_eq!(c.claim_custody(&mut h), Err(StorageRefusal::GameRefused));
        assert_eq!(
            c.state.custody, custody,
            "nothing handed over, nothing lost"
        );
        assert_eq!(h.notes.len(), 1, "one message: {:?}", h.notes);
        assert!(h.notes[0].contains("nothing changed"));
        // the pockets hold only one of the twenty stacks; the cash goes through
        h.refuse_give = false;
        h.refuse_credit = false;
        h.carry_limit = 999;
        h.inventory = (1..20).map(|i| (format!("item_{i}"), 1)).collect();
        let money = h.money;
        assert_eq!(c.claim_custody(&mut h), Ok(()));
        assert_eq!(h.carried("item_0"), 999);
        assert_eq!(h.money, money + 10_000);
        assert_eq!(c.state.custody.items.len(), 19);
        assert_eq!(c.state.custody.cash, 0);
        assert!(h
            .notes
            .iter()
            .any(|n| n.contains("Claimed from custody: 1 kind")));
        h.inventory.clear();
        c.claim_custody(&mut h).unwrap();
        assert!(c.state.custody.is_empty());
        assert_eq!(
            c.claim_custody(&mut h),
            Err(StorageRefusal::NothingInCustody)
        );
    }

    #[test]
    fn selling_ending_a_lease_and_a_forced_sale_keep_the_goods() {
        let (mut c, mut h) = at_home();
        c.store_item(&mut h, "item_a", 3).unwrap();
        c.sell(&mut h, "loft_01").unwrap();
        assert_eq!(c.state.custody.count("item_a"), 3);
        assert!(h.notes.iter().any(|n| n.contains("kept in custody")));
        c.rent(&mut h, "boat_05").unwrap();
        at_door(&c, &mut h, "boat_05");
        c.store_cash(&mut h, Some(700)).unwrap();
        c.end_lease(&mut h, "boat_05").unwrap();
        assert_eq!(c.state.custody.cash, 700);
        c.tick(&mut h);
        c.buy(&mut h, "fixer_09", Payment::Cash).unwrap();
        at_door(&c, &mut h, "fixer_09");
        c.store_item(&mut h, "item_a", 2).unwrap();
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        assert!(c.state.in_forced_sale("fixer_09"));
        c.tick(&mut h);
        assert!(c.state.owned("fixer_09").is_none(), "{:?}", h.notes);
        assert_eq!(c.state.custody.count("item_a"), 5, "merged with the first");
        assert!(c.state.stashes.is_empty());
    }

    #[test]
    fn a_refused_forced_sale_payout_keeps_the_stash_where_it_is() {
        let (mut c, mut h) = at_home();
        c.tick(&mut h);
        c.store_item(&mut h, "item_a", 3).unwrap();
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        h.refuse_credit = true;
        c.tick(&mut h);
        assert!(c.state.owned("loft_01").is_some(), "the sale waits");
        assert_eq!(stash(&c, "loft_01").count("item_a"), 3);
        assert!(c.state.custody.is_empty());
    }

    #[test]
    fn a_stash_custody_cannot_take_stays_and_the_player_is_told_once() {
        let (mut c, mut h) = at_home();
        c.store_item(&mut h, "item_a", 3).unwrap();
        c.state.custody.cash = MAX_CUSTODY_CASH;
        c.store_cash(&mut h, Some(10)).unwrap();
        h.notes.clear();
        c.sell(&mut h, "loft_01").unwrap();
        assert_eq!(stash(&c, "loft_01").count("item_a"), 3, "not lost");
        assert_eq!(c.state.custody.cash, MAX_CUSTODY_CASH);
        let told = |h: &FakeHost| {
            h.notes
                .iter()
                .filter(|n| n.contains("do not fit into custody"))
                .count()
        };
        assert_eq!(told(&h), 1, "{:?}", h.notes);
        c.tick(&mut h);
        c.tick(&mut h);
        assert_eq!(told(&h), 1, "only once");
        // room again: the next sweep moves it
        c.state.custody.cash = 0;
        c.tick(&mut h);
        assert!(c.state.stashes.is_empty());
        assert_eq!(c.state.custody.count("item_a"), 3);
    }

    #[test]
    fn a_storage_change_the_game_did_not_save_is_reported_after_the_next_load() {
        let dir = std::env::temp_dir().join(format!("estates-gsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let mut c = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        h.inventory = vec![("item_a".into(), 4)];
        c.store_item(&mut h, "item_a", 1).unwrap();
        assert!(!c.state.game_save_pending, "the game saved");
        h.refuse_save = true;
        c.store_item(&mut h, "item_a", 1).unwrap();
        assert!(c.state.game_save_pending);
        let mut again = controller(Some(path.clone()));
        let mut h2 = FakeHost::new();
        again.flush_startup_notices(&mut h2);
        assert!(
            h2.notes
                .iter()
                .any(|n| n.contains("may not be in the game save")),
            "{:?}",
            h2.notes
        );
        assert!(!again.state.game_save_pending, "told once");
        again.tick(&mut h2); // saves the state without the marker
        let mut third = controller(Some(path.clone()));
        let mut h3 = FakeHost::new();
        third.flush_startup_notices(&mut h3);
        assert!(h3.notes.is_empty(), "{:?}", h3.notes);
        // a later confirmed save clears the marker
        h.refuse_save = false;
        c.store_item(&mut h, "item_a", 1).unwrap();
        c.state.game_save_pending = true;
        c.store_cash(&mut h, Some(5)).unwrap();
        assert!(!c.state.game_save_pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frozen_mod_stores_nothing() {
        let (mut c, mut h) = at_home();
        let dir = std::env::temp_dir().join(format!("estates-frozen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let newer = crate::core::persist::to_text(&c.state).replace(
            &format!("vce-state {}", crate::core::persist::VERSION),
            "vce-state 9",
        );
        std::fs::write(&path, &newer).unwrap();
        let mut frozen = controller(Some(path.clone()));
        assert!(frozen.is_frozen());
        assert_eq!(
            frozen.store_item(&mut h, "item_a", 1),
            Err(StorageRefusal::Off)
        );
        assert_eq!(frozen.claim_custody(&mut h), Err(StorageRefusal::Off));
        assert_eq!(h.carried("item_a"), 10);
        c.tick(&mut h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: Capacity = Capacity {
        slots: 2,
        safe: 1_000,
    };

    fn goods(items: &[(&str, u32)], cash: i64) -> Goods {
        Goods {
            cash,
            items: items.iter().map(|(i, n)| (i.to_string(), *n)).collect(),
        }
    }

    #[test]
    fn item_ids_are_plain_words() {
        for ok in ["a", "item_1", "x-2.b", &"z".repeat(MAX_ITEM_ID_LEN)] {
            assert!(valid_item(ok), "{ok}");
        }
        for bad in [
            "",
            "two words",
            "a,b",
            "a:b",
            "ü",
            "tab\t",
            &"z".repeat(MAX_ITEM_ID_LEN + 1),
        ] {
            assert!(!valid_item(bad), "{bad:?}");
        }
    }

    #[test]
    fn slots_and_stacks_have_edges() {
        let g = goods(&[("a", 998), ("b", 1)], 0);
        assert_eq!(check_store_item(&g, CAP, "a", 1), Ok(()), "999 fits");
        assert_eq!(
            check_store_item(&g, CAP, "a", 2),
            Err(StorageRefusal::StackFull { room: 1 })
        );
        assert_eq!(
            check_store_item(&g, CAP, "b", u32::MAX),
            Err(StorageRefusal::StackFull { room: 998 }),
            "no overflow"
        );
        assert_eq!(
            check_store_item(&g, CAP, "c", 1),
            Err(StorageRefusal::SlotsFull { slots: 2 })
        );
        assert_eq!(
            check_store_item(&g, CAP, "b", 0),
            Err(StorageRefusal::Nothing)
        );
        assert_eq!(
            check_store_item(&g, CAP, "", 1),
            Err(StorageRefusal::BadItem)
        );
        assert_eq!(
            check_store_item(&Goods::default(), CAP, "a", MAX_STACK + 1),
            Err(StorageRefusal::StackFull { room: MAX_STACK })
        );
        let none = Capacity { slots: 0, safe: 0 };
        assert_eq!(
            check_store_item(&Goods::default(), none, "a", 1),
            Err(StorageRefusal::NoStorage)
        );
        // a stash fuller than a shrunken capacity still takes more of what it has
        let small = Capacity { slots: 1, safe: 0 };
        assert_eq!(check_store_item(&g, small, "b", 1), Ok(()));
    }

    #[test]
    fn taking_and_storing_keep_the_list_tidy() {
        let mut g = Goods::default();
        commit_store_item(&mut g, "a", 5);
        commit_store_item(&mut g, "b", 1);
        commit_store_item(&mut g, "a", 2);
        assert_eq!(g, goods(&[("a", 7), ("b", 1)], 0));
        assert_eq!(
            check_take_item(&g, "a", 8),
            Err(StorageRefusal::NotStored { have: 7 })
        );
        assert_eq!(
            check_take_item(&g, "zz", 1),
            Err(StorageRefusal::NotStored { have: 0 })
        );
        assert_eq!(check_take_item(&g, "a", 0), Err(StorageRefusal::Nothing));
        commit_take_item(&mut g, "a", 7);
        assert_eq!(g, goods(&[("b", 1)], 0), "an empty slot disappears");
        commit_take_item(&mut g, "b", 1);
        assert!(g.is_empty());
    }

    #[test]
    fn the_safe_has_a_limit() {
        let g = goods(&[], 900);
        assert_eq!(check_store_cash(&g, CAP, 100), Ok(()));
        assert_eq!(
            check_store_cash(&g, CAP, 101),
            Err(StorageRefusal::SafeFull { room: 100 })
        );
        assert_eq!(
            check_store_cash(&g, CAP, i64::MAX),
            Err(StorageRefusal::SafeFull { room: 100 })
        );
        assert_eq!(check_store_cash(&g, CAP, 0), Err(StorageRefusal::Nothing));
        assert_eq!(check_store_cash(&g, CAP, -5), Err(StorageRefusal::Nothing));
        assert_eq!(
            check_store_cash(&g, Capacity { slots: 3, safe: 0 }, 1),
            Err(StorageRefusal::NoStorage)
        );
        // over a lowered limit: no room, never a negative one
        assert_eq!(
            check_store_cash(&goods(&[], 5_000), CAP, 1),
            Err(StorageRefusal::SafeFull { room: 0 })
        );
        assert_eq!(check_take_cash(&g, 900), Ok(()));
        assert_eq!(
            check_take_cash(&g, 901),
            Err(StorageRefusal::NotEnoughInSafe { have: 900 })
        );
        assert_eq!(check_take_cash(&g, 0), Err(StorageRefusal::Nothing));
    }

    #[test]
    fn custody_absorbs_whole_stashes_or_nothing() {
        let mut c = goods(&[("a", 5)], 10);
        assert!(c.absorb(&goods(&[("a", 3), ("b", 1)], 7), 10));
        assert_eq!(c, goods(&[("a", 8), ("b", 1)], 17));
        let before = c.clone();
        assert!(
            !c.absorb(&goods(&[("x", 1), ("y", 1)], 0), 3),
            "too many kinds"
        );
        assert!(!c.absorb(&goods(&[("a", MAX_CUSTODY_COUNT)], 0), 10));
        assert!(!c.absorb(&goods(&[("a", u32::MAX)], 0), 10));
        assert!(!c.absorb(&goods(&[], MAX_CUSTODY_CASH), 10));
        assert!(!c.absorb(&goods(&[], i64::MAX), 10));
        assert_eq!(c, before, "a refused absorb changes nothing");
        c.take_all_of("a");
        assert_eq!(c, goods(&[("b", 1)], 17));
    }
}
