//! The vehicles the game keeps track of for the player, read from the script's tracking object.
//!
//! The object is found without stored addresses: its class record is looked up through the
//! program imports, then the heap is searched (a little per frame) for the 8-byte address of that
//! record, which is the first word of every object of the class. A hit counts only if its lists
//! are readable. Everything here only reads.
//!
//! The entries of the position list are `{f32 x, y, z; ...; f32 heading; u32 key}`; the game
//! refreshes them about every 45 seconds, not every frame.

use crate::query::{class_record, missing, qry, Search};
use crate::scripts::{Layout, Mem};
use crate::tracking::TrkLayout;

/// One tracked vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracked {
    pub key: u32,
    pub pos: [f32; 3],
    pub heading: f32,
}

const NAMES: [&str; 8] = [
    "QRY_FLEET_HASH",
    "QRY_FLEET_CLASS",
    "QRY_FLEET_LIST",
    "QRY_FLEET_POS",
    "QRY_FLEET_HEADING",
    "QRY_FLEET_KEY",
    "SELF_LISTS",
    "SELF_LIST_STEP",
];
const MAX_ENTRIES: usize = 256;
/// Frames between two reads once the object is known.
const READ_EVERY: u32 = 120;

#[derive(Default)]
pub struct Fleet {
    addr: Option<usize>,
    class: usize,
    search: Option<Search>,
    last: Vec<Tracked>,
    frames: u32,
    failed: bool,
}

fn finite(v: f32) -> bool {
    v.is_finite() && v.abs() < 1.0e6
}

impl Fleet {
    /// The vehicles of the last read (empty until the object is found and read).
    pub fn vehicles(&self) -> &[Tracked] {
        &self.last
    }

    /// Whether the layout asks for this at all.
    pub fn wanted(t: Option<&TrkLayout>) -> bool {
        qry(t, "QRY_FLEET").is_some_and(|v| v != 0)
    }

    /// The object's lists are readable (guards against a stale copy of the class word).
    fn valid(mem: &dyn Mem, t: Option<&TrkLayout>, obj: usize) -> bool {
        let g = |n: &str| qry(t, n).unwrap_or(0);
        (0..5).all(|i| {
            let at = obj + g("SELF_LISTS") + i * g("SELF_LIST_STEP");
            let Some(w) = mem.u64(at).filter(|w| *w > 0xFFF) else {
                return false;
            };
            let count = mem.u32(w as usize + g("WRAP_COUNT")).unwrap_or(u32::MAX) as usize;
            let arr = mem.u64(w as usize + g("WRAP_ARRAY")).unwrap_or(0);
            count <= MAX_ENTRIES && arr > 0xFFF && mem.u64(arr as usize).is_some()
        })
    }

    /// The tracked vehicles now (None if the object is not there).
    pub fn read(mem: &dyn Mem, t: Option<&TrkLayout>, obj: usize) -> Option<Vec<Tracked>> {
        let g = |n: &str| qry(t, n).unwrap_or(0);
        let list = g("QRY_FLEET_LIST");
        let w = mem.u64(obj + g("SELF_LISTS") + list * g("SELF_LIST_STEP"))? as usize;
        let count = mem.u32(w + g("WRAP_COUNT"))? as usize;
        let arr = mem.u64(w + g("WRAP_ARRAY"))? as usize;
        let esz = mem.u32(arr + g("ARR_ELEM_SIZE"))? as usize;
        if count > MAX_ENTRIES || esz == 0 || esz > 256 {
            return None;
        }
        let mut out = Vec::new();
        for k in 0..count {
            let e = mem.bytes(arr + g("ARR_DATA") + k * esz, esz)?;
            let f = |at: usize| f32::from_le_bytes(e[at..at + 4].try_into().unwrap());
            let (p, h) = (g("QRY_FLEET_POS"), g("QRY_FLEET_HEADING"));
            let key = g("QRY_FLEET_KEY");
            if p + 12 > esz || h + 4 > esz || key + 4 > esz {
                return None;
            }
            let pos = [f(p), f(p + 4), f(p + 8)];
            if !pos.iter().copied().all(finite) {
                continue;
            }
            out.push(Tracked {
                key: u32::from_le_bytes(e[key..key + 4].try_into().unwrap()),
                pos,
                heading: f(h),
            });
        }
        Some(out)
    }

