//! The game's interior pool, read only: every used record with its name key, position, box and
//! readiness. The places come from the same `[layout]` entries the query channel's `interiors`
//! command uses (`QRY_INT_*`); nothing about the game is stored here.
//!
//! The pool can hold several thousand records, so it is read in blocks and the result is kept
//! for a moment ([`PoolCache`]); callers ask the cache, not the game.

use std::collections::HashMap;

use crate::scripts::Mem;

/// The `[layout]` entries the reader needs (`QRY_INT_HDR` is image-relative).
pub const NAMES: [&str; 11] = [
    "QRY_INT_HDR",
    "QRY_INT_RECORDS",
    "QRY_INT_STRIDE",
    "QRY_INT_CAP",
    "QRY_INT_FLAGS",
    "QRY_INT_NAME",
    "QRY_INT_POS",
    "QRY_INT_BOUNDS",
    "QRY_INT_STATE",
    "QRY_INT_USED",
    "QRY_INT_COUNT",
];

/// Records read in one block.
const BLOCK: usize = 64;
/// The most slots ever walked (a corrupt capacity must not loop for long).
const MAX_CAP: u32 = 0x10_0000;

#[derive(Clone, Debug, PartialEq)]
pub struct PoolLayout {
    /// Absolute address of the cell that holds the pool header.
    pub hdr_cell: usize,
    pub records: usize,
    pub stride: usize,
    pub cap: usize,
    pub flags: usize,
    pub name: usize,
    pub pos: usize,
    /// Minimum corner; the maximum corner follows 16 bytes later.
    pub bounds: usize,
    pub state: usize,
    pub used: u32,
    /// A state byte above this means the interior is loaded (`QRY_INT_READY`, optional: without
    /// it no record counts as loaded).
    pub ready_above: Option<u8>,
}

impl PoolLayout {
    /// From the `[layout]` map; the error names every missing entry.
    pub fn from_map(map: &HashMap<String, usize>, base: usize) -> Result<PoolLayout, String> {
        let missing: Vec<&str> = NAMES
            .iter()
            .copied()
            .filter(|n| !map.contains_key(*n))
            .collect();
        if !missing.is_empty() {
            return Err(format!("[layout] {} missing", missing.join(", ")));
        }
        let g = |n: &str| map[n];
        Ok(PoolLayout {
            hdr_cell: base + g("QRY_INT_HDR"),
            records: g("QRY_INT_RECORDS"),
            stride: g("QRY_INT_STRIDE"),
            cap: g("QRY_INT_CAP"),
            flags: g("QRY_INT_FLAGS"),
            name: g("QRY_INT_NAME"),
            pos: g("QRY_INT_POS"),
            bounds: g("QRY_INT_BOUNDS"),
            state: g("QRY_INT_STATE"),
            used: g("QRY_INT_USED") as u32,
            ready_above: map.get("QRY_INT_READY").and_then(|v| u8::try_from(*v).ok()),
        })
    }
}

/// One used, named interior record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub slot: u32,
    /// The pool handle the game's interior commands take: slot << 8 | generation.
    pub handle: u32,
    pub name: u64,
    pub pos: [f32; 3],
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub state: u8,
    /// Loaded, by the layout's `QRY_INT_READY`.
    pub loaded: bool,
}

impl Record {
    pub fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }

    pub fn ready(&self) -> bool {
        self.loaded
    }
}

/// Parses a catalog interior key (16 hex digits, as the query channel prints it).
pub fn parse_key(text: &str) -> Option<u64> {
    let t = text.trim().trim_start_matches("0x");
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    u64::from_str_radix(t, 16).ok().filter(|k| *k != 0)
}

fn f32s(b: &[u8], at: usize) -> Option<[f32; 3]> {
    let get = |i: usize| -> Option<f32> {
        let s = b.get(at + 4 * i..at + 4 * i + 4)?;
        let v = f32::from_le_bytes(s.try_into().ok()?);
        (v.is_finite() && v.abs() < 1.0e6).then_some(v)
    };
    Some([get(0)?, get(1)?, get(2)?])
}

