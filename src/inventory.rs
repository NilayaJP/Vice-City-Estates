//! The real purse: the player's cash item in the game's inventory, through the game's own
//! functions (found by their first bytes) and a few structure offsets (all from the private
//! settings file; this file holds no game numbers).
//!
//! Reading walks the inventory's item map with every pointer checked first; changing calls the
//! game's queued add and remove transactions, which land a frame or more later.

use std::collections::HashMap;

use crate::money::{Purse, Snapshot, Stack};
use crate::win::read;

/// Structure offsets, by the names used in the `[layout]` section.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub entity_id: usize,
    /// The item-query sub-object the count and remove functions take, inside the inventory.
    pub query: usize,
    /// Where the add function's object pointer sits, inside the inventory.
    pub txn_object: usize,
    pub container: usize,
    pub group_count: usize,
    pub groups: usize,
    pub group_size: usize,
    /// Slots (and control bytes) per group, size of a slot, and the item pointer's offset in it.
    pub slots: usize,
    pub slot_size: usize,
    pub slot_item: usize,
    pub item_def: usize,
    pub def_hash: usize,
    pub item_count: usize,
    /// Optional `ITEM_GROUP_TAG`: a 32-bit value in the item that stacks of one group share
    /// (only read for the `lt money` view; the host does not need it).
    pub item_group_tag: Option<usize>,
}

impl Layout {
    #[cfg(test)]
    pub const NAMES: [&'static str; 13] = [
        "ENTITY_ID",
        "INV_QUERY",
        "INV_TXN_OBJECT",
        "INV_CONTAINER",
        "MAP_GROUP_COUNT",
        "MAP_GROUPS",
        "MAP_GROUP_SIZE",
        "MAP_SLOTS",
        "MAP_SLOT_SIZE",
        "MAP_SLOT_ITEM",
        "ITEM_DEF",
        "DEF_HASH",
        "ITEM_COUNT",
    ];

    /// Reads every offset; the error names the first one that is missing.
    pub fn from_map(map: &HashMap<String, usize>) -> Result<Layout, String> {
        let get = |name: &str| {
            map.get(name)
                .copied()
                .ok_or_else(|| format!("[layout] {name} is missing"))
        };
        Ok(Layout {
            entity_id: get("ENTITY_ID")?,
            query: get("INV_QUERY")?,
            txn_object: get("INV_TXN_OBJECT")?,
            container: get("INV_CONTAINER")?,
            group_count: get("MAP_GROUP_COUNT")?,
            groups: get("MAP_GROUPS")?,
            group_size: get("MAP_GROUP_SIZE")?,
            slots: get("MAP_SLOTS")?,
            slot_size: get("MAP_SLOT_SIZE")?,
            slot_item: get("MAP_SLOT_ITEM")?,
            item_def: get("ITEM_DEF")?,
            def_hash: get("DEF_HASH")?,
            item_count: get("ITEM_COUNT")?,
            item_group_tag: map.get("ITEM_GROUP_TAG").copied(),
        })
    }
}

/// The addresses and ids the purse works with.
#[derive(Clone, Debug)]
pub struct GamePurse {
    /// Address of the cell that holds the local player's entity pointer.
    pub ped_cell: usize,
    /// Address of the 32-bit value the game writes for a refused transaction.
    pub txn_none: usize,
    pub inventory_get: usize,
    pub item_count_fn: usize,
    pub add_fn: usize,
    pub remove_fn: usize,
    pub layout: Layout,
    /// The cash item's hash and the reasons the game accepts for adding and removing it.
    pub item: u32,
    pub add_reason: u32,
    pub remove_reason: u32,
    /// Where the game's one-shot "post the cash event again" flag lives (all from the private file).
    pub refresh: Option<Refresh>,
}

/// The game's event bus: a global cell holding its pointer, the one-shot flag byte and the
/// pending-events counter, both inside the bus.
#[derive(Clone, Debug)]
pub struct Refresh {
    pub cell: usize,
    pub flag: usize,
    pub pending: usize,
}

/// How many bytes of each stack's item structure are logged.
const HEAD_BYTES: usize = 0x60;
/// The most groups walked (a corrupt count must not loop for long).
const MAX_GROUPS: usize = 4096;

