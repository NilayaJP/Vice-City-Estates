//! A read-only copy of the script programs that are loaded right now (for offline disassembly).
//!
//! Each running script thread points at a program object. The object holds pointers to the code,
//! to the constant image (strings, switch tables), to a table of string positions, to the import
//! table and to type/method records. The dump writes the object header and those areas into a
//! numbered file; the sizes that are not certain are bounded by what is readable and a cap.
//! Nothing is written to the game.

use crate::scripts::{Layout, Mem};
use std::path::Path;

const HEADER: usize = 0x180;
/// Offsets inside the program object (from static analysis of the interpreter).
const CODE: usize = 232;
const IMAGE: usize = 240;
const CODE_LEN: usize = 248;
const STRINGS: usize = 152;
const RECORDS: usize = 48;
const IMPORT_COUNT: usize = 324;
const IMPORT_TABLE: usize = 328;
const NAME: usize = 16;
const INTEGRITY: usize = 36;

const PAGE: usize = 4096;
const CAP_CODE: usize = 8 << 20;
const CAP_IMAGE: usize = 8 << 20;
const CAP_SMALL: usize = 512 << 10;
const MAX_IMPORTS: usize = 4096;
/// The most programs one dump follows (threads plus imported libraries).
const MAX_PROGRAMS: usize = 256;

fn plausible(p: u64) -> bool {
    (0x1000..0x7FFF_FFFF_FFFF).contains(&p)
}

/// Reads from `addr` page by page until something is unreadable or `cap` bytes are taken.
fn readable_run(mem: &dyn Mem, addr: usize, cap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = addr;
    while out.len() < cap {
        // stay on page boundaries so that a partly mapped range still yields its first part
        let next = ((at / PAGE) + 1) * PAGE;
        let len = (next - at).min(cap - out.len());
        match mem.bytes(at, len) {
            Some(b) => out.extend_from_slice(&b),
            None => break,
        }
        at += len;
    }
    out
}

fn section(out: &mut Vec<u8>, tag: u32, data: &[u8]) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

/// One program as the file content plus a log line, or `None` if the object is not readable.
/// What one program gives: file bytes, a log line, its name hash and the programs it imports.
type Dumped = (Vec<u8>, String, u32, Vec<usize>);