/// Reads every used, named record. Records whose numbers are not finite are left out.
pub fn read_all(mem: &dyn Mem, l: &PoolLayout) -> Result<Vec<Record>, String> {
    let hdr = mem
        .u64(l.hdr_cell)
        .filter(|h| *h > 0xFFF && *h != u64::MAX)
        .ok_or("the interior pool header is not set yet")? as usize;
    let (Some(recs), Some(stride), Some(cap), Some(flags)) = (
        mem.u64(hdr + l.records),
        mem.u32(hdr + l.stride),
        mem.u32(hdr + l.cap),
        mem.u64(hdr + l.flags),
    ) else {
        return Err("the interior pool header is not readable".into());
    };
    let (recs, stride, flags) = (recs as usize, stride as usize, flags as usize);
    let need = [l.name + 8, l.pos + 12, l.bounds + 28, l.state + 1]
        .into_iter()
        .max()
        .unwrap_or(0);
    if recs < 0x1000 || flags < 0x1000 || stride == 0 || stride > 0x1000 || need > stride {
        return Err("the interior pool values look wrong".into());
    }
    if cap > MAX_CAP {
        return Err(format!("the interior pool capacity {cap} looks wrong"));
    }
    let cap = cap as usize;
    let words = mem
        .bytes(flags, cap * 4)
        .ok_or("the interior pool flags are not readable")?;
    let mut out = Vec::new();
    let mut first = 0;
    while first < cap {
        let n = BLOCK.min(cap - first);
        let block = mem.bytes(recs + first * stride, n * stride);
        for i in first..first + n {
            let word = u32::from_le_bytes(words[i * 4..i * 4 + 4].try_into().unwrap());
            if word & l.used != l.used {
                continue;
            }
            let rec = match &block {
                Some(b) => b[(i - first) * stride..(i - first + 1) * stride].to_vec(),
                None => match mem.bytes(recs + i * stride, stride) {
                    Some(b) => b,
                    None => continue,
                },
            };
            let name = u64::from_le_bytes(rec[l.name..l.name + 8].try_into().unwrap());
            if name == 0 {
                continue;
            }
            let (Some(pos), Some(min), Some(max)) = (
                f32s(&rec, l.pos),
                f32s(&rec, l.bounds),
                f32s(&rec, l.bounds + 16),
            ) else {
                continue;
            };
            out.push(Record {
                slot: i as u32,
                handle: ((i as u32) << 8) | ((word >> 24) & 0x7F),
                name,
                pos,
                min,
                max,
                state: rec[l.state],
                loaded: l.ready_above.is_some_and(|r| rec[l.state] > r),
            });
        }
        first += n;
    }
    Ok(out)
}

/// The records, read again when older than [`PoolCache::MAX_AGE_MS`].
#[derive(Default)]
pub struct PoolCache {
    read_at: Option<u64>,
    records: Vec<Record>,
    last_error: Option<String>,
}

impl PoolCache {
    pub const MAX_AGE_MS: u64 = 2_000;

    /// The records as of at most two seconds ago; `out` gets a line when reading starts or stops
    /// failing.
    pub fn get(
        &mut self,
        mem: &dyn Mem,
        l: &PoolLayout,
        now: u64,
        out: &mut Vec<String>,
    ) -> &[Record] {
        let stale = self
            .read_at
            .is_none_or(|t| now.saturating_sub(t) >= Self::MAX_AGE_MS);
        if stale {
            self.read_at = Some(now);
            match read_all(mem, l) {
                Ok(r) => {
                    if self.last_error.take().is_some() {
                        out.push(format!(
                            "ESTATES interior pool readable again ({} records)",
                            r.len()
                        ));
                    }
                    self.records = r;
                }
                Err(e) => {
                    if self.last_error.as_deref() != Some(e.as_str()) {
                        out.push(format!("ESTATES interior pool: {e}"));
                        self.last_error = Some(e);
                    }
                    self.records.clear();
                }
            }
        }
        &self.records
    }

    /// Forgets the records, so the next question reads them fresh.
    #[cfg(test)]
    pub fn invalidate(&mut self) {
        self.read_at = None;
    }
}