impl GamePurse {
    fn inventory(&self) -> Result<usize, String> {
        let ped = read::<usize>(self.ped_cell)
            .filter(|p| *p != 0)
            .ok_or("no local player yet")?;
        let id =
            read::<u32>(ped + self.layout.entity_id).ok_or("the player entity is not readable")?;
        // SAFETY: `inventory_get` is the game's function found by its bytes; it takes an entity id.
        let inv = unsafe {
            let f: unsafe extern "system" fn(u32) -> usize =
                std::mem::transmute(self.inventory_get);
            f(id)
        };
        (inv != 0)
            .then_some(inv)
            .ok_or_else(|| "the player has no inventory".to_string())
    }

    /// Every stack of the cash item, read with checked pointers.
    fn stacks(&self, inv: usize, heads: bool) -> Result<Vec<Stack>, String> {
        Ok(self
            .stack_items(inv, heads)?
            .into_iter()
            .map(|(_, s)| s)
            .collect())
    }

    /// Every stack of the cash item with the address of its item structure.
    /// Memory is read in blocks (a group, an item head) and each item definition is looked up
    /// once: the map holds many thousand items and a read must not stall the frame.
    fn stack_items(&self, inv: usize, heads: bool) -> Result<Vec<(usize, Stack)>, String> {
        Ok(self
            .walk(inv, heads, Some(self.item))?
            .into_iter()
            .map(|(item, _, s)| (item, s))
            .collect())
    }

    /// Every stack in the item map as (item structure, item hash, stack); `only` keeps one hash.
    fn walk(
        &self,
        inv: usize,
        heads: bool,
        only: Option<u32>,
    ) -> Result<Vec<(usize, u32, Stack)>, String> {
        let l = &self.layout;
        let container = read::<usize>(inv + l.container)
            .filter(|p| *p != 0)
            .ok_or("no item container")?;
        let count = read::<u32>(container + l.group_count).unwrap_or(0) as usize;
        let groups = read::<usize>(container + l.groups).unwrap_or(0);
        if !(1..=MAX_GROUPS).contains(&count) || groups == 0 {
            return Err(format!("the item map looks wrong ({count} groups)"));
        }
        let need = l.item_def.max(l.item_count) + 8;
        if need > HEAD_BYTES {
            return Err("the item offsets lie beyond the block that is read".into());
        }
        let u64_at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        let mut hashes: HashMap<usize, Option<u32>> = HashMap::new();
        let mut out = Vec::new();
        for g in 0..count {
            let group = groups + g * l.group_size;
            let Some(block) = crate::win::read_bytes(group, l.group_size) else {
                continue;
            };
            for slot in 0..l.slots {
                if block[slot] >= 0x80 {
                    continue;
                }
                let at = l.slots + slot * l.slot_size + l.slot_item;
                if at + 8 > block.len() {
                    continue;
                }
                let item = u64_at(&block, at) as usize;
                if item == 0 {
                    continue;
                }
                let Some(head) = crate::win::read_bytes(item, HEAD_BYTES) else {
                    continue;
                };
                let def = u64_at(&head, l.item_def) as usize;
                if def == 0 {
                    continue;
                }
                let hash = *hashes
                    .entry(def)
                    .or_insert_with(|| read::<u32>(def + l.def_hash));
                let Some(hash) = hash.filter(|h| only.map_or(true, |w| w == *h)) else {
                    continue;
                };
                out.push((
                    item,
                    hash,
                    Stack {
                        count: u64_at(&head, l.item_count) as i64,
                        head: if heads { head } else { Vec::new() },
                    },
                ));
            }
        }
        Ok(out)
    }

    fn txn_none(&self) -> Result<u32, String> {
        read::<u32>(self.txn_none)
            .ok_or_else(|| "the no-transaction value is not readable".to_string())
    }
}

impl GamePurse {
    /// The game's own count of the cash item (the wallet on screen, measured).
    fn count(&self, inv: usize) -> i64 {
        // SAFETY: the game's count function: (item query, item hash) -> count.
        let total = unsafe {
            let f: unsafe extern "system" fn(usize, u32) -> i32 =
                std::mem::transmute(self.item_count_fn);
            f(inv + self.layout.query, self.item)
        };
        i64::from(total)
    }
}

