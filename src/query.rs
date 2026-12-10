//! A read-only question channel into the running game, for supervised sessions.
//!
//! The owner starts the game once; commands are appended to `estates-cmd.txt` next to the
//! probe log and the answers come back as log lines starting with `Q<line number>`. This
//! replaces one probe build per question. Nothing here writes to the game: it reads memory,
//! looks at thread-local arrays and searches memory regions for a value, a little each frame so
//! the game keeps running. Numbers are hexadecimal.
//!
//! Commands:
//! - `help`
//! - `read ADDR LEN`: hex dump (at most 0x2000 bytes)
//! - `rva RVA LEN`: the same at image base + RVA
//! - `q64 ADDR N`: N qwords (at most 0x200), each marked as image offset / readable pointer
//! - `region ADDR`: what the system says about the memory at ADDR
//! - `threads [IDX]`: thread ids with their TLS array and, with IDX, the entry at IDX
//! - `tlsat IDX OFF [N]`: per thread, N qwords of its block at IDX from OFF, nonzero ones only
//! - `find64 VALUE [img|map]`, `find32 VALUE [img|map]`, `findb HEXBYTES [ALIGN] [img|map]`:
//!   search the heap (or image / mapped memory) for a value; first 64 hits
//! - `chain ADDR OFF...`: follow pointers, printing every step; `cstr ADDR`, `wstr ADDR`: a string
//! - `finds TEXT`: search the heap for the text as ASCII and as UTF-16
//! - `scripts`: the running script threads; `programs`: the main program's imports (hash, object,
//!   statics); `class HASH ID`: a class record of a program; `self ADDR`: the vehicle-tracking
//!   object at ADDR with its lists; `findself HASH ID`: look for the object of that class
//! - `ui`, `veh`, `trk`, `snap`, `dirs`, `prg`: the dumps of NumPad 6, 7, 9, 2, 3, 8
//! - `interiors [FROM [COUNT]]`: used slots of the interior pool (name key, position, state, bounds)
//! - `tp X Y Z`: move the player there (decimal metres; keeps the world loaded, waits for ground,
//!   gives up after 10 s without moving); the first `tp` remembers where the player was
//! - `tpback`: the same way back to that spot
//! - `note TEXT`: a marker line
//! - `lt ...`: the live-test probes of [`crate::livetest`] (`lt help` lists them)

use crate::scripts::{Layout, Mem};
use crate::tracking::TrkLayout;
use std::collections::VecDeque;
use std::path::PathBuf;

const MAX_READ: usize = 0x2000;
const MAX_QWORDS: usize = 0x200;
const MAX_HITS: usize = 64;
/// Bytes of memory a search looks through per call, and the time it may take.
const SCAN_BYTES: usize = 16 << 20;
const SCAN_MILLIS: u64 = 6;
const CHUNK: usize = 1 << 20;
const POLL_FRAMES: u32 = 10;
const MAX_FILE: u64 = 1 << 20;

/// A running memory search.
/// What to do with the hits when a search is done.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Nothing,
    /// The hits are objects of the tracking class: dump each.
    SelfDump,
}

pub(crate) struct Search {
    then: Then,
    n: usize,
    pattern: Vec<u8>,
    align: usize,
    regions: Vec<(usize, usize)>,
    region: usize,
    offset: usize,
    hits: Vec<usize>,
    scanned: usize,
}

impl Search {
    /// A search for `pattern` over `regions`.
    pub(crate) fn new(pattern: Vec<u8>, align: usize, regions: Vec<(usize, usize)>) -> Search {
        Search {
            then: Then::Nothing,
            n: 0,
            pattern,
            align: align.max(1),
            regions,
            region: 0,
            offset: 0,
            hits: Vec::new(),
            scanned: 0,
        }
    }

    /// The addresses found so far.
    pub(crate) fn hits(&self) -> &[usize] {
        &self.hits
    }

    /// Looks through a little more memory; true when done (all scanned or enough hits).
    pub(crate) fn advance(&mut self, mem: &dyn Mem) -> bool {
        let started = std::time::Instant::now();
        let mut left = SCAN_BYTES;
        while left > 0
            && self.region < self.regions.len()
            && self.hits.len() < MAX_HITS
            && started.elapsed() < std::time::Duration::from_millis(SCAN_MILLIS)
        {
            let (start, len) = self.regions[self.region];
            if self.offset >= len {
                self.region += 1;
                self.offset = 0;
                continue;
            }
            let at = start + self.offset;
            let step = CHUNK.min(len - self.offset);
            // a little past the chunk so a pattern across the border is not missed
            let want = (step + self.pattern.len() - 1).min(len - self.offset);
            if let Some(bytes) = mem.bytes(at, want) {
                let plen = self.pattern.len();
                let mut i = 0;
                while i < step && i + plen <= bytes.len() {
                    if bytes[i] == self.pattern[0] && bytes[i..i + plen] == self.pattern[..] {
                        self.hits.push(at + i);
                        if self.hits.len() >= MAX_HITS {
                            break;
                        }
                    }
                    i += self.align;
                }
            }
            self.offset += step;
            self.scanned += step;
            left = left.saturating_sub(step);
        }
        self.region >= self.regions.len() || self.hits.len() >= MAX_HITS
    }
}

pub struct Query {
    path: PathBuf,
    /// Lines of the command file already taken (None before the first look).
    seen: Option<usize>,
    last_len: u64,
    frames: u32,
    pending: VecDeque<(usize, String)>,
    search: Option<Search>,
    announced: bool,
    /// Dumps asked for by name (`ui`, `veh`, `trk` ...); the owner of the query runs them.
    pub requests: Vec<String>,
    /// Teleports asked for: `Some(position)` to go there, `None` to go back to the first spot.
    pub teleports: Vec<Option<[f32; 3]>>,
    #[cfg(test)]
    pub regions: Option<Vec<(usize, usize)>>,
}