/// The records with this name key.
pub fn named(records: &[Record], key: u64) -> impl Iterator<Item = &Record> {
    records.iter().filter(move |r| r.name == key)
}

/// The record with this key nearest to `near` (any of them when `near` is unknown).
pub fn nearest(records: &[Record], key: u64, near: Option<[f32; 3]>) -> Option<Record> {
    let d = |r: &Record| {
        near.map_or(0.0, |p| {
            (0..3).map(|i| (r.pos[i] - p[i]).powi(2)).sum::<f32>()
        })
    };
    named(records, key)
        .min_by(|a, b| d(a).total_cmp(&d(b)))
        .copied()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    pub struct FakeMem(pub BTreeMap<usize, u8>);

    impl FakeMem {
        pub fn put(&mut self, at: usize, b: &[u8]) {
            for (i, x) in b.iter().enumerate() {
                self.0.insert(at + i, *x);
            }
        }
        pub fn f3(&mut self, at: usize, v: [f32; 3]) {
            for (i, x) in v.iter().enumerate() {
                self.put(at + 4 * i, &x.to_le_bytes());
            }
        }
    }

    impl Mem for FakeMem {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            (addr..addr + len)
                .map(|a| self.0.get(&a).copied())
                .collect()
        }
    }

    pub const BASE: usize = 0x1_4000_0000;
    const HDR: usize = 0x2000_0000;
    const RECS: usize = 0x3000_0000;
    const FLAGS: usize = 0x3800_0000;
    /// Made-up offsets: the real ones live only in the private settings file.
    const STRIDE: usize = 0x60;

    pub fn layout_map() -> HashMap<String, usize> {
        [
            ("QRY_INT_HDR", 0x100usize),
            ("QRY_INT_RECORDS", 0x20),
            ("QRY_INT_STRIDE", 0x28),
            ("QRY_INT_CAP", 0x2C),
            ("QRY_INT_COUNT", 0x30),
            ("QRY_INT_FLAGS", 0x18),
            ("QRY_INT_NAME", 0x50),
            ("QRY_INT_POS", 0x04),
            ("QRY_INT_BOUNDS", 0x14),
            ("QRY_INT_STATE", 0x3A),
            ("QRY_INT_USED", 0xFFFF),
            ("QRY_INT_READY", 2),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    pub fn layout() -> PoolLayout {
        PoolLayout::from_map(&layout_map(), BASE).unwrap()
    }

    /// A pool of `cap` slots; `recs` are (slot, generation, key, position, min, max, state).
    pub type FakeRec = (usize, u32, u64, [f32; 3], [f32; 3], [f32; 3], u8);

    pub fn world(cap: u32, recs: &[FakeRec]) -> FakeMem {
        let mut m = FakeMem::default();
        m.put(BASE + 0x100, &(HDR as u64).to_le_bytes());
        m.put(HDR + 0x20, &(RECS as u64).to_le_bytes());
        m.put(HDR + 0x28, &(STRIDE as u32).to_le_bytes());
        m.put(HDR + 0x2C, &cap.to_le_bytes());
        m.put(HDR + 0x18, &(FLAGS as u64).to_le_bytes());
        for i in 0..cap as usize {
            m.put(FLAGS + 4 * i, &0x0100_0002u32.to_le_bytes()); // free
            m.put(RECS + i * STRIDE, &vec![0u8; STRIDE]);
        }
        for (slot, gen, key, pos, min, max, state) in recs {
            let r = RECS + slot * STRIDE;
            m.put(FLAGS + 4 * slot, &(0x00FF_FFFF | (gen << 24)).to_le_bytes());
            m.put(r + 0x50, &key.to_le_bytes());
            m.f3(r + 0x04, *pos);
            m.f3(r + 0x14, *min);
            m.f3(r + 0x24, *max);
            m.put(r + 0x3A, &[*state]);
        }
        m
    }

    pub fn house(slot: usize, key: u64, at: [f32; 3]) -> FakeRec {
        (
            slot,
            3,
            key,
            at,
            [at[0] - 5.0, at[1] - 5.0, at[2] - 2.0],
            [at[0] + 5.0, at[1] + 5.0, at[2] + 3.0],
            4,
        )
    }

    #[test]
    fn used_named_records_are_read_with_handle_box_and_state() {
        let m = world(
            200,
            &[
                house(3, 0xAA, [10.0, 20.0, 5.0]),
                house(150, 0xBB, [-100.0, 0.0, 1.0]),
                (7, 1, 0, [0.0; 3], [0.0; 3], [1.0; 3], 4), // unnamed
            ],
        );
        let r = read_all(&m, &layout()).unwrap();
        assert_eq!(
            r.len(),
            2,
            "free and unnamed slots are skipped, across blocks"
        );
        assert_eq!((r[0].slot, r[0].handle, r[0].name), (3, (3 << 8) | 3, 0xAA));
        assert!(r[0].contains([12.0, 18.0, 6.0]) && !r[0].contains([16.0, 20.0, 5.0]));
        assert!(r[0].ready());
        let mut no_ready = layout();
        no_ready.ready_above = None;
        assert!(
            !read_all(&m, &no_ready).unwrap()[0].ready(),
            "unknown is not loaded"
        );
        assert_eq!(r[1].slot, 150);
    }

    #[test]
    fn a_missing_or_strange_pool_is_an_error_not_a_crash() {
        let l = layout();
        assert!(read_all(&FakeMem::default(), &l).is_err(), "no header");
        let mut m = world(4, &[]);
        m.put(HDR + 0x2C, &u32::MAX.to_le_bytes());
        assert!(read_all(&m, &l).unwrap_err().contains("capacity"));
        let mut m = world(4, &[]);
        m.put(HDR + 0x28, &0u32.to_le_bytes());
        assert!(read_all(&m, &l).is_err(), "stride 0");
        let mut map = layout_map();
        map.remove("QRY_INT_POS");
        assert!(PoolLayout::from_map(&map, BASE)
            .unwrap_err()
            .contains("QRY_INT_POS"));
    }

    #[test]
    fn keys_parse_strictly_and_the_nearest_record_of_a_key_wins() {
        assert_eq!(parse_key("00000000000000aa"), Some(0xAA));
        assert_eq!(parse_key("0xAB"), Some(0xAB));
        for bad in ["", "villa", "0", "12345678901234567", "-1"] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
        let recs = [
            house(1, 0xAA, [0.0, 0.0, 0.0]).into_record(),
            house(2, 0xAA, [100.0, 0.0, 0.0]).into_record(),
        ];
        assert_eq!(
            nearest(&recs, 0xAA, Some([90.0, 0.0, 0.0])).unwrap().slot,
            2
        );
        assert_eq!(nearest(&recs, 0xAA, None).unwrap().slot, 1);
        assert!(nearest(&recs, 0xBB, None).is_none());
    }

    trait IntoRecord {
        fn into_record(self) -> Record;
    }
    impl IntoRecord for FakeRec {
        fn into_record(self) -> Record {
            Record {
                slot: self.0 as u32,
                handle: (self.0 as u32) << 8 | self.1,
                name: self.2,
                pos: self.3,
                min: self.4,
                max: self.5,
                state: self.6,
                loaded: self.6 > 2,
            }
        }
    }

    #[test]
    fn the_cache_reads_again_only_when_old_and_reports_changes_once() {
        let l = layout();
        let mut cache = PoolCache::default();
        let mut out = Vec::new();
        let empty = FakeMem::default();
        assert!(cache.get(&empty, &l, 0, &mut out).is_empty());
        assert!(cache.get(&empty, &l, 5_000, &mut out).is_empty());
        assert_eq!(out.len(), 1, "the same error is told once");
        let m = world(8, &[house(1, 0xAA, [0.0; 3])]);
        assert!(
            cache.get(&m, &l, 5_100, &mut out).is_empty(),
            "still cached"
        );
        assert_eq!(cache.get(&m, &l, 7_000, &mut out).len(), 1);
        assert!(out.last().unwrap().contains("readable again"));
        cache.invalidate();
        assert_eq!(cache.get(&empty, &l, 7_001, &mut out).len(), 0);
    }
}
