//! A read-only copy of the game's vehicle-tracking objects around a registration.
//!
//! The script side keeps its saved vehicle data in a small object graph (a data object with list
//! wrappers and a vehicle manager). The engine's registry tables lead to it through handles that
//! are resolved in a per-thread table. One dump copies the registry tables, the handle table, the
//! objects reached from them and the engine's vehicle record list into a numbered file, and logs
//! what it could resolve. Nothing is written to the game.
//!
//! Every place and structure offset comes from the private settings file (`[layout]`, see
//! [`TrkLayout::NAMES`]); the code contains none.

use crate::scripts::Mem;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct TrkLayout {
    base: usize,
    o: HashMap<String, usize>,
}

impl TrkLayout {
    /// A layout holding only the optional entries of `map` (for tests of the query channel).
    #[cfg(test)]
    pub fn from_map_optional(map: &HashMap<String, usize>, base: usize) -> TrkLayout {
        TrkLayout {
            base,
            o: map.clone(),
        }
    }

    /// The image base the layout was built for.
    pub fn base(&self) -> usize {
        self.base
    }

    /// Whether the slow heap scan for the data objects is wanted (`TRK_SCAN` set and not 0).
    pub fn wants_scan(&self) -> bool {
        self.o.get("TRK_SCAN").is_some_and(|v| *v != 0)
    }

    /// Entries read from `[layout]`. Those marked rva are added to the image base.
    pub const NAMES: [&'static str; 40] = [
        "TRK_HEAP",        // rva: cell with the heap base pointer
        "TRK_OWNERS",      // rva: list of data objects {cap, count, ptr}, 12-byte entries
        "TRK_OWNERS_HOST", // rva: the same list in host mode
        "TRK_IMAGE_SIZE",  // size of the image: pointers into it are not objects
        "REG_BASE",        // rva: registry table of block 0
        "REG_STRIDE",      // size of one registry table
        "VEH_LIST",        // rva: the engine's vehicle record list
        "TLS_H",           // in the TLS block: pointer to the handle table
        "TLS_SLOTS",       // in the handle table: pointer to the slots
        "TLS_STRIDE",      // in the handle table: u32 slot stride
        "TLS_CAP",         // in the handle table: u32 slot capacity
        "TLS_GEN",         // in the handle table: u32 generation
        "TLS_SPAN",        // in the handle table: first byte of the span to copy
        "TLS_SPAN_LEN",    // length of that span
        "TB_CAP",          // in a registry table: Table B capacity (u32)
        "TB_COUNT",        // Table B count (u32)
        "TB_PTR",          // Table B pointer
        "TB_ENTRY",        // Table B entry size
        "TB_GETTER",       // in a Table B entry: u32 getter handle
        "TB_SETTER",       // in a Table B entry: u32 setter handle
        "TA_CAP",          // Table A capacity (u32)
        "TA_COUNT",        // Table A count (u32)
        "TA_PTR",          // Table A pointer
        "TD_CAP",          // Table D capacity (u32)
        "TD_COUNT",        // Table D count (u32)
        "TD_PTR",          // Table D pointer
        "OBJ_HEADER",      // size of an object header
        "DELEGATE_SELF",   // in a delegate object: pointer to the data object
        "DELEGATE_FUNC",   // in a delegate object: function handle
        "SELF_LISTS",      // in the data object: first list wrapper
        "SELF_LIST_STEP",  // distance between the list wrappers
        "SELF_MANAGER",    // in the data object: the vehicle manager
        "WRAP_ARRAY",      // in a list wrapper: pointer to the array object
        "WRAP_COUNT",      // in a list wrapper: i32 count
        "ARR_ELEM_SIZE",   // in an array object: u32 element size
        "ARR_DATA",        // in an array object: first element
        "OWNER_HANDLE",    // in an owner list entry: u32 handle
        "TRK_FN_A",        // code offsets of three of the data object's accessor functions
        "TRK_FN_B",
        "TRK_FN_C",
    ];

    pub fn from_map(map: &HashMap<String, usize>, base: usize) -> Result<TrkLayout, String> {
        let mut o = HashMap::new();
        for n in Self::NAMES {
            let v = map
                .get(n)
                .ok_or_else(|| format!("[layout] {n} is missing"))?;
            o.insert(n.to_owned(), *v);
        }
        for n in ["TRK_SCAN", "TRK_TLS_SITE"] {
            if let Some(v) = map.get(n) {
                o.insert(n.to_owned(), *v);
            }
        }
        // the query channel's own entries
        for (k, v) in map {
            if k.starts_with("QRY_") {
                o.insert(k.clone(), *v);
            }
        }
        Ok(TrkLayout { base, o })
    }

    /// An entry by name (None when the ini has no such line).
    pub fn opt(&self, n: &str) -> Option<usize> {
        self.o.get(n).copied()
    }

    fn g(&self, n: &str) -> usize {
        self.o.get(n).copied().unwrap_or(0)
    }

    fn rva(&self, n: &str) -> usize {
        self.base + self.g(n)
    }
}

const BLOCKS: [usize; 2] = [16, 36];
/// Words of a thread-local block looked through when the expected cell holds no table.
const BLOCK_WORDS: usize = 0x1500 / 8;
const MAX_TABLE: usize = 4096;
const MAX_OWNERS: usize = 256;
const GRAPH_DEPTH: usize = 3;
const GRAPH_BUDGET: usize = 400;
const OBJECT_BYTES: usize = 0x100;
const ARRAY_CAP: usize = 64 << 10;
const BLOCK_HEADER: usize = 0x58;