fn num(s: &str) -> Option<usize> {
    usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() || s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn dump(mem: &dyn Mem, addr: usize, len: usize, n: usize, out: &mut Vec<String>) {
    let len = len.min(MAX_READ);
    match mem.bytes(addr, len) {
        None => out.push(format!("Q{n} {addr:#x}: {len:#x} bytes are not readable")),
        Some(b) => {
            for (i, row) in b.chunks(16).enumerate() {
                let hex: Vec<String> = row.iter().map(|x| format!("{x:02x}")).collect();
                let asc: String = row
                    .iter()
                    .map(|&c| {
                        if (0x20..0x7F).contains(&c) {
                            c as char
                        } else {
                            '.'
                        }
                    })
                    .collect();
                out.push(format!(
                    "Q{n} {:#x}: {:<47} {asc}",
                    addr + i * 16,
                    hex.join(" ")
                ));
            }
        }
    }
}

pub(crate) fn qry(t: Option<&TrkLayout>, name: &str) -> Option<usize> {
    t.and_then(|t| t.opt(name))
}

pub(crate) fn missing(t: Option<&TrkLayout>, names: &[&str]) -> Result<(), String> {
    let gone: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| qry(t, n).is_none())
        .collect();
    if gone.is_empty() {
        Ok(())
    } else {
        Err(format!("[layout] entries missing: {}", gone.join(", ")))
    }
}

struct ProgramRef {
    hash: u32,
    ptr: usize,
    statics: usize,
}

/// The main script thread's program and every program it imports, with the address of the
/// statics each has in the main thread's data block.
fn programs(mem: &dyn Mem, sl: &Layout, t: Option<&TrkLayout>) -> Result<Vec<ProgramRef>, String> {
    missing(
        t,
        &[
            "QRY_PRG_IMPORT_COUNT",
            "QRY_PRG_IMPORT_TABLE",
            "QRY_IMPORT_STRIDE",
            "QRY_IMPORT_HASH",
            "QRY_IMPORT_STATICS",
        ],
    )?;
    let g = |n: &str| qry(t, n).unwrap_or(0);
    let main = crate::scripts::threads(mem, sl)?
        .into_iter()
        .max_by_key(|th| th.len)
        .ok_or("no script thread has a data block")?;
    let mut out = vec![ProgramRef {
        hash: main.program,
        ptr: main.program_ptr,
        statics: main.base,
    }];
    let count = mem
        .u32(main.program_ptr + g("QRY_PRG_IMPORT_COUNT"))
        .ok_or("the import count is not readable")? as usize;
    let table = mem
        .u64(main.program_ptr + g("QRY_PRG_IMPORT_TABLE"))
        .ok_or("the import table is not readable")? as usize;
    for i in 0..count.min(256) {
        let e = table + i * g("QRY_IMPORT_STRIDE");
        let (Some(ptr), Some(hash), Some(off)) = (
            mem.u64(e),
            mem.u32(e + g("QRY_IMPORT_HASH")),
            mem.u32(e + g("QRY_IMPORT_STATICS")),
        ) else {
            continue;
        };
        if ptr as usize != main.program_ptr {
            out.push(ProgramRef {
                hash,
                ptr: ptr as usize,
                statics: main.base + off as usize,
            });
        }
    }
    Ok(out)
}

/// The class record `id` of the program with this hash.
pub(crate) fn class_record(
    mem: &dyn Mem,
    sl: &Layout,
    t: Option<&TrkLayout>,
    hash: u32,
    id: usize,
) -> Result<usize, String> {
    missing(t, &["QRY_PRG_RECORDS", "QRY_REC_STRIDE"])?;
    let p = programs(mem, sl, t)?
        .into_iter()
        .find(|p| p.hash == hash)
        .ok_or_else(|| format!("no program {hash:08X} among the imports"))?;
    let records = mem
        .u64(p.ptr + qry(t, "QRY_PRG_RECORDS").unwrap_or(0))
        .ok_or("the records pointer is not readable")? as usize;
    Ok(records + id * qry(t, "QRY_REC_STRIDE").unwrap_or(0))
}

const INT_NAMES: [&str; 12] = [
    "QRY_INT_HDR",
    "QRY_INT_RECORDS",
    "QRY_INT_STRIDE",
    "QRY_INT_CAP",
    "QRY_INT_COUNT",
    "QRY_INT_FLAGS",
    "QRY_INT_NAME",
    "QRY_INT_POS",
    "QRY_INT_BOUNDS",
    "QRY_INT_STATE",
    "QRY_INT_ENTSETS",
    "QRY_INT_USED",
];
/// The most interior lines one command prints.
const INT_MAX_LINES: usize = 4096;

