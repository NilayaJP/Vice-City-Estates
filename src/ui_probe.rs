//! A read-only look at the game's user-interface state, to find out how the phone is built.
//!
//! One snapshot logs what the UI systems hold right now: the names (hashes) of the registered
//! movies, the UI scenes with their views, and the per-frame components with their movie names.
//! Snapshots taken with the phone closed, open and closed again show which entries appear. The
//! structure layouts come from static analysis and are only partly confirmed, so every read is
//! checked, the manager layout is tried in two shapes, and raw bytes are logged where something
//! looks unfamiliar. Nothing is written to the game.
//!
//! The places come from the private settings file (`[layout]`): `UI_STORE_ENTRIES`,
//! `UI_STORE_BUCKETS`, `UI_MGR` and `UI_DRAWLIST` (image-relative addresses).

use crate::scripts::Mem;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiLayout {
    /// Cell holding the pointer to the name table's entry array.
    pub entries: usize,
    /// Cell holding the bucket count of the name table (u32).
    pub buckets: usize,
    /// The UI scene manager: a cell that holds its pointer, or the manager itself.
    pub mgr: usize,
    /// A list of component pointers.
    pub drawlist: usize,
}

impl UiLayout {
    pub const NAMES: [&'static str; 4] = [
        "UI_STORE_ENTRIES",
        "UI_STORE_BUCKETS",
        "UI_MGR",
        "UI_DRAWLIST",
    ];

    pub fn from_map(
        map: &std::collections::HashMap<String, usize>,
        base: usize,
    ) -> Result<UiLayout, String> {
        let get = |name: &str| {
            map.get(name)
                .map(|rva| base + rva)
                .ok_or_else(|| format!("[layout] {name} is missing"))
        };
        Ok(UiLayout {
            entries: get("UI_STORE_ENTRIES")?,
            buckets: get("UI_STORE_BUCKETS")?,
            mgr: get("UI_MGR")?,
            drawlist: get("UI_DRAWLIST")?,
        })
    }
}

const ENTRY: usize = 12;
const CHUNK: usize = 64;
const MAX_ENTRIES: usize = 16384;
const NO_SLOT: u32 = 0x3F_FFFF;
const MAX_SCENES: usize = 64;
const MAX_COMPONENTS: usize = 256;

fn plausible(p: u64) -> bool {
    (0x1000..0x7FFF_FFFF_FFFF).contains(&p)
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The movie name hashes in the store's name table.
fn store_hashes(mem: &dyn Mem, l: &UiLayout) -> Option<BTreeSet<u32>> {
    let base = mem.u64(l.entries).filter(|p| plausible(*p))? as usize;
    let mut found = BTreeSet::new();
    'chunks: for c in 0..MAX_ENTRIES / CHUNK {
        let Some(block) = mem.bytes(base + c * CHUNK * ENTRY, CHUNK * ENTRY) else {
            break;
        };
        for e in block.chunks_exact(ENTRY) {
            let hash = u32::from_le_bytes(e[0..4].try_into().unwrap());
            let slot = u32::from_le_bytes(e[4..8].try_into().unwrap());
            if hash != 0 && slot & NO_SLOT != NO_SLOT {
                found.insert(hash);
            }
        }
        if c == MAX_ENTRIES / CHUNK - 1 {
            break 'chunks;
        }
    }
    Some(found)
}

fn ascii_at(mem: &dyn Mem, ptr: u64) -> Option<String> {
    if !plausible(ptr) {
        return None;
    }
    let bytes = mem
        .bytes(ptr as usize, 48)
        .or_else(|| mem.bytes(ptr as usize, 16))?;
    let text: Vec<u8> = bytes
        .iter()
        .copied()
        .take_while(|b| (0x20..0x7F).contains(b))
        .collect();
    (text.len() >= 3).then(|| String::from_utf8_lossy(&text).into_owned())
}