fn plausible(p: u64) -> bool {
    (0x1000..0x7FFF_FFFF_FFFF).contains(&p)
}

/// The numbered dump file: per region `u32 tag, u64 address, u32 length, bytes`.
#[derive(Default)]
struct Regions {
    bytes: Vec<u8>,
    count: usize,
}

impl Regions {
    fn put(&mut self, tag: u32, addr: usize, data: &[u8]) {
        self.bytes.extend_from_slice(&tag.to_le_bytes());
        self.bytes.extend_from_slice(&(addr as u64).to_le_bytes());
        self.bytes
            .extend_from_slice(&(data.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(data);
        self.count += 1;
    }

    fn copy(&mut self, mem: &dyn Mem, tag: u32, addr: usize, len: usize) -> Option<Vec<u8>> {
        let b = mem.bytes(addr, len)?;
        self.put(tag, addr, &b);
        Some(b)
    }
}

// Region tags.
const T_INFO: u32 = 1;
const T_TLS: u32 = 2;
const T_TABLE: u32 = 3;
const T_ENTRIES: u32 = 4;
const T_OBJECT: u32 = 5;
const T_ARRAY: u32 = 6;
const T_OWNER: u32 = 7;
const T_HOLDER: u32 = 8;
const T_RECORD: u32 = 9;
const T_GRAPH: u32 = 10;

fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

/// The handle table as read from the thread-local block.
struct Handles {
    slots: usize,
    stride: usize,
}

/// Finds the handle tables in the candidate thread-local blocks (one per thread that has one).
fn find_handles(
    mem: &dyn Mem,
    l: &TrkLayout,
    blocks: &[usize],
    anywhere: bool,
    out: &mut Vec<String>,
) -> Vec<(usize, Handles)> {
    let mut found: Vec<(usize, Handles)> = Vec::new();
    // the expected cell, or (fallback) every word of the block
    let cells: Vec<usize> = if anywhere {
        (0..BLOCK_WORDS).map(|k| k * 8).collect()
    } else {
        vec![l.g("TLS_H")]
    };
    for (&b, &cell) in blocks
        .iter()
        .flat_map(|b| cells.iter().map(move |c| (b, c)))
    {
        let Some(h) = mem.u64(b + cell).filter(|p| plausible(*p)) else {
            continue;
        };
        let h = h as usize;
        let slots = mem.u64(h + l.g("TLS_SLOTS")).filter(|p| plausible(*p));
        let stride = mem.u32(h + l.g("TLS_STRIDE")).map(|s| s as usize);
        let cap = mem.u32(h + l.g("TLS_CAP")).unwrap_or(0);
        if let (Some(slots), Some(stride)) = (slots, stride) {
            // a real table: a sane stride and capacity, and its slot array readable
            if (8..=64).contains(&stride)
                && (1..=0x100_0000).contains(&cap)
                && mem.bytes(slots as usize, stride).is_some()
                && !found.iter().any(|(x, _)| *x == h)
            {
                let slots = slots as usize;
                if anywhere {
                    out.push(format!(
                        "TRK table found by search: block {b:#x} +{cell:#x} -> {h:#x}, slots {slots:#x}, stride {stride}, cap {cap:#x}"
                    ));
                }
                found.push((h, Handles { slots, stride }));
            }
        }
    }
    found
}

/// The object a handle stands for, by the inverse of the handle creation (see the notes): the
/// slot index sits in bits 4..28, the slot holds the object pointer below a tag byte.
fn resolve(mem: &dyn Mem, h: &Handles, handle: u32) -> Option<usize> {
    if handle & 0x8000_0002 != 0x8000_0002 {
        return None;
    }
    let idx = ((handle >> 4) & 0x00FF_FFFF) as usize;
    let slot = mem.u64(h.slots + idx * h.stride)?;
    if slot >> 56 != 1 {
        return None;
    }
    let obj = slot & 0x00FF_FFFF_FFFF_FFFF;
    plausible(obj).then_some(obj as usize)
}

/// Copies an object and the heap objects it points at, breadth first, each once.
fn graph(
    mem: &dyn Mem,
    l: &TrkLayout,
    roots: &[usize],
    seen: &mut BTreeSet<usize>,
    out: &mut Regions,
) -> usize {
    let image = l.base..l.base + l.g("TRK_IMAGE_SIZE");
    let mut level: Vec<usize> = roots.to_vec();
    let mut taken = 0;
    for _ in 0..GRAPH_DEPTH {
        let mut next = Vec::new();
        for obj in level {
            if taken >= GRAPH_BUDGET || !seen.insert(obj) {
                continue;
            }
            let Some(bytes) = mem
                .bytes(obj, OBJECT_BYTES)
                .or_else(|| mem.bytes(obj, 0x40))
            else {
                continue;
            };
            out.put(T_GRAPH, obj, &bytes);
            taken += 1;
            for w in bytes.chunks_exact(8) {
                let p = u64::from_le_bytes(w.try_into().unwrap());
                if plausible(p) && !image.contains(&(p as usize)) && p % 8 == 0 {
                    next.push(p as usize);
                }
            }
        }
        level = next;
    }
    taken
}

/// Copies the list array behind a wrapper: header and `count` elements.
fn list(mem: &dyn Mem, l: &TrkLayout, wrapper: usize, out: &mut Regions) -> Option<(usize, usize)> {
    let arr = mem
        .u64(wrapper + l.g("WRAP_ARRAY"))
        .filter(|p| plausible(*p))? as usize;
    let count = mem.u32(wrapper + l.g("WRAP_COUNT"))? as usize;
    let elem = mem.u32(arr + l.g("ARR_ELEM_SIZE"))? as usize;
    if elem == 0 || elem > 4096 || count > 65536 {
        return None;
    }
    let len = (l.g("ARR_DATA") + count * elem).min(ARRAY_CAP);
    out.copy(mem, T_ARRAY, arr, len)?;
    Some((count, elem))
}

/// Looks through memory regions for delegate objects that carry one of the accessor function
/// offsets, a little per call so the game keeps running. It needs no handle table.
pub struct Scanner {
    regions: Vec<(usize, usize)>,
    region: usize,
    offset: usize,
    hits: HashMap<usize, Vec<u32>>,
    pub scanned: usize,
}

impl Scanner {
    pub fn new(regions: Vec<(usize, usize)>) -> Scanner {
        Scanner {
            regions,
            region: 0,
            offset: 0,
            hits: HashMap::new(),
            scanned: 0,
        }
    }

    /// Total size of the regions to look through.
    pub fn total(&self) -> usize {
        self.regions.iter().map(|r| r.1).sum()
    }

    /// Scans about `budget` bytes more; true when everything has been scanned.
    pub fn advance(&mut self, mem: &dyn Mem, l: &TrkLayout, budget: usize) -> bool {
        let targets = [
            l.g("TRK_FN_A") as u32,
            l.g("TRK_FN_B") as u32,
            l.g("TRK_FN_C") as u32,
        ];
        let (func_at, self_at) = (l.g("DELEGATE_FUNC"), l.g("DELEGATE_SELF"));
        const CHUNK: usize = 1 << 20;
        let mut left = budget;
        let started = std::time::Instant::now();
        while left > 0
            && self.region < self.regions.len()
            && started.elapsed() < std::time::Duration::from_millis(6)
        {
            let (start, len) = self.regions[self.region];
            if self.offset >= len {
                self.region += 1;
                self.offset = 0;
                continue;
            }
            let at = start + self.offset;
            let n = CHUNK.min(len - self.offset);
            if let Some(bytes) = mem.bytes(at, n) {
                for (i, w) in bytes.chunks_exact(8).enumerate() {
                    let low = u32::from_le_bytes(w[..4].try_into().unwrap()) & 0x1FFF_FFFF;
                    if !targets.contains(&low) {
                        continue;
                    }
                    // high half: program id (nonzero)
                    if u32::from_le_bytes(w[4..].try_into().unwrap()) == 0 {
                        continue;
                    }
                    let addr = at + i * 8;
                    if addr < func_at {
                        continue;
                    }
                    let obj = addr - func_at;
                    if let Some(me) = mem.u64(obj + self_at).filter(|p| plausible(*p)) {
                        self.hits.entry(me as usize).or_default().push(low);
                    }
                }
            }
            self.offset += n;
            self.scanned += n;
            left = left.saturating_sub(n);
        }
        self.region >= self.regions.len()
    }

    /// The data objects that carry at least two of the accessor functions, with how many.
    pub fn finish(self) -> Vec<(usize, usize)> {
        let mut found: Vec<(usize, usize)> = self
            .hits
            .into_iter()
            .filter_map(|(me, mut codes)| {
                codes.sort_unstable();
                codes.dedup();
                (codes.len() >= 2).then_some((me, codes.len()))
            })
            .collect();
        found.sort_unstable();
        found
    }
}

#[cfg(test)]
fn find_data_objects(
    mem: &dyn Mem,
    l: &TrkLayout,
    regions: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut s = Scanner::new(regions.to_vec());
    while !s.advance(mem, l, 1 << 20) {}
    s.finish()
}

/// One dump. `tls_blocks` are the candidates for the thread-local blocks; `found` the data
/// objects (address, accessor delegates) the heap scan found.
pub fn dump_into(
    mem: &dyn Mem,
    l: &TrkLayout,
    tls_blocks: &[usize],
    found: &[(usize, usize)],
    out: &mut Vec<String>,
) -> Vec<u8> {
    let mut file = Regions::default();
    let heap = mem.u64(l.rva("TRK_HEAP")).unwrap_or(0);
    file.put(
        T_INFO,
        l.base,
        &[&(l.base as u64).to_le_bytes()[..], &heap.to_le_bytes()].concat(),
    );
    out.push(format!("TRK image base {:#x}, heap base {heap:#x}", l.base));

    // the handle table
    // this thread's own block, whole, to read the layout offline
    if let Some(&b) = tls_blocks.first() {
        file.copy(mem, T_TLS, b, BLOCK_WORDS * 8);
    }
    // the first blocks are this thread's own array entries: what each holds at the table cells
    for (i, &b) in tls_blocks.iter().take(48).enumerate() {
        let cell = |off: usize| {
            mem.u64(b + off)
                .map_or("unreadable".to_owned(), |v| format!("{v:#x}"))
        };
        out.push(format!(
            "TRK own block {i}: {b:#x} +8={} table cell={} next cell={}",
            mem.u8(b + 8).map_or("-".to_owned(), |v| v.to_string()),
            cell(l.g("TLS_H")),
            cell(l.g("TLS_H") + 8)
        ));
    }
    // per block: the pointer-like words around the table cell, to see where the table really is
    for (i, &b) in tls_blocks.iter().take(200).enumerate() {
        let from = l.g("TLS_H").saturating_sub(0x80);
        let Some(bytes) = mem.bytes(b + from, 0x180) else {
            out.push(format!(
                "TRK block {i} {b:#x}: unreadable around the table cell"
            ));
            continue;
        };
        let words: Vec<String> = bytes
            .chunks_exact(8)
            .enumerate()
            .filter_map(|(k, w)| {
                let v = u64::from_le_bytes(w.try_into().unwrap());
                (plausible(v) && v > 0x1_0000).then(|| format!("{:+#x}={v:#x}", from + k * 8))
            })
            .take(8)
            .collect();
        if !words.is_empty() {
            out.push(format!("TRK block {i} {b:#x}: {}", words.join(" ")));
        }
    }
    let mut handles = find_handles(mem, l, tls_blocks, false, out);
    if handles.is_empty() {
        handles = find_handles(mem, l, tls_blocks, true, out);
    }
    out.push(format!(
        "TRK {} thread-local block candidate(s), {} handle table(s)",
        tls_blocks.len(),
        handles.len()
    ));
    if handles.is_empty() {
        // every candidate whose table pointer looks like a pointer: what is behind it, to find
        // the right place offline
        let mut shown = 0;
        for &b in tls_blocks {
            let Some(h) = mem.u64(b + l.g("TLS_H")).filter(|p| plausible(*p)) else {
                continue;
            };
            if shown >= 24 {
                break;
            }
            shown += 1;
            let h = h as usize;
            out.push(format!(
                "TRK candidate block {b:#x}: table pointer {h:#x}, slots cell {}, stride cell {}",
                mem.u64(h + l.g("TLS_SLOTS"))
                    .map_or("unreadable".to_owned(), |v| format!("{v:#x}")),
                mem.u32(h + l.g("TLS_STRIDE"))
                    .map_or("unreadable".to_owned(), |v| format!("{v}")),
            ));
            file.copy(mem, T_TLS, b + l.g("TLS_H") - 0x10, 0x20);
            file.copy(
                mem,
                T_TLS,
                h + l.g("TLS_SPAN") - 0x20,
                l.g("TLS_SPAN_LEN") + 0x100,
            );
        }
        out.push(format!(
            "TRK {shown} candidate(s) with a pointer at the table cell"
        ));
    }
    for (h, hd) in &handles {
        out.push(format!(
            "TRK handle table {h:#x}: slots {:#x} stride {}",
            hd.slots, hd.stride
        ));
        file.copy(mem, T_TLS, *h + l.g("TLS_SPAN"), l.g("TLS_SPAN_LEN"));
        file.copy(mem, T_TLS, *h + l.g("TLS_GEN"), 4);
        file.copy(mem, T_TLS, hd.slots, hd.stride * 16);
    }
    let resolve_h = |handle: u32| handles.iter().find_map(|(_, hd)| resolve(mem, hd, handle));

    let mut selves: Vec<usize> = Vec::new();
    for block in BLOCKS {
        let t = l.rva("REG_BASE") + l.g("REG_STRIDE") * block;
        let Some(head) = file.copy(mem, T_TABLE, t, BLOCK_HEADER) else {
            out.push(format!("TRK block {block}: registry table not readable"));
            continue;
        };
        // Table B: the entries with their handles
        let (cap, ptr) = (
            u32_at(&head, l.g("TB_CAP")) as usize,
            u64_at(&head, l.g("TB_PTR")),
        );
        let live = u32_at(&head, l.g("TB_COUNT"));
        out.push(format!(
            "TRK block {block}: table B capacity {cap}, count {live}"
        ));
        if cap > 0 && cap <= MAX_TABLE && plausible(ptr) {
            let es = l.g("TB_ENTRY");
            if let Some(all) = file.copy(mem, T_ENTRIES, ptr as usize, cap * es) {
                for e in all.chunks_exact(es).filter(|e| u64_at(e, 0) != 0) {
                    let key = u64_at(e, 0);
                    let (g, s) = (u32_at(e, l.g("TB_GETTER")), u32_at(e, l.g("TB_SETTER")));
                    let mut line =
                        format!("TRK block {block} key {key:016X}: getter {g:08X} setter {s:08X}");
                    for (name, h) in [("getter", g), ("setter", s)] {
                        match resolve_h(h) {
                            None => line.push_str(&format!(" | {name} unresolved")),
                            Some(obj) => {
                                if let Some(b) = file.copy(mem, T_OBJECT, obj, 0x40) {
                                    let me = u64_at(&b, l.g("DELEGATE_SELF"));
                                    let func = u64_at(&b, l.g("DELEGATE_FUNC"));
                                    line.push_str(&format!(
                                        " | {name} object {obj:#x} self {me:#x} func {:#x} program {}",
                                        func as u32 & 0x1FFF_FFFF,
                                        func >> 32
                                    ));
                                    if plausible(me) && !selves.contains(&(me as usize)) {
                                        selves.push(me as usize);
                                    }
                                }
                            }
                        }
                    }
                    out.push(line);
                }
            }
        }
        // Tables A and D
        for (name, cap_o, count_o, ptr_o, es) in [
            ("A", "TA_CAP", "TA_COUNT", "TA_PTR", 16),
            ("D", "TD_CAP", "TD_COUNT", "TD_PTR", 16),
        ] {
            let cap = u32_at(&head, l.g(cap_o)) as usize;
            let ptr = u64_at(&head, l.g(ptr_o));
            let count = u32_at(&head, l.g(count_o));
            out.push(format!(
                "TRK block {block}: table {name} capacity {cap}, count {count}"
            ));
            if cap == 0 || cap > MAX_TABLE || !plausible(ptr) {
                continue;
            }
            let Some(all) = file.copy(mem, T_ENTRIES, ptr as usize, cap * es) else {
                continue;
            };
            if name == "A" {
                for e in all.chunks_exact(es).filter(|e| u64_at(e, 0) != 0) {
                    let holder = u64_at(e, 8);
                    if !plausible(holder) {
                        continue;
                    }
                    let Some(hb) = file.copy(mem, T_HOLDER, holder as usize, 0x20) else {
                        continue;
                    };
                    let (n, first) = (u16::from_le_bytes([hb[8], hb[9]]) as usize, u64_at(&hb, 16));
                    out.push(format!(
                        "TRK block {block} holder for key {:016X}: {n} element(s) at {first:#x}",
                        u64_at(e, 0)
                    ));
                    if plausible(first) && n > 0 {
                        let from = first as usize - 16;
                        let len = (n * 64 + 16).min(ARRAY_CAP);
                        if file.copy(mem, T_HOLDER, from, len).is_none() {
                            file.copy(mem, T_HOLDER, first as usize, (n * 32).min(ARRAY_CAP));
                        }
                    }
                }
            }
        }
    }

    // the data objects found by their accessor delegates, without any handle
    for &(me, matches) in found {
        out.push(format!(
            "TRK data object {me:#x} found by {matches} accessor delegate(s)"
        ));
        if !selves.contains(&me) {
            selves.push(me);
        }
    }

    // owner lists (a list of data objects, each by a handle)
    for name in ["TRK_OWNERS", "TRK_OWNERS_HOST"] {
        let at = l.rva(name);
        let Some(hd) = mem.bytes(at, 16) else {
            continue;
        };
        let (count, ptr) = (u32_at(&hd, 4) as usize, u64_at(&hd, 8));
        out.push(format!("TRK {name}: {count} entr(ies)"));
        if count == 0 || count > MAX_OWNERS || !plausible(ptr) {
            continue;
        }
        if let Some(all) = file.copy(mem, T_OWNER, ptr as usize, count * 12) {
            for (i, e) in all.chunks_exact(12).enumerate() {
                let h = u32_at(e, l.g("OWNER_HANDLE"));
                let obj = resolve_h(h);
                out.push(format!(
                    "TRK {name} {i}: mode {} thread {} handle {h:08X} -> {}",
                    u32_at(e, 0),
                    u32_at(e, 4),
                    obj.map_or("unresolved".to_owned(), |o| format!("{o:#x}"))
                ));
                if let Some(o) = obj {
                    file.copy(mem, T_OBJECT, o, 0x40);
                    if !selves.contains(&o) {
                        selves.push(o);
                    }
                }
            }
        }
    }

    // the data objects: their lists and the object graph (manager and what hangs off it)
    let mut seen = BTreeSet::new();
    for me in &selves {
        let Some(b) = mem.bytes(*me, OBJECT_BYTES) else {
            out.push(format!("TRK data object {me:#x} not readable"));
            continue;
        };
        let mut line = format!("TRK data object {me:#x}:");
        for i in 0..5 {
            let w = u64_at(&b, l.g("SELF_LISTS") + i * l.g("SELF_LIST_STEP"));
            match plausible(w)
                .then(|| list(mem, l, w as usize, &mut file))
                .flatten()
            {
                Some((n, e)) => line.push_str(&format!(" list{i}: {n}x{e}B;")),
                None => line.push_str(&format!(" list{i}: unreadable;")),
            }
        }
        let manager = u64_at(&b, l.g("SELF_MANAGER"));
        line.push_str(&format!(" manager {manager:#x}"));
        out.push(line);
        let mut roots = vec![*me];
        if plausible(manager) {
            roots.push(manager as usize);
        }
        let n = graph(mem, l, &roots, &mut seen, &mut file);
        out.push(format!(
            "TRK object graph from {me:#x}: {n} object(s) copied"
        ));
    }

    // the engine's own vehicle record list
    let veh = crate::vehicles::VehLayout {
        list: l.rva("VEH_LIST"),
        reg_base: 0,
        reg_stride: 0,
    };
    match crate::vehicles::records(mem, &veh) {
        None => out.push("TRK vehicle record list not readable".into()),
        Some((count, recs)) => {
            out.push(format!(
                "TRK vehicle records: count {count}, {} read",
                recs.len()
            ));
            for (p, r) in &recs {
                file.put(T_RECORD, *p, r);
            }
        }
    }
    out.push(format!("TRK {} region(s) copied", file.count));
    file.bytes
}

/// Writes `estates-trk-NN.bin`.
pub fn dump(
    mem: &dyn Mem,
    l: &TrkLayout,
    tls_blocks: &[usize],
    found: &[(usize, usize)],
    dir: &Path,
    out: &mut Vec<String>,
) {
    let bytes = dump_into(mem, l, tls_blocks, found, out);
    let mut n = 1;
    while dir.join(format!("estates-trk-{n:02}.bin")).exists() {
        n += 1;
    }
    let name = format!("estates-trk-{n:02}.bin");
    match std::fs::write(dir.join(&name), &bytes) {
        Ok(()) => out.push(format!("TRK written to {name}: {} bytes", bytes.len())),
        Err(e) => out.push(format!("TRK not written: {e}")),
    }
}

/// The index of the title's static block in the thread-local storage arrays: the loader replaced
/// each load of the array with a call to a small routine that adds `index * 8`. The private ini
/// names one such site (`TRK_TLS_SITE`, an rva); the index is read from that routine.
pub fn title_tls_index(mem: &dyn Mem, l: &TrkLayout, out: &mut Vec<String>) -> Option<usize> {
    let site = l.rva("TRK_TLS_SITE");
    if l.g("TRK_TLS_SITE") == 0 {
        return None;
    }
    let b = mem.bytes(site, 9)?;
    if b[0] != 0xE8 {
        out.push(format!(
            "TRK TLS site not patched (starts with {:02X}): index 0",
            b[0]
        ));
        return Some(0);
    }
    let rel = i32::from_le_bytes(b[1..5].try_into().unwrap()) as i64;
    let thunk = (site as i64 + 5 + rel) as usize;
    let t = mem.bytes(thunk, 32)?;
    let found = (0..t.len().saturating_sub(6)).find_map(|i| {
        (t[i] == 0x8D && t[i + 1] & 0xC0 == 0x80)
            .then(|| u32::from_le_bytes(t[i + 2..i + 6].try_into().unwrap()) as usize / 8)
    });
    out.push(format!(
        "TRK TLS routine at {thunk:#x}: index {}",
        found.map_or("not found".to_owned(), |v| v.to_string())
    ));
    found
}

/// The candidates for the thread-local blocks: the title's entry only if its `index` is known.
pub fn candidate_blocks(mem: &dyn Mem, l: &TrkLayout, out: &mut Vec<String>) -> Vec<usize> {
    tls_blocks(title_tls_index(mem, l, out))
}

/// The thread-local storage array pointer of every thread of this process, with its thread id
/// (this thread first), found through the thread environment blocks.
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn thread_arrays() -> Vec<(u32, usize)> {
    #[repr(C)]
    struct ThreadEntry {
        size: u32,
        usage: u32,
        tid: u32,
        owner: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Thread32First(snapshot: isize, entry: *mut ThreadEntry) -> i32;
        fn Thread32Next(snapshot: isize, entry: *mut ThreadEntry) -> i32;
        fn OpenThread(access: u32, inherit: i32, tid: u32) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn GetCurrentProcessId() -> u32;
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationThread(
            handle: isize,
            class: u32,
            info: *mut core::ffi::c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }
    const SNAP_THREAD: u32 = 4;
    const QUERY_INFORMATION: u32 = 0x40;
    let mut arrays: Vec<(u32, usize)> = Vec::new();
    // this thread first
    let own: usize;
    // SAFETY: reads the thread-local storage pointer from the thread environment block.
    unsafe {
        core::arch::asm!("mov {}, gs:[0x58]", out(reg) own, options(nostack, readonly, preserves_flags));
    }
    if own != 0 {
        arrays.push((crate::win::thread_id(), own));
    }
    // SAFETY: plain Win32 calls with checked results; every handle is closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(SNAP_THREAD, 0);
        if snap != -1 && snap != 0 {
            let pid = GetCurrentProcessId();
            let mut e = ThreadEntry {
                size: std::mem::size_of::<ThreadEntry>() as u32,
                usage: 0,
                tid: 0,
                owner: 0,
                base_priority: 0,
                delta_priority: 0,
                flags: 0,
            };
            let mut ok = Thread32First(snap, &mut e);
            while ok != 0 {
                if e.owner == pid {
                    let th = OpenThread(QUERY_INFORMATION, 0, e.tid);
                    if th != 0 {
                        let mut info = [0usize; 6];
                        let mut ret = 0u32;
                        let status = NtQueryInformationThread(
                            th,
                            0,
                            info.as_mut_ptr().cast(),
                            std::mem::size_of_val(&info) as u32,
                            &mut ret,
                        );
                        if status >= 0 && info[1] != 0 {
                            if let Some(b) = crate::win::read_bytes(info[1] + 0x58, 8) {
                                let array = u64::from_le_bytes(b[..8].try_into().unwrap()) as usize;
                                if array != 0 && !arrays.iter().any(|(_, a)| *a == array) {
                                    arrays.push((e.tid, array));
                                }
                            }
                        }
                        CloseHandle(th);
                    }
                }
                ok = Thread32Next(snap, &mut e);
            }
            CloseHandle(snap);
        }
    }
    arrays
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn thread_arrays() -> Vec<(u32, usize)> {
    Vec::new()
}

/// The candidates for the thread-local blocks: the entry at `index` of every thread's array, or
/// (without an index) every entry of every array.
pub fn tls_blocks(index: Option<usize>) -> Vec<usize> {
    let mut blocks: Vec<usize> = Vec::new();
    let mut take = |p: usize| {
        if p != 0 && !blocks.contains(&p) {
            blocks.push(p);
        }
    };
    for (_, array) in thread_arrays() {
        if let Some(i) = index {
            if let Some(b) = crate::win::read_bytes(array + 8 * i, 8) {
                take(u64::from_le_bytes(b[..8].try_into().unwrap()) as usize);
            }
            continue;
        }
        for chunk in 0..32 {
            let Some(b) = crate::win::read_bytes(array + 512 * chunk, 512) else {
                break;
            };
            for w in b.chunks_exact(8) {
                take(u64::from_le_bytes(w.try_into().unwrap()) as usize);
            }
        }
    }
    blocks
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
        fn put64(&mut self, addr: usize, v: u64) {
            self.put(addr, &v.to_le_bytes());
        }
        fn zero(&mut self, addr: usize, len: usize) {
            self.put(addr, &vec![0u8; len]);
        }
    }

    impl Mem for Fake {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            // later regions win, like writes over earlier ones
            self.regions.iter().rev().find_map(|(b, d)| {
                (addr >= *b && addr + len <= *b + d.len())
                    .then(|| d[addr - b..addr - b + len].to_vec())
            })
        }
    }

    const BASE: usize = 0x1_0000_0000;

    fn layout() -> TrkLayout {
        TrkLayout::from_map(&layout_map(), BASE).unwrap()
    }

    fn layout_map() -> HashMap<String, usize> {
        let mut m = HashMap::new();
        for (n, v) in [
            ("TRK_HEAP", 0x100usize),
            ("TRK_OWNERS", 0x200),
            ("TRK_OWNERS_HOST", 0x220),
            ("TRK_IMAGE_SIZE", 0x10000),
            ("REG_BASE", 0x1000),
            ("REG_STRIDE", 0x100),
            ("VEH_LIST", 0x300),
            ("TLS_H", 0x10),
            ("TLS_SLOTS", 0x20),
            ("TLS_STRIDE", 0x40),
            ("TLS_CAP", 0x30),
            ("TLS_GEN", 0x50),
            ("TLS_SPAN", 0x10),
            ("TLS_SPAN_LEN", 0x40),
            ("TB_CAP", 24),
            ("TB_COUNT", 28),
            ("TB_PTR", 32),
            ("TB_ENTRY", 40),
            ("TB_GETTER", 28),
            ("TB_SETTER", 32),
            ("TA_CAP", 8),
            ("TA_COUNT", 12),
            ("TA_PTR", 16),
            ("TD_CAP", 72),
            ("TD_COUNT", 76),
            ("TD_PTR", 80),
            ("OBJ_HEADER", 8),
            ("DELEGATE_SELF", 8),
            ("DELEGATE_FUNC", 16),
            ("SELF_LISTS", 8),
            ("SELF_LIST_STEP", 8),
            ("SELF_MANAGER", 0x38),
            ("WRAP_ARRAY", 8),
            ("WRAP_COUNT", 16),
            ("ARR_ELEM_SIZE", 16),
            ("ARR_DATA", 40),
            ("OWNER_HANDLE", 8),
            ("TRK_FN_A", 500_000),
            ("TRK_FN_B", 500_048),
            ("TRK_FN_C", 500_175),
        ] {
            m.insert(n.to_owned(), v);
        }
        m
    }

    /// A world with one live Table B entry whose handles resolve to delegates that share a data
    /// object with a list of two 32-byte elements and a manager object.
    fn world() -> Fake {
        let mut m = Fake::default();
        m.put64(BASE + 0x100, 0x7000_0000); // heap base
                                            // thread-local block 0x9000 -> handle table 0x9100 with slots at 0x9200, stride 0x40
        m.put64(0x9000 + 0x10, 0x9100);
        let mut ht = vec![0u8; 0x80];
        ht[0x20..0x28].copy_from_slice(&0x9200u64.to_le_bytes());
        ht[0x40..0x44].copy_from_slice(&0x40u32.to_le_bytes());
        ht[0x30..0x34].copy_from_slice(&0x1000u32.to_le_bytes());
        m.put(0x9100, &ht);
        // slots: handle index 1 -> delegate at 0xA000, index 2 -> delegate at 0xA100
        let mut slots = vec![0u8; 0x200];
        slots[0x40..0x48].copy_from_slice(&((1u64 << 56) | 0xA000).to_le_bytes());
        slots[0x80..0x88].copy_from_slice(&((1u64 << 56) | 0xA100).to_le_bytes());
        m.put(0x9200, &slots);
        // registry block 16: table B with one entry at index 3
        let t = BASE + 0x1000 + 0x100 * 16;
        let mut head = vec![0u8; BLOCK_HEADER];
        head[24..28].copy_from_slice(&4u32.to_le_bytes());
        head[28..32].copy_from_slice(&1u32.to_le_bytes());
        head[32..40].copy_from_slice(&0xB000u64.to_le_bytes());
        m.put(t, &head);
        let mut b = vec![0u8; 4 * 40];
        b[3 * 40..3 * 40 + 8].copy_from_slice(&0x12B9_992C_56BB_F79Eu64.to_le_bytes());
        // handle: tag bits 0x80000002, slot index 1 -> (1 << 4)
        b[3 * 40 + 28..3 * 40 + 32].copy_from_slice(&(0x8000_0002u32 | (1 << 4)).to_le_bytes());
        b[3 * 40 + 32..3 * 40 + 36].copy_from_slice(&(0x8000_0002u32 | (2 << 4)).to_le_bytes());
        m.put(0xB000, &b);
        // delegates: self at +8, function handle at +16
        for (at, func) in [(0xA000usize, 500_000u64), (0xA100, 500_048)] {
            let mut d = vec![0u8; 0x40];
            d[8..16].copy_from_slice(&0xC000u64.to_le_bytes());
            d[16..24].copy_from_slice(&((7u64 << 32) | func).to_le_bytes());
            m.put(at, &d);
        }
        // the data object at 0xC000: list wrapper 0 at 0xC200, manager at 0xC400
        let mut obj = vec![0u8; OBJECT_BYTES];
        obj[8..16].copy_from_slice(&0xC200u64.to_le_bytes());
        obj[0x38..0x40].copy_from_slice(&0xC400u64.to_le_bytes());
        m.put(0xC000, &obj);
        let mut w = vec![0u8; 0x40];
        w[8..16].copy_from_slice(&0xC300u64.to_le_bytes());
        w[16..20].copy_from_slice(&2u32.to_le_bytes());
        m.put(0xC200, &w);
        let mut arr = vec![0u8; 40 + 64];
        arr[16..20].copy_from_slice(&32u32.to_le_bytes());
        arr[40 + 12..40 + 16].copy_from_slice(&0xABCDu32.to_le_bytes());
        m.put(0xC300, &arr);
        let mut man = vec![0u8; OBJECT_BYTES];
        man[0x10..0x18].copy_from_slice(&0xC500u64.to_le_bytes());
        m.put(0xC400, &man);
        m.zero(0xC500, OBJECT_BYTES);
        // vehicle record list with no records
        m.put(BASE + 0x300, &[0u8; 16]);
        m
    }

    #[test]
    fn the_chain_from_the_registry_to_the_list_elements_is_followed_and_copied() {
        let m = world();
        let mut out = Vec::new();
        let bytes = dump_into(&m, &layout(), &[0x9000], &[], &mut out);
        let text = out.join("\n");
        assert!(text.contains("TRK handle table 0x9100"), "{text}");
        assert!(
            text.contains("1 thread-local block candidate(s), 1 handle table(s)"),
            "{text}"
        );
        assert!(text.contains("table B capacity 4, count 1"), "{text}");
        assert!(
            text.contains("key 12B9992C56BBF79E: getter 80000012"),
            "{text}"
        );
        assert!(
            text.contains("getter object 0xa000 self 0xc000 func 0x7a120 program 7"),
            "{text}"
        );
        assert!(text.contains("setter object 0xa100 self 0xc000"), "{text}");
        assert!(
            text.contains("TRK data object 0xc000: list0: 2x32B;"),
            "{text}"
        );
        assert!(text.contains("manager 0xc400"), "{text}");
        assert!(text.contains("TRK object graph from 0xc000"), "{text}");
        // the element value 0xABCD is in the copied array region
        assert!(bytes.windows(4).any(|w| w == 0xABCDu32.to_le_bytes()));
    }

    #[test]
    fn handles_with_wrong_tag_bits_or_empty_slots_do_not_resolve() {
        let m = world();
        let h = Handles {
            slots: 0x9200,
            stride: 0x40,
        };
        assert_eq!(resolve(&m, &h, 0x8000_0012), Some(0xA000));
        assert_eq!(resolve(&m, &h, 0x0000_0012), None);
        assert_eq!(resolve(&m, &h, 0x8000_0032), None);
    }

    #[test]
    fn without_a_thread_block_the_rest_is_still_dumped() {
        let m = world();
        let mut out = Vec::new();
        dump_into(&m, &layout(), &[], &[], &mut out);
        let text = out.join("\n");
        assert!(text.contains("0 handle table(s)"), "{text}");
        assert!(text.contains("getter unresolved"), "{text}");
        assert!(text.contains("TRK vehicle records: count 0"), "{text}");
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_thread_local_blocks_of_this_process_are_found() {
        // the test process has thread-local storage in at least this thread
        std::thread_local! { static X: std::cell::Cell<u32> = const { std::cell::Cell::new(7) }; }
        X.with(|x| x.set(8));
        assert!(!tls_blocks(None).is_empty());
    }

    #[test]
    fn data_objects_are_found_by_their_accessor_delegates_without_handles() {
        let mut m = Fake::default();
        // a region of 0x400 bytes at 0x20000 with delegates for functions A and B that share
        // the data object 0xC000, one for function A alone that points to 0xD000, and a decoy
        let mut region = vec![0u8; 0x400];
        let mut put = |at: usize, me: u64, func: u64| {
            region[at + 8..at + 16].copy_from_slice(&me.to_le_bytes());
            region[at + 16..at + 24].copy_from_slice(&func.to_le_bytes());
        };
        put(0x000, 0xC000, (0x0C0F_FEE1 << 32) | 500_000);
        put(0x080, 0xC000, (7 << 32) | 0x6000_0000 | 500_048);
        put(0x100, 0xD000, (7 << 32) | 500_000);
        put(0x180, 0xE000, 0x1234_5678_9ABC_DEF0);
        m.put(0x20000, &region);
        let found = find_data_objects(&m, &layout(), &[(0x20000, 0x400)]);
        assert_eq!(found, vec![(0xC000, 2)]);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_private_regions_of_this_process_are_listed() {
        let x = Box::new([7u8; 4096]);
        let at = x.as_ptr() as usize;
        let regions = crate::win::private_regions();
        assert!(regions.iter().any(|(s, l)| at >= *s && at < s + l));
    }

    #[test]
    fn the_tls_index_is_read_from_the_routine_the_loader_put_in() {
        let mut m = Fake::default();
        // site at BASE+0x500: call to a routine at BASE+0x800 that does lea rax,[rax+0x1A8]
        let site = BASE + 0x500;
        let rel = (BASE + 0x800) as i64 - (site as i64 + 5);
        let mut call = vec![0xE8];
        call.extend((rel as i32).to_le_bytes());
        call.extend([0x0F, 0x1F, 0x40, 0x00]);
        m.put(site, &call);
        let mut code = vec![
            0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0, 0x48, 0x8D, 0x80,
        ];
        code.extend(0x1A8u32.to_le_bytes());
        code.push(0xC3);
        code.resize(32, 0xCC);
        m.put(BASE + 0x800, &code);
        let mut map = layout_map();
        map.insert("TRK_TLS_SITE".into(), 0x500);
        let l = TrkLayout::from_map(&map, BASE).unwrap();
        let mut out = Vec::new();
        assert_eq!(title_tls_index(&m, &l, &mut out), Some(0x35));
        // an unpatched load means index 0
        m.put(site, &[0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0]);
        assert_eq!(title_tls_index(&m, &l, &mut out), Some(0));
    }

    #[test]
    fn the_layout_names_every_missing_entry() {
        let m: HashMap<String, usize> = HashMap::new();
        assert_eq!(
            TrkLayout::from_map(&m, 0).unwrap_err(),
            "[layout] TRK_HEAP is missing"
        );
    }
}