/// Lists the interiors of the game's pool, read only: every used slot with a name key, from
/// slot `from` on. The pool header is found through a cell of the image.
fn interiors(
    mem: &dyn Mem,
    base: usize,
    t: Option<&TrkLayout>,
    from: usize,
    count: Option<usize>,
    n: usize,
    out: &mut Vec<String>,
) {
    if let Err(e) = missing(t, &INT_NAMES) {
        out.push(format!("Q{n} {e}"));
        return;
    }
    let g = |name: &str| qry(t, name).unwrap_or(0);
    let Some(hdr) = mem.u64(base + g("QRY_INT_HDR")).filter(|h| *h > 0xFFF) else {
        out.push(format!("Q{n} the interior pool header is not set yet"));
        return;
    };
    let hdr = hdr as usize;
    let (Some(recs), Some(stride), Some(cap), Some(live), Some(flags)) = (
        mem.u64(hdr + g("QRY_INT_RECORDS")),
        mem.u32(hdr + g("QRY_INT_STRIDE")),
        mem.u32(hdr + g("QRY_INT_CAP")),
        mem.u32(hdr + g("QRY_INT_COUNT")),
        mem.u64(hdr + g("QRY_INT_FLAGS")),
    ) else {
        out.push(format!("Q{n} the pool header at {hdr:#x} is not readable"));
        return;
    };
    let (recs, flags) = (recs as usize, flags as usize);
    out.push(format!(
        "Q{n} interior pool: header {hdr:#x} records {recs:#x} stride {stride:#x} capacity {cap} live {live}"
    ));
    if recs < 0x1000 || flags < 0x1000 || stride == 0 || stride > 0x1000 || cap > 0x100000 {
        out.push(format!("Q{n} the pool values look wrong; nothing listed"));
        return;
    }
    let used = g("QRY_INT_USED") as u32;
    let f32_at = |a: usize| mem.u32(a).map(f32::from_bits);
    let mut lines = 0usize;
    let mut skipped_free = 0usize;
    let mut skipped_unnamed = 0usize;
    let end = count.map_or(cap as usize, |c| (from + c).min(cap as usize));
    for i in from..end {
        let Some(word) = mem.u32(flags + i * 4) else {
            out.push(format!(
                "Q{n} slot {i}: the flags are not readable, stopped"
            ));
            break;
        };
        if word & used != used {
            skipped_free += 1;
            continue;
        }
        let rec = recs + i * stride as usize;
        let name = mem.u64(rec + g("QRY_INT_NAME")).unwrap_or(0);
        if name == 0 {
            skipped_unnamed += 1;
            continue;
        }
        let p = rec + g("QRY_INT_POS");
        let b = rec + g("QRY_INT_BOUNDS");
        let fl = |a: usize| f32_at(a).map_or("?".to_owned(), |v| format!("{v:.1}"));
        out.push(format!(
            "Q{n} int {i} handle {:#x} name {name:016x} state {} pos {} {} {} bounds {} {} {} .. {} {} {} sets {}",
            (i << 8) | ((word >> 24) & 0x7F) as usize,
            mem.u8(rec + g("QRY_INT_STATE")).unwrap_or(0),
            fl(p),
            fl(p + 4),
            fl(p + 8),
            fl(b),
            fl(b + 4),
            fl(b + 8),
            fl(b + 16),
            fl(b + 20),
            fl(b + 24),
            mem.u32(rec + g("QRY_INT_ENTSETS")).unwrap_or(0),
        ));
        lines += 1;
        if lines >= INT_MAX_LINES {
            out.push(format!(
                "Q{n} stopped after {lines} lines; continue with `interiors {}`",
                i + 1
            ));
            break;
        }
    }
    out.push(format!(
        "Q{n} interiors done: {lines} listed, {skipped_free} free slots, {skipped_unnamed} without a name"
    ));
}

/// The tracking object at `obj` and its lists, as raw words (read only).
fn self_dump(mem: &dyn Mem, t: Option<&TrkLayout>, obj: usize, n: usize, out: &mut Vec<String>) {
    if let Err(e) = missing(
        t,
        &[
            "SELF_LISTS",
            "SELF_LIST_STEP",
            "SELF_MANAGER",
            "WRAP_ARRAY",
            "WRAP_COUNT",
            "ARR_ELEM_SIZE",
            "ARR_DATA",
            "QRY_ARR_LEN",
        ],
    ) {
        out.push(format!("Q{n} {e}"));
        return;
    }
    let g = |name: &str| qry(t, name).unwrap_or(0);
    out.push(format!("Q{n} object {obj:#x}:"));
    dump(mem, obj, 0x48, n, out);
    out.push(format!(
        "Q{n} manager {}",
        mem.u64(obj + g("SELF_MANAGER"))
            .map_or("unreadable".to_owned(), |m| format!("{m:#x}"))
    ));
    for i in 0..5 {
        let at = obj + g("SELF_LISTS") + i * g("SELF_LIST_STEP");
        let Some(w) = mem.u64(at).filter(|w| *w > 0xFFF) else {
            out.push(format!("Q{n} list {i}: no wrapper at {at:#x}"));
            continue;
        };
        let w = w as usize;
        let count = mem.u32(w + g("WRAP_COUNT")).unwrap_or(0) as usize;
        let Some(arr) = mem.u64(w + g("WRAP_ARRAY")).filter(|a| *a > 0xFFF) else {
            out.push(format!(
                "Q{n} list {i}: wrapper {w:#x} count {count}, no array"
            ));
            continue;
        };
        let arr = arr as usize;
        let len = mem.u32(arr + g("QRY_ARR_LEN")).unwrap_or(0);
        let esz = mem.u32(arr + g("ARR_ELEM_SIZE")).unwrap_or(0) as usize;
        out.push(format!(
            "Q{n} list {i}: wrapper {w:#x} count {count}, array {arr:#x} length {len} element size {esz}"
        ));
        if esz == 0 || esz > 256 {
            continue;
        }
        for k in 0..count.min(24) {
            let at = arr + g("ARR_DATA") + k * esz;
            match mem.bytes(at, esz) {
                Some(b) => {
                    let hex: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
                    out.push(format!("Q{n} list {i} [{k}] {at:#x}: {}", hex.join(" ")));
                }
                None => {
                    out.push(format!("Q{n} list {i} [{k}] {at:#x}: unreadable"));
                    break;
                }
            }
        }
    }
}

impl Query {
    pub fn new(path: PathBuf) -> Query {
        Query {
            path,
            seen: None,
            last_len: 0,
            frames: 0,
            pending: VecDeque::new(),
            search: None,
            announced: false,
            requests: Vec::new(),
            teleports: Vec::new(),
            #[cfg(test)]
            regions: None,
        }
    }