impl Purse for GamePurse {
    fn read(&mut self) -> Result<Snapshot, String> {
        let inv = self.inventory()?;
        Ok(Snapshot {
            total: self.count(inv),
            stacks: self.stacks(inv, true)?,
        })
    }

    fn wallet(&mut self) -> Result<i64, String> {
        let inv = self.inventory()?;
        Ok(self.count(inv))
    }

    fn group_tag(&self, stack: &Stack) -> Option<u32> {
        let at = self.layout.item_group_tag?;
        let b = stack.head.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_counts(&mut self) -> Result<Snapshot, String> {
        let inv = self.inventory()?;
        Ok(Snapshot {
            total: 0,
            stacks: self.stacks(inv, false)?,
        })
    }

    fn items(&mut self) -> Result<Vec<(u32, i64)>, String> {
        let inv = self.inventory()?;
        Ok(self
            .walk(inv, false, None)?
            .into_iter()
            .map(|(_, hash, s)| (hash, s.count))
            .collect())
    }

    fn give(&mut self, n: u32) -> Result<bool, String> {
        let inv = self.inventory()?;
        let object = read::<usize>(inv + self.layout.txn_object)
            .filter(|p| *p != 0)
            .ok_or("the inventory has no transaction object")?;
        let none = self.txn_none()?;
        let mut txn = none;
        let flag = 0u8;
        // SAFETY: the game's add function: (object, out txn, item, count, reason, flag pointer).
        unsafe {
            let f: unsafe extern "system" fn(usize, *mut u32, u32, i64, u32, *const u8) =
                std::mem::transmute(self.add_fn);
            f(
                object,
                &mut txn,
                self.item,
                i64::from(n),
                self.add_reason,
                &flag,
            );
        }
        Ok(txn != none)
    }

    fn adjust_stack(&mut self, index: usize, expect: i64, delta: i64) -> Result<i64, String> {
        let inv = self.inventory()?;
        let items = self.stack_items(inv, false)?;
        let (item, stack) = items
            .get(index)
            .ok_or_else(|| format!("stack {index} does not exist"))?;
        if stack.count != expect {
            return Err(format!("stack {index} holds {}, not {expect}", stack.count));
        }
        let new = expect
            .checked_add(delta)
            .filter(|n| *n >= 0)
            .ok_or("the new count would be negative")?;
        let at = item + self.layout.item_count;
        if !crate::win::write::<i64>(at, new) {
            return Err("the stack count is not writable memory".into());
        }
        read::<i64>(at).ok_or_else(|| "the stack count cannot be read back".to_string())
    }

    fn refresh_displays(&mut self) -> Result<String, String> {
        let r = self.refresh.as_ref().ok_or("no event bus configured")?;
        let bus = read::<usize>(r.cell)
            .filter(|p| *p != 0)
            .ok_or("the event bus does not exist yet")?;
        let flag = read::<u8>(bus + r.flag).ok_or("the refresh flag is not readable")?;
        let pending = read::<u32>(bus + r.pending).unwrap_or(u32::MAX);
        if !crate::win::write::<u8>(bus + r.flag, 1) {
            return Err("the refresh flag is not writable".into());
        }
        Ok(format!(
            "refresh flag set (was {flag}, pending events {pending})"
        ))
    }

    fn refresh_state(&mut self) -> Option<String> {
        let r = self.refresh.as_ref()?;
        let bus = read::<usize>(r.cell).filter(|p| *p != 0)?;
        Some(format!(
            "refresh flag {}, pending events {}",
            read::<u8>(bus + r.flag)?,
            read::<u32>(bus + r.pending)?
        ))
    }

    fn take(&mut self, n: u32) -> Result<bool, String> {
        let inv = self.inventory()?;
        let none = self.txn_none()?;
        let mut txn = none;
        // SAFETY: the game's remove function: (item query, out txn, item, count, reason, 0).
        unsafe {
            let f: unsafe extern "system" fn(usize, *mut u32, u32, i64, u32, i32) =
                std::mem::transmute(self.remove_fn);
            f(
                inv + self.layout.query,
                &mut txn,
                self.item,
                i64::from(n),
                self.remove_reason,
                0,
            );
        }
        Ok(txn != none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering::SeqCst};

    // The fake game functions are plain functions, so what they see lives in statics.
    static INVENTORY: AtomicUsize = AtomicUsize::new(0);
    static TOTAL: AtomicI64 = AtomicI64::new(0);
    static ASKED_ID: AtomicU32 = AtomicU32::new(0);
    static LAST: [AtomicI64; 5] = [const { AtomicI64::new(-1) }; 5];
    static REFUSE: AtomicU32 = AtomicU32::new(0);
    const NONE: u32 = 0xFFFF_FFFF;

    unsafe extern "system" fn fake_inventory_get(id: u32) -> usize {
        ASKED_ID.store(id, SeqCst);
        INVENTORY.load(SeqCst)
    }
    unsafe extern "system" fn fake_count(query: usize, hash: u32) -> i32 {
        assert_eq!(query, INVENTORY.load(SeqCst) + QUERY);
        assert_eq!(hash, ITEM);
        TOTAL.load(SeqCst) as i32
    }
    unsafe extern "system" fn fake_remove(
        query: usize,
        txn: *mut u32,
        hash: u32,
        n: i64,
        reason: u32,
        zero: i32,
    ) {
        assert_eq!(
            (query, hash, zero),
            (INVENTORY.load(SeqCst) + QUERY, ITEM, 0)
        );
        LAST[0].store(-n, SeqCst);
        LAST[1].store(i64::from(reason), SeqCst);
        if REFUSE.load(SeqCst) == 0 {
            *txn = 5;
        }
    }
    unsafe extern "system" fn fake_add(
        object: usize,
        txn: *mut u32,
        hash: u32,
        n: i64,
        reason: u32,
        flag: *const u8,
    ) {
        assert_eq!((object, hash, *flag), (0xABC0, ITEM, 0));
        LAST[2].store(n, SeqCst);
        LAST[3].store(i64::from(reason), SeqCst);
        if REFUSE.load(SeqCst) == 0 {
            *txn = 6;
        }
    }

    // A made-up layout (not the game's).
    const QUERY: usize = 0x40;
    const ITEM: u32 = 0x1234_5678;
    fn layout() -> Layout {
        Layout {
            entity_id: 0x10,
            query: QUERY,
            txn_object: 0x48,
            container: 0x8,
            group_count: 0x20,
            groups: 0x28,
            group_size: 0x30 + 3 * 16,
            slots: 3,
            slot_size: 16,
            slot_item: 8,
            item_def: 0x10,
            def_hash: 0x4,
            item_count: 0x18,
            item_group_tag: Some(0x24),
        }
    }

    /// Builds a fake inventory: two groups of three slots; slot 0 of group 0 and slot 2 of group 1
    /// hold cash stacks, slot 1 of group 0 holds another item, the rest are empty.
    struct World {
        _keep: Vec<Box<[u8]>>,
        purse: GamePurse,
    }

    fn world() -> World {
        let l = layout();
        let mut keep: Vec<Box<[u8]>> = Vec::new();
        let mut alloc = |n: usize| -> usize {
            let b = vec![0u8; n].into_boxed_slice();
            let at = b.as_ptr() as usize;
            keep.push(b);
            at
        };
        let put = |at: usize, bytes: &[u8]| unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len())
        };
        let def_cash = alloc(0x20);
        put(def_cash + l.def_hash, &ITEM.to_le_bytes());
        let def_other = alloc(0x20);
        put(def_other + l.def_hash, &0xDEAD_u32.to_le_bytes());
        let item = |def: usize, count: i64, tag: u8, alloc: &mut dyn FnMut(usize) -> usize| {
            let at = alloc(0x80);
            put(at + l.item_def, &def.to_le_bytes());
            put(at + l.item_count, &count.to_le_bytes());
            put(at, &[tag]);
            put(at + 0x24, &[tag, 0, 0, 0x7E]);
            at
        };
        let wallet = item(def_cash, 480, 0xA1, &mut alloc);
        let bank = item(def_cash, 20, 0xB2, &mut alloc);
        let other = item(def_other, 9, 0xC3, &mut alloc);
        let groups = alloc(2 * l.group_size);
        let slot = |g: usize, s: usize| {
            groups + g * l.group_size + l.slots + s * l.slot_size + l.slot_item
        };
        // control bytes: 0 = used, 0xFF = empty
        for g in 0..2 {
            put(groups + g * l.group_size, &[0xFF; 3]);
        }
        put(groups, &[0, 0, 0xFF]);
        put(groups + l.group_size, &[0xFF, 0xFF, 0]);
        put(slot(0, 0), &wallet.to_le_bytes());
        put(slot(0, 1), &other.to_le_bytes());
        put(slot(1, 2), &bank.to_le_bytes());
        let container = alloc(0x40);
        put(container + l.group_count, &2u32.to_le_bytes());
        put(container + l.groups, &groups.to_le_bytes());
        let inv = alloc(0x80);
        put(inv + l.container, &container.to_le_bytes());
        put(inv + l.txn_object, &0xABC0usize.to_le_bytes());
        let ped = alloc(0x40);
        put(ped + l.entity_id, &0x77u32.to_le_bytes());
        let ped_cell = alloc(8);
        put(ped_cell, &ped.to_le_bytes());
        let none = alloc(4);
        put(none, &NONE.to_le_bytes());
        INVENTORY.store(inv, SeqCst);
        TOTAL.store(500, SeqCst);
        REFUSE.store(0, SeqCst);
        let purse = GamePurse {
            ped_cell,
            txn_none: none,
            inventory_get: fake_inventory_get as *const () as usize,
            item_count_fn: fake_count as *const () as usize,
            add_fn: fake_add as *const () as usize,
            remove_fn: fake_remove as *const () as usize,
            layout: l,
            item: ITEM,
            add_reason: 0xAD,
            remove_reason: 0xDE,
            refresh: None,
        };
        World { _keep: keep, purse }
    }

