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
//! - `trk`: the vehicle-tracking dump (as NumPad 9)
//! - `note TEXT`: a marker line

use crate::scripts::Mem;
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
struct Search {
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
    /// Looks through a little more memory; true when done (all scanned or enough hits).
    fn advance(&mut self, mem: &dyn Mem) -> bool {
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
    /// Set by the `trk` command; the owner of the query runs the dump and clears it.
    pub trk: bool,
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
            trk: false,
            #[cfg(test)]
            regions: None,
        }
    }

    /// Called every frame: takes new command lines and runs them (one search at a time).
    pub fn step(&mut self, mem: &dyn Mem, base: usize, out: &mut Vec<String>) {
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
            self.run(mem, base, n, &line, out);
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

    fn run(&mut self, mem: &dyn Mem, base: usize, n: usize, line: &str, out: &mut Vec<String>) {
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
                    Some(p) if !p.is_empty() => self.start_search(n, p, align, scope, out),
                    _ => bad(out),
                }
            }
            "trk" => {
                self.trk = true;
                out.push(format!("Q{n} running the tracking dump"));
            }
            "note" => out.push(format!("Q{n} NOTE {}", words[1..].join(" "))),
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
            q.step(m, 0x1_0000_0000, &mut out);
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
        assert!(q.trk);
        assert!(out.contains("hit at 0x10010"), "{out}");
    }
}