fn dump_one(mem: &dyn Mem, prog: usize, slot: u32, id: u32) -> Option<Dumped> {
    let header = mem.bytes(prog, HEADER)?;
    let u32_at = |o: usize| u32::from_le_bytes(header[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_le_bytes(header[o..o + 8].try_into().unwrap());
    let name = u32_at(NAME);
    let integrity = u32_at(INTEGRITY);
    // native base key: name ^ ror32(integrity, 12)
    let key = name ^ integrity.rotate_right(12);
    let code_ptr = u64_at(CODE);
    let image_ptr = u64_at(IMAGE);
    let code_len = u32_at(CODE_LEN) as usize;
    let area = |ptr: u64, cap: usize| {
        if plausible(ptr) {
            readable_run(mem, ptr as usize, cap)
        } else {
            Vec::new()
        }
    };
    let code = area(
        code_ptr,
        if (1..=CAP_CODE).contains(&code_len) {
            code_len
        } else {
            CAP_CODE
        },
    );
    let image = area(image_ptr, CAP_IMAGE);
    let strings = area(u64_at(STRINGS), CAP_SMALL);
    let records = area(u64_at(RECORDS), CAP_SMALL);
    let imports_n = (u32_at(IMPORT_COUNT) as usize).min(MAX_IMPORTS);
    let imports = area(u64_at(IMPORT_TABLE), imports_n * 24);

    let mut out = Vec::new();
    out.extend_from_slice(b"PRG1");
    for v in [slot, id, name, integrity, key] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    section(&mut out, 1, &header);
    section(&mut out, 2, &code);
    section(&mut out, 3, &image);
    section(&mut out, 4, &strings);
    section(&mut out, 5, &records);
    section(&mut out, 6, &imports);
    let line = format!(
        "PROGRAM {name:08X}: native key {key:08X}, code {} of {code_len} bytes, image {} bytes, strings {}, records {}, {imports_n} import(s)",
        code.len(),
        image.len(),
        strings.len(),
        records.len()
    );
    let imported = imports
        .chunks_exact(24)
        .map(|e| u64::from_le_bytes(e[0..8].try_into().unwrap()))
        .filter(|p| plausible(*p) && *p as usize != prog)
        .map(|p| p as usize)
        .collect();
    Some((out, line, name, imported))
}

/// Writes `estates-prg-NN.bin` with every distinct program of the running threads that is not in
/// `seen` yet, and adds the written ones to `seen`. With `quiet` nothing is logged when there is
/// nothing new.
pub fn dump(
    mem: &dyn Mem,
    l: &Layout,
    dir: &Path,
    seen: &mut Vec<u32>,
    quiet: bool,
    out: &mut Vec<String>,
) {
    let Some(array) = mem.u64(l.threads).filter(|p| *p != 0) else {
        out.push("PROGRAMS the thread table does not exist yet".into());
        return;
    };
    let count = mem.u16(l.count).unwrap_or(0) as usize;
    let mut file = Vec::new();
    let mut fresh = Vec::new();
    // the programs of the running threads, then the programs they import (libraries), breadth first
    let mut work: Vec<(usize, u32, u32)> = Vec::new();
    for slot in 0..count.min(4096) {
        let Some(t) = mem.u64(array as usize + slot * 8).map(|p| p as usize) else {
            continue;
        };
        if t == 0 || mem.u32(t + l.id).unwrap_or(0) == 0 {
            continue;
        }
        let Some(prog) = mem.u64(t + l.program).filter(|p| plausible(*p)) else {
            continue;
        };
        work.push((prog as usize, slot as u32, mem.u32(t + l.id).unwrap_or(0)));
    }
    let mut next = 0;
    while next < work.len() && next < MAX_PROGRAMS {
        let (prog, slot, id) = work[next];
        next += 1;
        // the cheap check first: a program that is already copied costs one read per tick
        if let Some(name) = mem.u32(prog + NAME) {
            if seen.contains(&name) || fresh.contains(&name) {
                continue;
            }
        }
        if let Some((bytes, line, name, imported)) = dump_one(mem, prog, slot, id) {
            if seen.contains(&name) || fresh.contains(&name) {
                continue;
            }
            fresh.push(name);
            out.push(line);
            file.extend_from_slice(&bytes);
            for p in imported {
                if !work.iter().any(|(q, _, _)| *q == p) {
                    work.push((p, 0xFFFF, id));
                }
            }
        }
    }
    if file.is_empty() {
        if !quiet {
            out.push("PROGRAMS no new program could be read".into());
        }
        return;
    }
    seen.extend(fresh);
    let mut n = 1;
    while dir.join(format!("estates-prg-{n:02}.bin")).exists() {
        n += 1;
    }
    let name = format!("estates-prg-{n:02}.bin");
    match std::fs::write(dir.join(&name), &file) {
        Ok(()) => out.push(format!("PROGRAMS written to {name}: {} bytes", file.len())),
        Err(e) => out.push(format!("PROGRAMS not written: {e}")),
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

    fn layout() -> Layout {
        Layout {
            threads: 0x1000,
            count: 0x1008,
            id: 8,
            program: 0x20,
            ..Layout::default()
        }
    }

    /// Two threads, the second with the same program as the first; a program with 100 code
    /// bytes, an image that is readable for one page only, and no other areas.
    fn world() -> Fake {
        let mut m = Fake::default();
        m.put(0x1000, &0x2000u64.to_le_bytes());
        m.put(0x1008, &2u16.to_le_bytes());
        let mut arr = Vec::new();
        arr.extend_from_slice(&0x3000u64.to_le_bytes());
        arr.extend_from_slice(&0x3100u64.to_le_bytes());
        m.put(0x2000, &arr);
        for t in [0x3000usize, 0x3100] {
            let mut th = vec![0u8; 0x80];
            th[8..12].copy_from_slice(&(t as u32).to_le_bytes());
            th[0x20..0x28].copy_from_slice(&0x5000u64.to_le_bytes());
            m.put(t, &th);
        }
        let mut prog = vec![0u8; HEADER];
        let name = 0xAABB_CCDDu32;
        prog[NAME..NAME + 4].copy_from_slice(&name.to_le_bytes());
        prog[INTEGRITY..INTEGRITY + 4].copy_from_slice(&name.rotate_left(12).to_le_bytes());
        prog[CODE..CODE + 8].copy_from_slice(&0x10000u64.to_le_bytes());
        prog[IMAGE..IMAGE + 8].copy_from_slice(&0x20000u64.to_le_bytes());
        prog[CODE_LEN..CODE_LEN + 4].copy_from_slice(&100u32.to_le_bytes());
        m.put(0x5000, &prog);
        m.put(
            0x10000,
            &(0..=255u8).cycle().take(4096).collect::<Vec<u8>>(),
        );
        m.put(0x20000, &vec![7u8; 4096]);
        m
    }

    #[test]
    fn a_run_reads_whole_pages_until_the_memory_ends() {
        let m = world();
        assert_eq!(readable_run(&m, 0x20000, CAP_IMAGE).len(), 4096);
        assert_eq!(readable_run(&m, 0x20010, 100).len(), 100);
        assert!(readable_run(&m, 0x90000, 100).is_empty());
    }

    #[test]
    fn the_dump_has_one_program_with_its_key_and_areas() {
        let m = world();
        let dir = std::env::temp_dir().join(format!("estates-prg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        let mut seen = Vec::new();
        dump(&m, &layout(), &dir, &mut seen, false, &mut out);
        assert_eq!(seen, vec![0xAABB_CCDD]);
        assert_eq!(out.len(), 2, "{out:?}");
        // key = name ^ ror32(integrity, 12) = name ^ name
        assert!(
            out[0].starts_with(
                "PROGRAM AABBCCDD: native key 00000000, code 100 of 100 bytes, image 4096 bytes"
            ),
            "{}",
            out[0]
        );
        assert_eq!(
            out[1],
            format!(
                "PROGRAMS written to estates-prg-01.bin: {} bytes",
                std::fs::metadata(dir.join("estates-prg-01.bin"))
                    .unwrap()
                    .len()
            )
        );
        let file = std::fs::read(dir.join("estates-prg-01.bin")).unwrap();
        assert_eq!(&file[..4], b"PRG1");
        // header 4 + 5 words, then six sections of 8 bytes of framing
        assert_eq!(file.len(), 4 + 20 + 6 * 8 + HEADER + 100 + 4096);
        let mut again = Vec::new();
        dump(&m, &layout(), &dir, &mut seen, true, &mut again);
        assert!(again.is_empty(), "nothing new: {again:?}");
        dump(&m, &layout(), &dir, &mut Vec::new(), true, &mut again);
        assert!(again.last().unwrap().contains("estates-prg-02.bin"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_thread_table_is_reported() {
        let mut out = Vec::new();
        dump(
            &Fake::default(),
            &layout(),
            Path::new("."),
            &mut Vec::new(),
            false,
            &mut out,
        );
        assert_eq!(
            out,
            vec!["PROGRAMS the thread table does not exist yet".to_owned()]
        );
    }
}