    /// Called every frame: finds the object, then logs the vehicles when they change.
    pub fn step(
        &mut self,
        mem: &dyn Mem,
        sl: &Layout,
        t: Option<&TrkLayout>,
        out: &mut Vec<String>,
    ) {
        if self.failed {
            return;
        }
        if self.addr.is_none() && self.search.is_none() {
            if let Err(e) = missing(t, &NAMES) {
                out.push(format!("FLEET off: {e}"));
                self.failed = true;
                return;
            }
            let g = |n: &str| qry(t, n).unwrap_or(0);
            match class_record(mem, sl, t, g("QRY_FLEET_HASH") as u32, g("QRY_FLEET_CLASS")) {
                // the program list is not there yet (the game is still loading): try later
                Err(_) => {
                    self.frames += 1;
                    return;
                }
                Ok(rec) => {
                    self.class = rec;
                    out.push(format!(
                        "FLEET looking for the tracking object (class record {rec:#x})"
                    ));
                    self.search = Some(Search::new(
                        (rec as u64).to_le_bytes().to_vec(),
                        8,
                        crate::win::regions(0x2_0000),
                    ));
                }
            }
        }
        if let Some(s) = &mut self.search {
            if s.advance(mem) {
                let hit = s.hits().iter().copied().find(|h| Self::valid(mem, t, *h));
                let n = s.hits().len();
                self.search = None;
                match hit {
                    Some(h) => {
                        out.push(format!("FLEET tracking object at {h:#x} ({n} hit(s))"));
                        self.addr = Some(h);
                        self.frames = READ_EVERY;
                    }
                    None => out.push(format!(
                        "FLEET no usable object among {n} hit(s); searching again"
                    )),
                }
            }
            return;
        }
        let Some(obj) = self.addr else { return };
        self.frames += 1;
        if self.frames < READ_EVERY {
            return;
        }
        self.frames = 0;
        if mem.u64(obj) != Some(self.class as u64) || !Self::valid(mem, t, obj) {
            out.push("FLEET the tracking object is gone (a new game was loaded?)".into());
            self.addr = None;
            self.last.clear();
            return;
        }
        if let Some(now) = Self::read(mem, t, obj) {
            if now != self.last {
                for v in &now {
                    if !self.last.contains(v) {
                        out.push(format!(
                            "FLEET vehicle {:08X} at {:.1} {:.1} {:.1} heading {:.2}",
                            v.key, v.pos[0], v.pos[1], v.pos[2], v.heading
                        ));
                    }
                }
                for v in &self.last {
                    if !now.iter().any(|n| n.key == v.key) {
                        out.push(format!("FLEET vehicle {:08X} no longer tracked", v.key));
                    }
                }
                self.last = now;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};

    #[derive(Default)]
    struct Fake(BTreeMap<usize, u8>);
    impl Fake {
        fn put(&mut self, at: usize, b: &[u8]) {
            for (i, x) in b.iter().enumerate() {
                self.0.insert(at + i, *x);
            }
        }
    }
    impl Mem for Fake {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            (0..len).map(|i| self.0.get(&(addr + i)).copied()).collect()
        }
    }

    fn layout() -> TrkLayout {
        let mut m = HashMap::new();
        for (k, v) in [
            ("QRY_FLEET", 1usize),
            ("QRY_FLEET_HASH", 0xE8E47D1),
            ("QRY_FLEET_CLASS", 2),
            ("QRY_FLEET_LIST", 2),
            ("QRY_FLEET_POS", 0),
            ("QRY_FLEET_HEADING", 0x10),
            ("QRY_FLEET_KEY", 0x14),
            ("SELF_LISTS", 8),
            ("SELF_LIST_STEP", 8),
            ("WRAP_ARRAY", 8),
            ("WRAP_COUNT", 0x10),
            ("ARR_ELEM_SIZE", 0x10),
            ("ARR_DATA", 0x28),
        ] {
            m.insert(k.to_owned(), v);
        }
        TrkLayout::from_map_optional(&m, 0)
    }

    /// An object at 0xA000 whose list 2 holds one vehicle; the other lists are empty.
    fn world(x: f32) -> Fake {
        let mut m = Fake::default();
        let w64 = |m: &mut Fake, at: usize, v: u64| m.put(at, &v.to_le_bytes());
        m.put(0xA000, &[0u8; 0x48]);
        w64(&mut m, 0xA000, 0x9110);
        for i in 0..5usize {
            let w = 0xB000 + i * 0x40;
            w64(&mut m, 0xA008 + i * 8, w as u64);
            let arr = 0xC000 + i * 0x200;
            w64(&mut m, w + 8, arr as u64);
            m.put(w + 0x10, &(if i == 2 { 1u32 } else { 0 }).to_le_bytes());
            m.put(arr, &[0u8; 8]);
            m.put(arr + 8, &4u32.to_le_bytes());
            m.put(arr + 0x10, &32u32.to_le_bytes());
            m.put(arr + 0x28, &[0u8; 64]);
        }
        let e = 0xC000 + 2 * 0x200 + 0x28;
        m.put(e, &x.to_le_bytes());
        m.put(e + 4, &(-938.5f32).to_le_bytes());
        m.put(e + 8, &2.9f32.to_le_bytes());
        m.put(e + 0x10, &1.5f32.to_le_bytes());
        m.put(e + 0x14, &0x5ED4AED6u32.to_le_bytes());
        m
    }

    #[test]
    fn the_vehicles_are_read_from_the_position_list() {
        let t = layout();
        let m = world(-56.0);
        assert!(Fleet::valid(&m, Some(&t), 0xA000));
        let v = Fleet::read(&m, Some(&t), 0xA000).unwrap();
        assert_eq!(
            v,
            vec![Tracked {
                key: 0x5ED4AED6,
                pos: [-56.0, -938.5, 2.9],
                heading: 1.5
            }]
        );
    }

    #[test]
    fn a_copy_of_the_class_word_with_unreadable_lists_is_not_taken() {
        let t = layout();
        let mut m = Fake::default();
        m.put(0xA000, &0x9110u64.to_le_bytes());
        m.put(0xA008, &[0x4d, 0x6f, 0xcc, 0xab, 0x1e, 0x14, 0x00, 0x80]);
        assert!(!Fleet::valid(&m, Some(&t), 0xA000));
    }

    #[test]
    fn nan_and_huge_positions_are_skipped() {
        let t = layout();
        let m = world(f32::NAN);
        assert_eq!(Fleet::read(&m, Some(&t), 0xA000).unwrap(), vec![]);
        let m = world(3.0e9);
        assert_eq!(Fleet::read(&m, Some(&t), 0xA000).unwrap(), vec![]);
    }

    #[test]
    fn without_the_layout_entries_it_stays_off_and_says_why() {
        let m = Fake::default();
        let mut f = Fleet::default();
        let mut out = Vec::new();
        f.step(&m, &Layout::default(), None, &mut out);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].starts_with("FLEET off: [layout] entries missing"),
            "{out:?}"
        );
        f.step(&m, &Layout::default(), None, &mut out);
        assert_eq!(out.len(), 1);
    }
}