    // The statics are shared, so everything runs in one test.
    #[test]
    fn reads_stacks_and_queues_changes_through_the_game_functions() {
        let mut w = world();
        let s = w.purse.read().unwrap();
        assert_eq!(
            ASKED_ID.load(SeqCst),
            0x77,
            "the entity id of the player is asked for"
        );
        assert_eq!(s.total, 500);
        let counts: Vec<i64> = s.stacks.iter().map(|k| k.count).collect();
        assert_eq!(counts, vec![480, 20], "only the cash stacks, in map order");
        assert_eq!(s.stacks[0].head[0], 0xA1);
        assert_eq!(s.stacks[1].head[0], 0xB2);
        assert_eq!(s.stacks[0].head.len(), HEAD_BYTES);
        assert_eq!(
            w.purse.wallet(),
            Ok(500),
            "the wallet is the game's own count"
        );
        assert_eq!(w.purse.group_tag(&s.stacks[1]), Some(0x7E00_00B2));
        let counts_only = w.purse.read_counts().unwrap();
        assert_eq!(
            w.purse.group_tag(&counts_only.stacks[0]),
            None,
            "no head, no tag"
        );

        assert_eq!(w.purse.take(1), Ok(true));
        assert_eq!((LAST[0].load(SeqCst), LAST[1].load(SeqCst)), (-1, 0xDE));
        assert_eq!(w.purse.give(1), Ok(true));
        assert_eq!((LAST[2].load(SeqCst), LAST[3].load(SeqCst)), (1, 0xAD));

        REFUSE.store(1, SeqCst);
        assert_eq!(
            w.purse.take(1),
            Ok(false),
            "a transaction left at the none value is a refusal"
        );
        assert_eq!(w.purse.give(1), Ok(false));

        // no player yet / a wrong item map are errors, not crashes
        let mut broken = world();
        broken.purse.ped_cell = broken.purse.txn_none; // holds 0xFFFFFFFF: not a pointer
        assert!(broken.purse.read().is_err());
        let mut nomap = world();
        nomap.purse.layout.group_count += 0x10; // reads 0 groups
        assert!(nomap.purse.read().unwrap_err().contains("looks wrong"));
    }

    #[test]
    fn the_layout_names_the_missing_offset() {
        let mut map: HashMap<String, usize> =
            Layout::NAMES.iter().map(|n| (n.to_string(), 1)).collect();
        assert!(Layout::from_map(&map).is_ok());
        map.remove("MAP_SLOT_ITEM");
        assert_eq!(
            Layout::from_map(&map).unwrap_err(),
            "[layout] MAP_SLOT_ITEM is missing"
        );
    }
}