    /// Called every frame: takes new command lines and runs them (one search at a time).
    pub fn step(
        &mut self,
        mem: &dyn Mem,
        base: usize,
        sl: &Layout,
        t: Option<&TrkLayout>,
        out: &mut Vec<String>,
    ) {
        if !self.announced {
            self.announced = true;
            out.push(format!(
                "Q ready: append commands to {} (`help` lists them); answers are logged as Q<line>",
                self.path
                    .file_name()
                    .map_or("".into(), |n| n.to_string_lossy())
            ));
        }
        if let Some(s) = &mut self.search {
            if s.advance(mem) {
                let s = self.search.take().unwrap();
                out.push(format!(
                    "Q{} {} hit(s) in {} MiB{}",
                    s.n,
                    s.hits.len(),
                    s.scanned >> 20,
                    if s.hits.len() >= MAX_HITS {
                        " (stopped at the limit)"
                    } else {
                        ""
                    }
                ));
                for h in &s.hits {
                    out.push(format!("Q{} hit at {h:#x}", s.n));
                    if s.then == Then::SelfDump {
                        self_dump(mem, t, *h, s.n, out);
                    }
                }
            }
        }
        self.frames += 1;
        if self.frames >= POLL_FRAMES {
            self.frames = 0;
            self.poll();
        }
        while self.search.is_none() {
            let Some((n, line)) = self.pending.pop_front() else {
                break;
            };
            self.run(mem, base, sl, t, n, &line, out);
        }
    }

    /// Takes the lines appended to the command file since the last look. Lines already there at
    /// the first look belong to an earlier session and are ignored.
    fn poll(&mut self) {
        let len = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        if len == self.last_len && self.seen.is_some() {
            return;
        }
        self.last_len = len;
        let text = if len > 0 && len <= MAX_FILE {
            std::fs::read_to_string(&self.path).unwrap_or_default()
        } else {
            String::new()
        };
        let lines: Vec<&str> = text.lines().collect();
        let seen = *self
            .seen
            .get_or_insert(if len > 0 { lines.len() } else { 0 });
        for (i, l) in lines.iter().enumerate().skip(seen) {
            if !l.trim().is_empty() {
                self.pending.push_back((i + 1, (*l).to_owned()));
            }
        }
        self.seen = Some(lines.len().max(seen));
    }