/// The scene pointers, trying the array inline in the manager first and then behind a pointer.
fn scenes(mem: &dyn Mem, mgr: usize) -> Option<(&'static str, Vec<usize>)> {
    let count = mem.u32(mgr + 0x1C)? as usize;
    if count == 0 || count > MAX_SCENES {
        return None;
    }
    let all_ok = |ptrs: &[u64]| {
        ptrs.iter()
            .all(|p| plausible(*p) && mem.bytes(*p as usize, 16).is_some())
    };
    let inline: Vec<u64> = (0..count)
        .filter_map(|i| mem.u64(mgr + 0x20 + 8 * i))
        .collect();
    if inline.len() == count && all_ok(&inline) {
        return Some(("inline", inline.into_iter().map(|p| p as usize).collect()));
    }
    let array = mem.u64(mgr + 0x20).filter(|p| plausible(*p))? as usize;
    let behind: Vec<u64> = (0..count).filter_map(|i| mem.u64(array + 8 * i)).collect();
    (behind.len() == count && all_ok(&behind))
        .then(|| ("pointer", behind.into_iter().map(|p| p as usize).collect()))
}

/// One snapshot. `last` is the set of movie hashes of the previous snapshot.
pub fn snapshot(
    mem: &dyn Mem,
    l: &UiLayout,
    last: &mut Option<BTreeSet<u32>>,
    out: &mut Vec<String>,
) {
    // Name table.
    match store_hashes(mem, l) {
        None => out.push("UI store: the name table is not readable".into()),
        Some(now) => {
            let buckets = mem.u32(l.buckets).unwrap_or(0);
            let (added, removed): (Vec<u32>, Vec<u32>) = match last.as_ref() {
                Some(prev) => (
                    now.difference(prev).copied().collect(),
                    prev.difference(&now).copied().collect(),
                ),
                None => (now.iter().copied().collect(), Vec::new()),
            };
            out.push(format!(
                "UI store: {} movie name(s), {} bucket(s); {} new, {} gone since the last snapshot",
                now.len(),
                buckets,
                added.len(),
                removed.len()
            ));
            for (tag, list) in [("new", &added), ("gone", &removed)] {
                for row in list.chunks(8).take(125) {
                    out.push(format!(
                        "UI store {tag}: {}",
                        row.iter()
                            .map(|h| format!("{h:08X}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    ));
                }
            }
            *last = Some(now);
        }
    }

    // Scenes: the cell may hold the manager's pointer, or be the manager.
    let mgr = mem
        .u64(l.mgr)
        .filter(|p| plausible(*p))
        .map(|p| p as usize)
        .filter(|m| scenes(mem, *m).is_some())
        .unwrap_or(l.mgr);
    match scenes(mem, mgr) {
        None => out.push("UI scenes: the manager is not readable in either layout".into()),
        Some((shape, list)) => {
            out.push(format!(
                "UI scenes: {} scene(s), array {shape}, manager {}",
                list.len(),
                if mgr == l.mgr {
                    "is the cell"
                } else {
                    "behind the cell"
                }
            ));
            for (i, s) in list.iter().enumerate() {
                let head = mem.bytes(*s, 32).map(|b| hex(&b)).unwrap_or_default();
                let view = *s + 0x1328;
                let state = mem.u32(view + 208);
                let reference = mem.u64(view + 0xB0);
                let ext = mem
                    .bytes(view + 0xA0, 8)
                    .map(|b| {
                        (
                            f32::from_le_bytes(b[0..4].try_into().unwrap()),
                            f32::from_le_bytes(b[4..8].try_into().unwrap()),
                        )
                    })
                    .unwrap_or((f32::NAN, f32::NAN));
                out.push(format!(
                    "UI scene {i}: head [{head}] view state {} ref {} extent {:.0}x{:.0}",
                    state.map_or("?".into(), |v| v.to_string()),
                    reference.map_or("?".into(), |v| format!("{v:016X}")),
                    ext.0,
                    ext.1
                ));
            }
        }
    }

    // Components: pointers in the list whose +184 holds a pointer to a readable name.
    let mut seen = BTreeSet::new();
    let mut shown = 0;
    for i in 0..MAX_COMPONENTS {
        let Some(p) = mem.u64(l.drawlist + 8 * i) else {
            break;
        };
        if !plausible(p) || !seen.insert(p) {
            continue;
        }
        let Some(name) = mem.u64(p as usize + 184).and_then(|n| ascii_at(mem, n)) else {
            continue;
        };
        let state = mem
            .u8(p as usize + 200)
            .map_or("?".into(), |v| v.to_string());
        let view = mem.u64(p as usize + 192).map_or(0, |v| v);
        out.push(format!(
            "UI comp {p:#x}: name '{name}' state {state} view {view:#x}"
        ));
        shown += 1;
    }
    out.push(format!("UI components: {shown} with a readable name"));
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

    fn layout() -> UiLayout {
        UiLayout {
            entries: 0x1000,
            buckets: 0x1010,
            mgr: 0x1100,
            drawlist: 0x2000,
        }
    }

    /// A store with the given (hash, slot) entries padded to whole chunks.
    fn store(m: &mut Fake, entries: &[(u32, u32)]) {
        m.put(0x1000, &0x10000u64.to_le_bytes());
        m.put(0x1010, &7u32.to_le_bytes());
        let mut table = vec![0u8; CHUNK * ENTRY * 2];
        for (i, (h, s)) in entries.iter().enumerate() {
            table[i * ENTRY..i * ENTRY + 4].copy_from_slice(&h.to_le_bytes());
            table[i * ENTRY + 4..i * ENTRY + 8].copy_from_slice(&s.to_le_bytes());
        }
        m.put(0x10000, &table);
    }

    #[test]
    fn the_store_lists_used_entries_and_the_next_snapshot_shows_the_difference() {
        let mut m = Fake::default();
        store(
            &mut m,
            &[(0xAAAA0001, 3), (0xAAAA0002, NO_SLOT), (0xAAAA0003, 9)],
        );
        let mut last = None;
        let mut out = Vec::new();
        snapshot(&m, &layout(), &mut last, &mut out);
        assert!(
            out[0].contains("2 movie name(s), 7 bucket(s); 2 new, 0 gone"),
            "{out:?}"
        );
        assert!(out[1].contains("AAAA0001 AAAA0003"));
        let mut m = Fake::default();
        store(&mut m, &[(0xAAAA0001, 3), (0xAAAA0009, 4)]);
        let mut out = Vec::new();
        snapshot(&m, &layout(), &mut last, &mut out);
        assert!(
            out[0].contains("2 movie name(s), 7 bucket(s); 1 new, 1 gone"),
            "{out:?}"
        );
        assert!(out.iter().any(|l| l == "UI store new: AAAA0009"));
        assert!(out.iter().any(|l| l == "UI store gone: AAAA0003"));
    }

    #[test]
    fn an_unreadable_world_is_reported_and_nothing_panics() {
        let m = Fake::default();
        let mut out = Vec::new();
        snapshot(&m, &layout(), &mut None, &mut out);
        assert!(out.iter().any(|l| l.contains("name table is not readable")));
        assert!(out.iter().any(|l| l.contains("manager is not readable")));
        assert!(out.iter().any(|l| l.contains("0 with a readable name")));
    }

    fn scene_world(inline: bool, mgr_is_cell: bool) -> Fake {
        let mut m = Fake::default();
        let mgr = if mgr_is_cell { 0x1100 } else { 0x3000 };
        if !mgr_is_cell {
            m.put(0x1100, &(mgr as u64).to_le_bytes());
        }
        let mut obj = vec![0u8; 0x100];
        obj[0x1C..0x20].copy_from_slice(&2u32.to_le_bytes());
        if inline {
            obj[0x20..0x28].copy_from_slice(&0x5000u64.to_le_bytes());
            obj[0x28..0x30].copy_from_slice(&0x8000u64.to_le_bytes());
        } else {
            obj[0x20..0x28].copy_from_slice(&0x4000u64.to_le_bytes());
            let mut arr = Vec::new();
            arr.extend_from_slice(&0x5000u64.to_le_bytes());
            arr.extend_from_slice(&0x8000u64.to_le_bytes());
            m.put(0x4000, &arr);
        }
        m.put(mgr, &obj);
        for (n, at) in [(0u32, 0x5000usize), (1, 0x8000)] {
            let mut scene = vec![0u8; 0x1400];
            scene[0..4].copy_from_slice(&(0xB0B0_0000 + n).to_le_bytes());
            let view = 0x1328;
            scene[view + 208..view + 212].copy_from_slice(&2u32.to_le_bytes());
            scene[view + 0xA0..view + 0xA4].copy_from_slice(&1920f32.to_le_bytes());
            scene[view + 0xA4..view + 0xA8].copy_from_slice(&1080f32.to_le_bytes());
            m.put(at, &scene);
        }
        m
    }

    #[test]
    fn scenes_are_found_in_both_array_shapes_and_both_manager_places() {
        for (inline, cell) in [(true, true), (false, true), (true, false), (false, false)] {
            let m = scene_world(inline, cell);
            let mut out = Vec::new();
            snapshot(&m, &layout(), &mut None, &mut out);
            let line = out.iter().find(|l| l.starts_with("UI scenes:")).unwrap();
            assert!(line.contains("2 scene(s)"), "{line}");
            assert!(
                line.contains(if inline { "inline" } else { "pointer" }),
                "{line}"
            );
            assert!(
                line.contains(if cell {
                    "is the cell"
                } else {
                    "behind the cell"
                }),
                "{line}"
            );
            let s1 = out.iter().find(|l| l.starts_with("UI scene 1:")).unwrap();
            assert!(
                s1.contains("B1 00 B0 B0") || s1.contains("01 00 B0 B0"),
                "{s1}"
            );
            assert!(
                s1.contains("state 2") && s1.contains("extent 1920x1080"),
                "{s1}"
            );
        }
    }

    #[test]
    fn components_with_a_readable_movie_name_are_listed_once() {
        let mut m = Fake::default();
        let mut list = Vec::new();
        for p in [0x7000u64, 0x7000, 0x8000, 0x9, 0x9000] {
            list.extend_from_slice(&p.to_le_bytes());
        }
        m.put(0x2000, &list);
        for (at, name) in [(0x7000usize, "phone_main"), (0x8000, "hud")] {
            let mut comp = vec![0u8; 0x100];
            comp[184..192].copy_from_slice(&((0x20000 + at) as u64).to_le_bytes());
            comp[200] = 2;
            m.put(at, &comp);
            let mut s = name.as_bytes().to_vec();
            s.resize(64, 0);
            m.put(0x20000 + at, &s);
        }
        // 0x9000 has a name pointer that points at binary junk
        let mut junk = vec![0u8; 0x100];
        junk[184..192].copy_from_slice(&0x30000u64.to_le_bytes());
        m.put(0x9000, &junk);
        m.put(
            0x30000,
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
        );
        let mut out = Vec::new();
        snapshot(&m, &layout(), &mut None, &mut out);
        let comps: Vec<&String> = out.iter().filter(|l| l.starts_with("UI comp ")).collect();
        assert_eq!(comps.len(), 2, "{out:?}");
        assert!(comps[0].contains("'phone_main' state 2"));
        assert!(out.last().unwrap().contains("2 with a readable name"));
    }

    #[test]
    fn the_layout_needs_all_four_entries() {
        let mut map: std::collections::HashMap<String, usize> = UiLayout::NAMES
            .iter()
            .map(|n| ((*n).to_owned(), 0x10))
            .collect();
        let l = UiLayout::from_map(&map, 0x1000).unwrap();
        assert_eq!(l.mgr, 0x1010);
        map.remove("UI_MGR");
        assert_eq!(
            UiLayout::from_map(&map, 0).unwrap_err(),
            "[layout] UI_MGR is missing"
        );
    }
}
