//! A read-only look at the engine's list of persistent vehicle records and at the script data
//! tables that go with it.
//!
//! The engine keeps a list of 224-byte vehicle records (a record is the snapshot of one vehicle:
//! model data, parts, colours, with a random id); the saved "Vehicles" block is built from it.
//! What the scripts do with the ids (the phone's vehicle list, the garage slots) is script data.
//! One dump logs every record and writes them with their arrays into a numbered file, and logs
//! the registry tables of the two vehicle script blocks. Two dumps taken around a registration
//! show what the game stores and where. Nothing is written to the game.
//!
//! The places come from the private settings file (`[layout]`): `VEH_LIST` and `REG_BASE`
//! (image-relative addresses), and `REG_STRIDE` (default 0x58).

use crate::scripts::Mem;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VehLayout {
    /// The list: u32 capacity, u32 count, pointer to the array of record pointers.
    pub list: usize,
    /// Registry table of script block 0; block k is at `reg_base + k * reg_stride`.
    pub reg_base: usize,
    pub reg_stride: usize,
}

impl VehLayout {
    pub const NAMES: [&'static str; 2] = ["VEH_LIST", "REG_BASE"];
    /// Registry table numbers (index of the block in the save directory order).
    pub const REG_BLOCKS: [usize; 2] = [16, 36];

    pub fn from_map(
        map: &std::collections::HashMap<String, usize>,
        base: usize,
    ) -> Result<VehLayout, String> {
        let get = |n: &str| {
            map.get(n)
                .map(|v| base + v)
                .ok_or_else(|| format!("[layout] {n} is missing"))
        };
        Ok(VehLayout {
            list: get("VEH_LIST")?,
            reg_base: get("REG_BASE")?,
            reg_stride: map.get("REG_STRIDE").copied().unwrap_or(0x58),
        })
    }
}

const RECORD: usize = 224;
const MAX_RECORDS: usize = 4096;
const MAX_ARRAY: usize = 4096;
const MAX_SLOTS: usize = 65536;
const KEEP: usize = 256;
const PERSISTENT: u64 = 1 << 32;

fn plausible(p: u64) -> bool {
    (0x1000..0x7FFF_FFFF_FFFF).contains(&p)
}

/// A dynamic array of a record: element count at `count_at`, pointer at `ptr_at`.
fn array(mem: &dyn Mem, rec: &[u8], count_at: usize, ptr_at: usize, elem: usize) -> Vec<u8> {
    let count = u32::from_le_bytes(rec[count_at..count_at + 4].try_into().unwrap()) as usize;
    let ptr = u64::from_le_bytes(rec[ptr_at..ptr_at + 8].try_into().unwrap());
    if count == 0 || count > MAX_ARRAY || !plausible(ptr) {
        return Vec::new();
    }
    mem.bytes(ptr as usize, count * elem).unwrap_or_default()
}

/// Records as (pointer, 224 bytes), with the list's count; `None` if the list is unreadable.
pub fn records(mem: &dyn Mem, l: &VehLayout) -> Option<(u32, Vec<(usize, Vec<u8>)>)> {
    let head = mem.bytes(l.list, 16)?;
    let count = u32::from_le_bytes(head[4..8].try_into().unwrap());
    let arr = u64::from_le_bytes(head[8..16].try_into().unwrap());
    if count as usize > MAX_RECORDS || (count > 0 && !plausible(arr)) {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..count as usize {
        let Some(p) = mem.u64(arr as usize + 8 * i).filter(|p| plausible(*p)) else {
            continue;
        };
        if let Some(rec) = mem.bytes(p as usize, RECORD) {
            out.push((p as usize, rec));
        }
    }
    Some((count, out))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The dump file: per record `VRC1`, index, the record, then four arrays (each: tag, byte length,
/// bytes): ids at +40, array at +56, items at +72 (48 bytes each) and ids at +168.
pub fn encode(mem: &dyn Mem, recs: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, (_, rec)) in recs.iter().enumerate() {
        out.extend_from_slice(b"VRC1");
        out.extend_from_slice(&(i as u32).to_le_bytes());
        out.extend_from_slice(rec);
        for (tag, count_at, ptr_at, elem) in [
            (1u32, 36, 40, 4),
            (2, 52, 56, 4),
            (3, 68, 72, 48),
            (4, 164, 168, 4),
        ] {
            let data = array(mem, rec, count_at, ptr_at, elem);
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&data);
        }
    }
    out
}

/// One registry table: its entries as (key, value) with the first bytes behind the value.
pub fn registry(mem: &dyn Mem, l: &VehLayout, block: usize) -> Option<Vec<(u64, u64, Vec<u8>)>> {
    let t = l.reg_base + l.reg_stride * block;
    // Seen in the game: +0 vtable, +0x18 capacity, +0x1C used count, +0x20 pointer to the entries.
    let slots = mem.u32(t + 0x1C)? as usize;
    let ents = mem.u64(t + 0x20).filter(|p| plausible(*p))? as usize;
    if slots == 0 || slots > MAX_SLOTS {
        return None;
    }
    let mut out = Vec::new();
    for j in 0..slots {
        let Some(e) = mem.bytes(ents + 16 * j, 16) else {
            break;
        };
        let (key, val) = (u64_at(&e, 0), u64_at(&e, 8));
        if key == 0 || val == 0 {
            continue;
        }
        let head = if plausible(val) {
            mem.bytes(val as usize, KEEP)
                .or_else(|| mem.bytes(val as usize, 32))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        out.push((key, val, head));
    }
    Some(out)
}

#[derive(Default)]
pub struct Dumper {
    next: u32,
}

impl Dumper {
    pub fn new() -> Dumper {
        Dumper { next: 1 }
    }

    /// `statics` are the (base, length) ranges of the script threads' data blocks, to tell where a
    /// registry value points.
    pub fn dump(
        &mut self,
        mem: &dyn Mem,
        l: &VehLayout,
        statics: &[(usize, usize)],
        dir: &Path,
        out: &mut Vec<String>,
    ) {
        if self.next == 0 {
            self.next = 1;
        }
        while dir
            .join(format!("estates-veh-{:02}.bin", self.next))
            .exists()
        {
            self.next += 1;
        }
        let n = self.next;
        match records(mem, l) {
            None => out.push("VEHICLES the record list is not readable".into()),
            Some((count, recs)) => {
                let persistent = recs
                    .iter()
                    .filter(|(_, r)| u64_at(r, 0) & PERSISTENT != 0)
                    .count();
                out.push(format!(
                    "VEHICLES list count {count}: {} record(s) read, {persistent} persistent",
                    recs.len()
                ));
                for (i, (p, r)) in recs.iter().enumerate() {
                    out.push(format!(
                        "VEHREC {i}: ptr {p:#x} id {:08X} mask {:#x} flags {:#x} f20 {:04X} f24 {:08X} f28 {:08X} counts {}/{}/{}/{}",
                        u32_at(r, 16),
                        u64_at(r, 0),
                        u64_at(r, 8),
                        u16::from_le_bytes([r[20], r[21]]),
                        u32_at(r, 24),
                        u32_at(r, 28),
                        u32_at(r, 36),
                        u32_at(r, 52),
                        u32_at(r, 68),
                        u32_at(r, 164)
                    ));
                }
                let bytes = encode(mem, &recs);
                let name = format!("estates-veh-{n:02}.bin");
                match std::fs::write(dir.join(&name), bytes) {
                    Ok(()) => out.push(format!("VEHICLES written to {name}")),
                    Err(e) => out.push(format!("VEHICLES not written: {e}")),
                }
            }
        }
        let mut file = Vec::new();
        for block in VehLayout::REG_BLOCKS {
            match registry(mem, l, block) {
                None => {
                    let t = l.reg_base + l.reg_stride * block;
                    let raw = mem
                        .bytes(t, l.reg_stride)
                        .map_or("unreadable".to_owned(), |b| {
                            b.iter()
                                .map(|x| format!("{x:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        });
                    out.push(format!(
                        "REG block {block}: table not readable, raw [{raw}]"
                    ));
                }
                Some(entries) => {
                    out.push(format!("REG block {block}: {} entr(ies)", entries.len()));
                    let t = l.reg_base + l.reg_stride * block;
                    if let Some(ep) = mem.u64(t + 0x20).filter(|p| plausible(*p)) {
                        let raw = mem
                            .bytes(ep as usize, 96)
                            .map_or("unreadable".to_owned(), |b| {
                                b.iter()
                                    .map(|x| format!("{x:02X}"))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            });
                        out.push(format!("REG block {block}: first entry bytes [{raw}]"));
                    }
                    for (key, val, head) in entries.iter().take(64) {
                        let inside = statics.iter().position(|(b, len)| {
                            (*val as usize) >= *b && (*val as usize) < b + len
                        });
                        out.push(format!(
                            "REG block {block}: key {key:#x} value {val:#x} {}",
                            inside.map_or("outside thread data".to_owned(), |i| format!(
                                "inside thread data {i}"
                            ))
                        ));
                        file.extend_from_slice(b"REG1");
                        file.extend_from_slice(&(block as u32).to_le_bytes());
                        file.extend_from_slice(&key.to_le_bytes());
                        file.extend_from_slice(&val.to_le_bytes());
                        file.extend_from_slice(&(head.len() as u32).to_le_bytes());
                        file.extend_from_slice(head);
                    }
                }
            }
        }
        if !file.is_empty() {
            let name = format!("estates-reg-{n:02}.bin");
            match std::fs::write(dir.join(&name), file) {
                Ok(()) => out.push(format!("REG written to {name}")),
                Err(e) => out.push(format!("REG not written: {e}")),
            }
        }
        self.next += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        regions: Vec<(usize, Vec<u8>)>,
    }

    impl Fake {
        fn put(&mut self, addr: usize, bytes: &[u8]) {
            self.regions.push((addr, bytes.to_vec()));
        }
    }

    impl Mem for Fake {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            self.regions.iter().find_map(|(b, d)| {
                (addr >= *b && addr + len <= *b + d.len())
                    .then(|| d[addr - b..addr - b + len].to_vec())
            })
        }
    }

    fn layout() -> VehLayout {
        VehLayout {
            list: 0x1000,
            reg_base: 0x2000,
            reg_stride: 0x58,
        }
    }

    /// Two records: id 0xAAAA, persistent (bit 32), with 2 ids behind +40; id 0xBBBB temporary.
    fn world() -> Fake {
        let mut m = Fake::default();
        let mut head = vec![0u8; 16];
        head[4..8].copy_from_slice(&2u32.to_le_bytes());
        head[8..16].copy_from_slice(&0x3000u64.to_le_bytes());
        m.put(0x1000, &head);
        let mut arr = Vec::new();
        arr.extend_from_slice(&0x4000u64.to_le_bytes());
        arr.extend_from_slice(&0x5000u64.to_le_bytes());
        m.put(0x3000, &arr);
        for (at, id, mask, with_ids) in [
            (0x4000usize, 0xAAAAu32, 0x1_0000_00FCu64, true),
            (0x5000, 0xBBBB, 0xFFFF_FF03, false),
        ] {
            let mut r = vec![0u8; RECORD];
            r[0..8].copy_from_slice(&mask.to_le_bytes());
            r[16..20].copy_from_slice(&id.to_le_bytes());
            r[24..28].copy_from_slice(&0x1234_5678u32.to_le_bytes());
            if with_ids {
                r[36..40].copy_from_slice(&2u32.to_le_bytes());
                r[40..48].copy_from_slice(&0x6000u64.to_le_bytes());
            }
            m.put(at, &r);
        }
        m.put(0x6000, &[1, 0, 0, 0, 2, 0, 0, 0]);
        m
    }

    #[test]
    fn the_records_are_read_with_their_ids_and_the_persistent_ones_counted() {
        let m = world();
        let (count, recs) = records(&m, &layout()).unwrap();
        assert_eq!((count, recs.len()), (2, 2));
        assert_eq!(u32_at(&recs[0].1, 16), 0xAAAA);
        let dir = std::env::temp_dir().join(format!("estates-veh-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        Dumper::new().dump(&m, &layout(), &[], &dir, &mut out);
        assert!(
            out[0].contains("count 2: 2 record(s) read, 1 persistent"),
            "{out:?}"
        );
        assert!(
            out[1].contains("id 0000AAAA") && out[1].contains("f24 12345678"),
            "{}",
            out[1]
        );
        assert!(out[2].contains("id 0000BBBB"));
        assert!(out
            .iter()
            .any(|l| l == "VEHICLES written to estates-veh-01.bin"));
        let file = std::fs::read(dir.join("estates-veh-01.bin")).unwrap();
        assert_eq!(&file[..4], b"VRC1");
        // two records: header 8 + 224 + four array headers (8 each) + the 8 bytes of ids once
        assert_eq!(file.len(), 2 * (8 + RECORD + 4 * 8) + 8);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_or_wild_list_is_handled() {
        let mut m = Fake::default();
        let mut head = vec![0u8; 16];
        head[4..8].copy_from_slice(&0u32.to_le_bytes());
        m.put(0x1000, &head);
        assert_eq!(records(&m, &layout()).unwrap().0, 0);
        let mut wild = vec![0u8; 16];
        wild[4..8].copy_from_slice(&900_000u32.to_le_bytes());
        wild[8..16].copy_from_slice(&0x3000u64.to_le_bytes());
        let mut m = Fake::default();
        m.put(0x1000, &wild);
        assert!(records(&m, &layout()).is_none());
        assert!(records(&Fake::default(), &layout()).is_none());
    }

    #[test]
    fn registry_entries_show_where_their_values_point() {
        let mut m = world();
        let l = layout();
        let t = l.reg_base + l.reg_stride * 16;
        let mut table = vec![0u8; 0x58];
        table[0x18..0x1C].copy_from_slice(&32u32.to_le_bytes());
        table[0x1C..0x20].copy_from_slice(&3u32.to_le_bytes());
        table[0x20..0x28].copy_from_slice(&0x7000u64.to_le_bytes());
        m.put(t, &table);
        let mut ents = Vec::new();
        for (k, v) in [(0x11u64, 0x8010u64), (0, 0), (0x22, 0x9000)] {
            ents.extend_from_slice(&k.to_le_bytes());
            ents.extend_from_slice(&v.to_le_bytes());
        }
        m.put(0x7000, &ents);
        m.put(0x8000, &vec![0xAB; 0x400]);
        m.put(0x9000, &vec![0xCD; 0x400]);
        let e = registry(&m, &l, 16).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].2.len(), KEEP);
        let dir = std::env::temp_dir().join(format!("estates-reg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        Dumper::new().dump(&m, &l, &[(0x8000, 0x100)], &dir, &mut out);
        assert!(
            out.iter().any(|x| x == "REG block 16: 2 entr(ies)"),
            "{out:?}"
        );
        assert!(out
            .iter()
            .any(|x| x.contains("key 0x11 value 0x8010 inside thread data 0")));
        assert!(out
            .iter()
            .any(|x| x.contains("key 0x22 value 0x9000 outside thread data")));
        assert!(out
            .iter()
            .any(|x| x.contains("REG block 36: table not readable")));
        assert!(dir.join("estates-reg-01.bin").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_layout_needs_its_entries() {
        let mut map: std::collections::HashMap<String, usize> = VehLayout::NAMES
            .iter()
            .map(|n| ((*n).to_owned(), 0x10))
            .collect();
        let l = VehLayout::from_map(&map, 0x1000).unwrap();
        assert_eq!((l.list, l.reg_stride), (0x1010, 0x58));
        map.remove("REG_BASE");
        assert_eq!(
            VehLayout::from_map(&map, 0).unwrap_err(),
            "[layout] REG_BASE is missing"
        );
    }
}