    fn start_search(
        &mut self,
        n: usize,
        pattern: Vec<u8>,
        align: usize,
        scope: &str,
        then: Then,
        out: &mut Vec<String>,
    ) {
        if self.search.is_some() {
            return;
        }
        #[cfg(test)]
        let test_regions = self.regions.clone();
        #[cfg(not(test))]
        let test_regions: Option<Vec<(usize, usize)>> = None;
        let regions = test_regions.unwrap_or_else(|| match scope {
            "img" => crate::win::regions(0x100_0000),
            "map" => crate::win::regions(0x4_0000),
            _ => crate::win::regions(0x2_0000),
        });
        let total: usize = regions.iter().map(|r| r.1).sum();
        out.push(format!(
            "Q{n} searching {} MiB ({}) for {} bytes, aligned {align}",
            total >> 20,
            if scope.is_empty() { "heap" } else { scope },
            pattern.len()
        ));
        self.search = Some(Search {
            then,
            n,
            pattern,
            align: align.max(1),
            regions,
            region: 0,
            offset: 0,
            hits: Vec::new(),
            scanned: 0,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        mem: &dyn Mem,
        base: usize,
        sl: &Layout,
        t: Option<&TrkLayout>,
        n: usize,
        line: &str,
        out: &mut Vec<String>,
    ) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let cmd = words.first().copied().unwrap_or("");
        let arg = |i: usize| words.get(i).copied().and_then(num);
        let bad = |out: &mut Vec<String>| out.push(format!("Q{n} bad arguments: {line}"));
        match cmd {
            "help" => {
                for l in [
                    "read ADDR LEN | rva RVA LEN | q64 ADDR N | region ADDR | threads [IDX]",
                    "tlsat IDX OFF [N] | find64 V [img|map] | find32 V [img|map]",
                    "findb HEXBYTES [ALIGN] [img|map] | trk | note TEXT   (numbers in hex)",
                    "lt help: the live-test probes (their numbers are decimal)",
                ] {
                    out.push(format!("Q{n} {l}"));
                }
            }
            "read" | "rva" => match (arg(1), arg(2)) {
                (Some(a), Some(len)) => {
                    let addr = if cmd == "rva" { base + a } else { a };
                    dump(mem, addr, len, n, out);
                }
                _ => bad(out),
            },
            "q64" => match (arg(1), arg(2)) {
                (Some(a), Some(count)) => {
                    for k in 0..count.min(MAX_QWORDS) {
                        let at = a + 8 * k;
                        let Some(v) = mem.u64(at) else {
                            out.push(format!("Q{n} {at:#x}: unreadable"));
                            continue;
                        };
                        let v = v as usize;
                        let note = if v >= base && v < base + 0x1000_0000 {
                            format!("image+{:#x}", v - base)
                        } else if let Some(t) = mem.u64(v).filter(|_| v > 0x10000) {
                            format!("-> {t:#x}")
                        } else {
                            String::new()
                        };
                        out.push(format!("Q{n} {at:#x}: {v:#018x} {note}"));
                    }
                }
                _ => bad(out),
            },
            "region" => match arg(1) {
                Some(a) => match crate::win::region_info(a) {
                    Some((b, s, state, prot, kind)) => out.push(format!(
                        "Q{n} {a:#x}: region {b:#x} size {s:#x} state {state:#x} protect {prot:#x} type {kind:#x}"
                    )),
                    None => out.push(format!("Q{n} {a:#x}: no information")),
                },
                None => bad(out),
            },
            "threads" => {
                let idx = arg(1);
                for (tid, array) in crate::tracking::thread_arrays() {
                    let entry = idx.and_then(|i| mem.u64(array + 8 * i));
                    out.push(format!(
                        "Q{n} thread {tid} array {array:#x}{}",
                        entry.map_or(String::new(), |e| format!(" [{:#x}] = {e:#x}", idx.unwrap()))
                    ));
                }
            }
            "tlsat" => match (arg(1), arg(2)) {
                (Some(idx), Some(off)) => {
                    let count = arg(3).unwrap_or(1).min(0x40);
                    for (tid, array) in crate::tracking::thread_arrays() {
                        let Some(block) = mem.u64(array + 8 * idx).filter(|b| *b != 0) else {
                            continue;
                        };
                        let vals: Vec<String> = (0..count)
                            .filter_map(|k| {
                                mem.u64(block as usize + off + 8 * k)
                                    .filter(|v| *v != 0)
                                    .map(|v| format!("+{:#x}={v:#x}", off + 8 * k))
                            })
                            .collect();
                        if !vals.is_empty() {
                            out.push(format!("Q{n} thread {tid} block {block:#x}: {}", vals.join(" ")));
                        }
                    }
                    out.push(format!("Q{n} tlsat done"));
                }
                _ => bad(out),
            },
            "find64" | "find32" | "findb" => {
                let scope = words
                    .iter()
                    .skip(2)
                    .find(|w| matches!(**w, "img" | "map"))
                    .copied()
                    .unwrap_or("");
                let (pattern, align) = match cmd {
                    "find64" => (arg(1).map(|v| (v as u64).to_le_bytes().to_vec()), 8),
                    "find32" => (arg(1).map(|v| (v as u32).to_le_bytes().to_vec()), 4),
                    _ => (
                        words.get(1).and_then(|w| hex_bytes(w)),
                        arg(2).filter(|_| words.get(2).is_some_and(|w| !matches!(*w, "img" | "map"))).unwrap_or(8),
                    ),
                };
                match pattern {
                    Some(p) if !p.is_empty() => self.start_search(n, p, align, scope, Then::Nothing, out),
                    _ => bad(out),
                }
            }
            "ui" | "veh" | "trk" | "snap" | "dirs" | "prg" => {
                self.requests.push(cmd.to_owned());
                out.push(format!("Q{n} running the {cmd} dump"));
            }
            "scripts" => match crate::scripts::threads(mem, sl) {
                Ok(list) => {
                    for th in list {
                        out.push(format!(
                            "Q{n} script thread slot {} id {} name {:08X} program {:08X} object {:#x} statics {:#x} len {:#x}",
                            th.slot, th.id, th.name, th.program, th.program_ptr, th.base, th.len
                        ));
                    }
                }
                Err(e) => out.push(format!("Q{n} no script threads: {e}")),
            },
            "programs" => match programs(mem, sl, t) {
                Ok(list) => {
                    for p in list {
                        out.push(format!(
                            "Q{n} program {:08X} object {:#x} statics {:#x}",
                            p.hash, p.ptr, p.statics
                        ));
                    }
                }
                Err(e) => out.push(format!("Q{n} {e}")),
            },
            "class" | "findself" => {
                let (Some(hash), Some(id)) = (arg(1), arg(2)) else {
                    return bad(out);
                };
                match class_record(mem, sl, t, hash as u32, id) {
                    Err(e) => out.push(format!("Q{n} {e}")),
                    Ok(rec) => {
                        let key = mem.u64(rec + qry(t, "QRY_REC_KEY").unwrap_or(0x10));
                        out.push(format!(
                            "Q{n} class {hash:X} #{id:X} at {rec:#x}, key {}",
                            key.map_or("unreadable".to_owned(), |k| format!("{k:#x}"))
                        ));
                        if cmd == "class" {
                            dump(mem, rec, qry(t, "QRY_REC_STRIDE").unwrap_or(0x88), n, out);
                        } else {
                            self.start_search(n, (rec as u64).to_le_bytes().to_vec(), 8, "", Then::SelfDump, out);
                        }
                    }
                }
            }
            "interiors" => interiors(mem, base, t, arg(1).unwrap_or(0), arg(2), n, out),
            "tp" => {
                let f = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite() && v.abs() < 20_000.0);
                match (f(1), f(2), f(3)) {
                    (Some(x), Some(y), Some(z)) => {
                        self.teleports.push(Some([x, y, z]));
                        out.push(format!("Q{n} teleport to {x:.1} {y:.1} {z:.1} asked for"));
                    }
                    _ => out.push(format!("Q{n} bad arguments (tp X Y Z in metres): {line}")),
                }
            }
            "tpback" => {
                self.teleports.push(None);
                out.push(format!("Q{n} teleport back to the first spot asked for"));
            }
            "self" => match arg(1) {
                Some(a) => self_dump(mem, t, a, n, out),
                None => bad(out),
            },
            "chain" => match arg(1) {
                Some(mut cur) => {
                    for off in words.iter().skip(2).filter_map(|w| num(w)) {
                        let next = mem.u64(cur + off);
                        out.push(format!(
                            "Q{n} [{cur:#x} + {off:#x}] = {}",
                            next.map_or("unreadable".to_owned(), |v| format!("{v:#x}"))
                        ));
                        match next {
                            Some(v) => cur = v as usize,
                            None => break,
                        }
                    }
                }
                None => bad(out),
            },
            "cstr" | "wstr" => match arg(1) {
                Some(a) => {
                    let wide = cmd == "wstr";
                    let bytes = mem.bytes(a, 256).or_else(|| mem.bytes(a, 64)).unwrap_or_default();
                    let text: String = if wide {
                        let u: Vec<u16> = bytes
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .take_while(|c| *c != 0)
                            .collect();
                        String::from_utf16_lossy(&u)
                    } else {
                        bytes
                            .iter()
                            .take_while(|c| **c != 0)
                            .map(|&c| if (0x20..0x7F).contains(&c) { c as char } else { '.' })
                            .collect()
                    };
                    out.push(format!("Q{n} {a:#x}: \"{text}\""));
                }
                None => bad(out),
            },
            "finds" => {
                let text = line[cmd.len()..].trim();
                if text.is_empty() {
                    return bad(out);
                }
                let ascii: String = text.bytes().map(|b| format!("{b:02x}")).collect();
                let wide: String = text
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes())
                    .map(|b| format!("{b:02x}"))
                    .collect();
                self.pending.push_front((n, format!("findb {wide} 2")));
                self.pending.push_front((n, format!("findb {ascii} 1")));
            }
            "note" => out.push(format!("Q{n} NOTE {}", words[1..].join(" "))),
            "lt" => crate::livetest::submit(n, line, out),
            _ => out.push(format!("Q{n} unknown command: {line} (try `help`)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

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

    fn query() -> (Query, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "estates-q-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-cmd.txt");
        let _ = std::fs::remove_file(&path);
        (Query::new(path.clone()), path)
    }

    fn pump(q: &mut Query, m: &Fake, frames: usize) -> Vec<String> {
        let mut out = Vec::new();
        for _ in 0..frames {
            q.step(m, 0x1_0000_0000, &Layout::default(), None, &mut out);
        }
        out
    }

    #[test]
    fn numbers_and_hex_bytes_parse() {
        assert_eq!(num("0x1F"), Some(0x1F));
        assert_eq!(num("zz"), None);
        assert_eq!(hex_bytes("de ad"), Some(vec![0xde, 0xad]));
        assert_eq!(hex_bytes("abc"), None);
    }

    #[test]
    fn old_lines_are_ignored_and_new_lines_run_once() {
        let (mut q, path) = query();
        std::fs::write(&path, "read 1000 10\n").unwrap();
        let mut m = Fake::default();
        m.put(0x1000, b"hello, world!!!!");
        let out = pump(&mut q, &m, 12);
        assert!(out.iter().any(|l| l.contains("Q ready")), "{out:?}");
        assert!(!out.iter().any(|l| l.contains("hello")), "{out:?}");
        std::fs::write(&path, "read 1000 10\nread 1000 10\nnote x y\n").unwrap();
        let out = pump(&mut q, &m, 12);
        let dumps = out
            .iter()
            .filter(|l| l.contains("hello, world!!!!"))
            .count();
        assert_eq!(dumps, 1, "{out:?}");
        assert!(out.iter().any(|l| l.contains("Q3 NOTE x y")), "{out:?}");
        let out = pump(&mut q, &m, 30);
        assert!(
            !out.iter().any(|l| l.contains("hello")),
            "run again: {out:?}"
        );
    }

    #[test]
    fn q64_marks_image_and_pointers_and_errors_are_reported() {
        let (mut q, path) = query();
        let m = {
            let mut m = Fake::default();
            m.put(0x2000, &0x1_0000_1234u64.to_le_bytes());
            m.put(0x2008, &0x30000u64.to_le_bytes());
            m.put(0x30000, &0xABCDu64.to_le_bytes());
            m
        };
        pump(&mut q, &m, 11);
        std::fs::write(&path, "q64 2000 3\nread 9000 4\nbogus\nread zz 1\n").unwrap();
        let out = pump(&mut q, &m, 12).join("\n");
        assert!(out.contains("image+0x1234"), "{out}");
        assert!(out.contains("-> 0xabcd"), "{out}");
        assert!(out.contains("0x2010: unreadable"), "{out}");
        assert!(out.contains("not readable"), "{out}");
        assert!(out.contains("unknown command: bogus"), "{out}");
        assert!(out.contains("bad arguments: read zz 1"), "{out}");
    }

    #[test]
    fn a_search_finds_aligned_values_across_frames_and_stops_at_the_end() {
        let (mut q, path) = query();
        q.regions = Some(vec![(0x10000, 0x4000), (0x20000, 0x1000)]);
        let mut m = Fake::default();
        m.put(0x10000, &vec![0u8; 0x4000]);
        m.put(0x20000, &vec![0u8; 0x1000]);
        m.put(0x10040, &0xDEAD_BEEF_0000_1111u64.to_le_bytes());
        m.put(0x20ff8, &0xDEAD_BEEF_0000_1111u64.to_le_bytes());
        m.put(0x10105, &0xDEAD_BEEF_0000_1111u64.to_le_bytes()); // unaligned: not found
        pump(&mut q, &m, 11);
        std::fs::write(&path, "find64 DEADBEEF00001111\nnote after\n").unwrap();
        let out = pump(&mut q, &m, 30).join("\n");
        assert!(out.contains("Q1 2 hit(s)"), "{out}");
        assert!(
            out.contains("hit at 0x10040") && out.contains("hit at 0x20ff8"),
            "{out}"
        );
        assert!(!out.contains("0x10105"), "{out}");
        // the command after the search ran after it
        assert!(
            out.find("Q1 2 hit").unwrap() < out.find("NOTE after").unwrap(),
            "{out}"
        );
    }

    #[test]
    fn trk_sets_the_flag_and_findb_takes_hex_bytes() {
        let (mut q, path) = query();
        q.regions = Some(vec![(0x10000, 0x100)]);
        let mut m = Fake::default();
        m.put(0x10000, &vec![0u8; 0x100]);
        m.put(0x10010, &[0xCA, 0xFE, 0xBA]);
        pump(&mut q, &m, 11);
        std::fs::write(&path, "trk\nfindb cafeba 8\n").unwrap();
        let out = pump(&mut q, &m, 30).join("\n");
        assert!(q.requests.iter().any(|r| r == "trk"));
        assert!(out.contains("hit at 0x10010"), "{out}");
    }

    /// A world with one script thread, a program that imports another, a class record and an
    /// object of that class with two lists.
    fn script_world() -> (Fake, Layout, TrkLayout) {
        let mut m = Fake::default();
        let w64 = |m: &mut Fake, at: usize, v: u64| m.put(at, &v.to_le_bytes());
        let w32 = |m: &mut Fake, at: usize, v: u32| m.put(at, &v.to_le_bytes());
        m.put(0x9000, &vec![0u8; 0x200]);
        m.put(0xA000, &vec![0u8; 0x1000]);
        // thread table: cell 0x1000 -> array 0x2000, count cell 0x1008
        w64(&mut m, 0x1000, 0x2000);
        m.put(0x1008, &1u16.to_le_bytes());
        w64(&mut m, 0x2000, 0x3000);
        // thread object 0x3000: id +0x10, state +0x14, program +0x18, statics +0x20, name +0x28
        w32(&mut m, 0x3010, 7);
        m.put(0x3014, &[2]);
        w64(&mut m, 0x3018, 0x4000);
        w64(&mut m, 0x3020, 0x5000);
        w32(&mut m, 0x3028, 0xAAAA_0001);
        // main program 0x4000: hash +0x10, len +0x30, imports count +0x44 table +0x48
        w32(&mut m, 0x4010, 0xAAAA_0001);
        w32(&mut m, 0x4030, 0x100);
        w32(&mut m, 0x4044, 2);
        w64(&mut m, 0x4048, 0x7000);
        // import 0: the main program itself, import 1: program 0C0FFEE1 at 0x8000, statics +0x40
        w64(&mut m, 0x7000, 0x4000);
        w32(&mut m, 0x7008, 0xAAAA_0001);
        w64(&mut m, 0x7018, 0x8000);
        w32(&mut m, 0x7020, 0x0C0F_FEE1);
        w32(&mut m, 0x7024, 0x40);
        // records of 0x8000: base +0x38 -> 0x9000, stride 0x88; class 2 at 0x9110, key +0x10
        w64(&mut m, 0x8038, 0x9000);
        w64(&mut m, 0x9110 + 0x10, 0x1122_3344_5566_7788);
        // an object at 0xA000 of that class: header, wrapper at +8 with array, manager at +0x38
        w64(&mut m, 0xA000, 0x9110);
        w64(&mut m, 0xA008, 0xB000); // wrapper: array +8, count +16
        w64(&mut m, 0xB008, 0xC000);
        w32(&mut m, 0xB010, 2);
        w32(&mut m, 0xC008, 2); // array length +8, element size +16, data +40
        w32(&mut m, 0xC010, 8);
        w64(&mut m, 0xC028, 0x1111);
        w64(&mut m, 0xC030, 0x2222);
        w64(&mut m, 0xA038, 0xD000);
        let sl = Layout {
            threads: 0x1000,
            count: 0x1008,
            id: 0x10,
            state: 0x14,
            program: 0x18,
            statics: 0x20,
            name: 0x28,
            program_len: 0x30,
            program_hash: 0x10,
            ..Layout::default()
        };
        let mut map = std::collections::HashMap::new();
        for (k, v) in [
            ("QRY_PRG_IMPORT_COUNT", 0x44usize),
            ("QRY_PRG_IMPORT_TABLE", 0x48),
            ("QRY_IMPORT_STRIDE", 0x18),
            ("QRY_IMPORT_HASH", 8),
            ("QRY_IMPORT_STATICS", 12),
            ("QRY_PRG_RECORDS", 0x38),
            ("QRY_REC_STRIDE", 0x88),
            ("QRY_REC_KEY", 0x10),
            ("QRY_ARR_LEN", 8),
            ("SELF_LISTS", 8),
            ("SELF_LIST_STEP", 8),
            ("SELF_MANAGER", 0x38),
            ("WRAP_ARRAY", 8),
            ("WRAP_COUNT", 0x10),
            ("ARR_ELEM_SIZE", 0x10),
            ("ARR_DATA", 0x28),
        ] {
            map.insert(k.to_owned(), v);
        }
        (m, sl, TrkLayout::from_map_optional(&map, 0x1_0000_0000))
    }

    #[test]
    fn programs_classes_and_the_tracking_object_are_found_through_the_script_structures() {
        let (m, sl, t) = script_world();
        let (mut q, path) = query();
        q.regions = Some(vec![(0xA000, 0x1000)]);
        let mut out = Vec::new();
        for _ in 0..11 {
            q.step(&m, 0x1_0000_0000, &sl, Some(&t), &mut out);
        }
        std::fs::write(
            &path,
            "scripts\nprograms\nclass 0C0FFEE1 2\nfindself 0C0FFEE1 2\nchain A000 8 8\nfinds ab\n",
        )
        .unwrap();
        for _ in 0..40 {
            q.step(&m, 0x1_0000_0000, &sl, Some(&t), &mut out);
        }
        let text = out.join("\n");
        assert!(
            text.contains("Q1 script thread slot 0 id 7 name AAAA0001"),
            "{text}"
        );
        assert!(
            text.contains("Q2 program AAAA0001 object 0x4000 statics 0x5000"),
            "{text}"
        );
        assert!(
            text.contains("Q2 program 0C0FFEE1 object 0x8000 statics 0x5040"),
            "{text}"
        );
        assert!(
            text.contains("Q3 class C0FFEE1 #2 at 0x9110, key 0x1122334455667788"),
            "{text}"
        );
        assert!(text.contains("Q4 hit at 0xa000"), "{text}");
        assert!(
            text.contains(
                "Q4 list 0: wrapper 0xb000 count 2, array 0xc000 length 2 element size 8"
            ),
            "{text}"
        );
        assert!(text.contains("Q4 list 0 [1] 0xc030: 22 22 00 00"), "{text}");
        assert!(text.contains("Q4 manager 0xd000"), "{text}");
        assert!(text.contains("Q5 [0xa000 + 0x8] = 0xb000"), "{text}");
        assert!(text.contains("Q5 [0xb000 + 0x8] = 0xc000"), "{text}");
        // finds queues two searches: the ASCII one and the UTF-16 one
        assert_eq!(text.matches("Q6 searching").count(), 2, "{text}");
    }

    #[test]
    fn tp_and_tpback_are_queued_and_bad_numbers_are_refused() {
        let (mut q, path) = query();
        let m = Fake::default();
        let mut out = Vec::new();
        for _ in 0..11 {
            q.step(&m, 0x1_0000_0000, &Layout::default(), None, &mut out);
        }
        std::fs::write(
            &path,
            "tp -784.5 1134 2.0\ntp 1 2\ntp nan 0 0\ntp 99999 0 0\ntpback\n",
        )
        .unwrap();
        for _ in 0..40 {
            q.step(&m, 0x1_0000_0000, &Layout::default(), None, &mut out);
        }
        assert_eq!(q.teleports, vec![Some([-784.5, 1134.0, 2.0]), None]);
        let text = out.join("\n");
        assert_eq!(text.matches("bad arguments (tp X Y Z").count(), 3, "{text}");
    }

    #[test]
    fn missing_entries_are_named_and_dumps_are_requested_by_name() {
        let (m, sl, _) = script_world();
        let (mut q, path) = query();
        let mut out = Vec::new();
        for _ in 0..11 {
            q.step(&m, 0x1_0000_0000, &sl, None, &mut out);
        }
        std::fs::write(&path, "programs\nself A000\nui\nveh\n").unwrap();
        for _ in 0..30 {
            q.step(&m, 0x1_0000_0000, &sl, None, &mut out);
        }
        let text = out.join("\n");
        assert!(
            text.contains("Q1 [layout] entries missing: QRY_PRG_IMPORT_COUNT"),
            "{text}"
        );
        assert!(
            text.contains("Q2 [layout] entries missing: SELF_LISTS"),
            "{text}"
        );
        assert_eq!(q.requests, vec!["ui".to_owned(), "veh".to_owned()]);
    }

    #[test]
    fn the_interior_pool_is_listed_with_names_positions_and_free_slots_skipped() {
        let base = 0x1_0000_0000usize;
        let mut m = Fake::default();
        let w64 = |m: &mut Fake, at: usize, v: u64| m.put(at, &v.to_le_bytes());
        let w32 = |m: &mut Fake, at: usize, v: u32| m.put(at, &v.to_le_bytes());
        let wf = |m: &mut Fake, at: usize, v: f32| m.put(at, &v.to_le_bytes());
        // header cell in the image, header at 0x2000, records at 0x3000 (stride 0x150), flags 0x5000
        w64(&mut m, base + 0x100, 0x2000);
        w64(&mut m, 0x2000, 0x3000);
        w32(&mut m, 0x2008, 0x150);
        w32(&mut m, 0x200C, 4);
        w32(&mut m, 0x2010, 2);
        w64(&mut m, 0x2028, 0x5000);
        // slot 0 used (generation 5), slot 1 free, slot 2 used without a name, slot 3 used
        w32(&mut m, 0x5000, 0x0500_0000 | 0xFF_FFFF);
        w32(&mut m, 0x5004, 0x0000_0002);
        w32(&mut m, 0x5008, 0x0100_0000 | 0xFF_FFFF);
        w32(&mut m, 0x500C, 0x0200_0000 | 0xFF_FFFF);
        for (slot, name) in [(0usize, 0xAABBu64), (2, 0), (3, 0xCCDD)] {
            let rec = 0x3000 + slot * 0x150;
            m.put(rec, &vec![0u8; 0x150]);
            w64(&mut m, rec + 0x110, name);
            wf(&mut m, rec + 0x20, 10.5);
            wf(&mut m, rec + 0x24, -20.0);
            wf(&mut m, rec + 0x28, 3.0);
            wf(&mut m, rec + 0x30, 1.0);
            wf(&mut m, rec + 0x40, 9.0);
            m.put(rec + 0xC1, &[4]);
            w32(&mut m, rec + 0xFC, 2);
        }
        let mut map = std::collections::HashMap::new();
        for (k, v) in [
            ("QRY_INT_HDR", 0x100usize),
            ("QRY_INT_RECORDS", 0),
            ("QRY_INT_STRIDE", 8),
            ("QRY_INT_CAP", 0xC),
            ("QRY_INT_COUNT", 0x10),
            ("QRY_INT_FLAGS", 0x28),
            ("QRY_INT_NAME", 0x110),
            ("QRY_INT_POS", 0x20),
            ("QRY_INT_BOUNDS", 0x30),
            ("QRY_INT_STATE", 0xC1),
            ("QRY_INT_ENTSETS", 0xFC),
            ("QRY_INT_USED", 0xFF_FFFF),
        ] {
            map.insert(k.to_owned(), v);
        }
        let t = TrkLayout::from_map_optional(&map, base);
        let mut out = Vec::new();
        interiors(&m, base, Some(&t), 0, None, 7, &mut out);
        let text = out.join("\n");
        assert!(text.contains("capacity 4 live 2"), "{text}");
        assert!(
            text.contains(
                "Q7 int 0 handle 0x5 name 000000000000aabb state 4 pos 10.5 -20.0 3.0 bounds 1.0"
            ),
            "{text}"
        );
        assert!(
            text.contains("Q7 int 3 handle 0x302 name 000000000000ccdd"),
            "{text}"
        );
        assert!(
            text.contains("2 listed, 1 free slots, 1 without a name"),
            "{text}"
        );
        // an unset header and missing entries are said, not guessed
        let mut out = Vec::new();
        interiors(&Fake::default(), base, Some(&t), 0, None, 8, &mut out);
        assert!(out[0].contains("header is not set yet"), "{out:?}");
        let mut out = Vec::new();
        interiors(&m, base, None, 0, None, 9, &mut out);
        assert!(out[0].contains("[layout] entries missing"), "{out:?}");
    }
}
