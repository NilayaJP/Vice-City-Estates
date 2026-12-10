//! Run 5 of the probe: a read-only look at the game's script data.
//!
//! The scripts keep their state (including whatever lists the player's vehicles) in a data block
//! of their own, and the save writer keeps a directory of the blocks it saves. Nothing here
//! writes to the game. Keys (NumPad):
//!
//! * **1** lists the running script threads (id, name hash, program hash, data size).
//! * **2** copies the data block of every running thread into a numbered file next to the
//!   probe log (`estates-snap-NN.bin`) and logs what was taken. Two snapshots taken before and
//!   after something happens in the game are compared offline.
//! * **3** logs the save writer's block directories (name hash, offset, length of every
//!   saved block), which tells which thread's data is saved.
//!
//! All structure offsets come from the private settings file (`[layout]`). The logic reads memory
//! through [`Mem`], so it is tested against a fake.

use std::collections::HashMap;
use std::path::PathBuf;

/// Reads game memory; `None` when any byte of the range is not readable.
pub trait Mem {
    fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>>;

    fn u8(&self, addr: usize) -> Option<u8> {
        self.bytes(addr, 1).map(|b| b[0])
    }
    fn u16(&self, addr: usize) -> Option<u16> {
        self.bytes(addr, 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&self, addr: usize) -> Option<u32> {
        self.bytes(addr, 4)
            .map(|b| u32::from_le_bytes(b[..4].try_into().unwrap()))
    }
    fn u64(&self, addr: usize) -> Option<u64> {
        self.bytes(addr, 8)
            .map(|b| u64::from_le_bytes(b[..8].try_into().unwrap()))
    }
}

/// The real game memory.
pub struct RealMem;

impl Mem for RealMem {
    fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
        crate::win::read_bytes(addr, len)
    }
}

/// Where things are, as absolute addresses (cells) and offsets inside the structures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Cell holding the pointer to the thread array, and the cell holding the thread count (u16).
    pub threads: usize,
    pub count: usize,
    pub id: usize,
    pub state: usize,
    pub program: usize,
    pub statics: usize,
    pub name: usize,
    /// In the program object: the size of the data block and the module hash.
    pub program_len: usize,
    pub program_hash: usize,
    /// The three save-set objects, and inside them: the pointer to the block directory.
    pub sets: Vec<usize>,
    pub set_dir: usize,
    /// Inside a directory: pointer and u16 count of the code blocks and of the script blocks.
    pub code_ptr: usize,
    pub code_count: usize,
    pub script_ptr: usize,
    pub script_count: usize,
}

impl Layout {
    #[cfg(test)]
    pub const NAMES: [&'static str; 12] = [
        "SCR_THREADS",
        "SCR_COUNT",
        "SCR_ID",
        "SCR_STATE",
        "SCR_PROGRAM",
        "SCR_STATICS",
        "SCR_NAME",
        "PRG_LEN",
        "PRG_HASH",
        "SAVE_SET_DIR",
        "DIR_CODE",
        "DIR_SCRIPT",
    ];

    /// Reads the offsets (and, with `base`, the cells given as rvas). The error names the first
    /// missing entry.
    pub fn from_map(map: &HashMap<String, usize>, base: usize) -> Result<Layout, String> {
        let get = |name: &str| {
            map.get(name)
                .copied()
                .ok_or_else(|| format!("[layout] {name} is missing"))
        };
        let mut sets = Vec::new();
        for n in 1..=3 {
            if let Some(rva) = map.get(&format!("SAVE_SET_{n}")) {
                sets.push(base + rva);
            }
        }
        let code = get("DIR_CODE")?;
        let script = get("DIR_SCRIPT")?;
        Ok(Layout {
            threads: base + get("SCR_THREADS")?,
            count: base + get("SCR_COUNT")?,
            id: get("SCR_ID")?,
            state: get("SCR_STATE")?,
            program: get("SCR_PROGRAM")?,
            statics: get("SCR_STATICS")?,
            name: get("SCR_NAME")?,
            program_len: get("PRG_LEN")?,
            program_hash: get("PRG_HASH")?,
            sets,
            set_dir: get("SAVE_SET_DIR")?,
            code_ptr: code,
            code_count: code + 8,
            script_ptr: script,
            script_count: script + 8,
        })
    }
}

/// One running script thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub slot: u32,
    pub id: u32,
    pub name: u32,
    pub program: u32,
    /// The program object itself.
    pub program_ptr: usize,
    pub base: usize,
    pub len: usize,
}

/// The biggest data block taken (a bigger size means the structure is not what we think).
const MAX_BLOCK: usize = 64 << 20;
/// The most threads or directory entries walked.
const MAX_ITEMS: usize = 4096;

fn thread_at(mem: &dyn Mem, l: &Layout, array: usize, slot: usize) -> Option<Thread> {
    let t = mem.u64(array + slot * 8)? as usize;
    if t == 0 || mem.u32(t + l.id)? == 0 {
        return None;
    }
    if !(1..=3).contains(&mem.u8(t + l.state)?) {
        return None;
    }
    let program = mem.u64(t + l.program)? as usize;
    let base = mem.u64(t + l.statics)? as usize;
    if program == 0 || base == 0 {
        return None;
    }
    let len = mem.u32(program + l.program_len)? as usize;
    if len == 0 || len > MAX_BLOCK {
        return None;
    }
    Some(Thread {
        slot: slot as u32,
        id: mem.u32(t + l.id)?,
        name: mem.u32(t + l.name)?,
        program: mem.u32(program + l.program_hash)?,
        program_ptr: program,
        base,
        len,
    })
}

/// The running threads that have a data block.
pub fn threads(mem: &dyn Mem, l: &Layout) -> Result<Vec<Thread>, String> {
    let array = mem
        .u64(l.threads)
        .filter(|p| *p != 0)
        .ok_or("the thread table does not exist yet")? as usize;
    let count = mem.u16(l.count).ok_or("the thread count is not readable")? as usize;
    if count > MAX_ITEMS {
        return Err(format!("the thread count looks wrong ({count})"));
    }
    Ok((0..count)
        .filter_map(|slot| thread_at(mem, l, array, slot))
        .collect())
}

/// Copies the data block of every running thread. A block is kept only if its thread still has
/// the same id and block after the copy.
pub fn snapshot(mem: &dyn Mem, l: &Layout) -> Result<Vec<(Thread, Vec<u8>)>, String> {
    let before = threads(mem, l)?;
    let array = mem.u64(l.threads).unwrap_or(0) as usize;
    let mut out = Vec::new();
    for t in before {
        let Some(data) = mem.bytes(t.base, t.len) else {
            continue;
        };
        if thread_at(mem, l, array, t.slot as usize).as_ref() == Some(&t) {
            out.push((t, data));
        }
    }
    Ok(out)
}

/// The file format of one snapshot: per block `SNP1`, slot, id, name hash, program hash, length
/// (little-endian u32 each), then the bytes.
pub fn encode(blocks: &[(Thread, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (t, data) in blocks {
        out.extend_from_slice(b"SNP1");
        for v in [t.slot, t.id, t.name, t.program, data.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(data);
    }
    out
}

/// The save writer's block directories, one log line per saved block.
pub fn directories(mem: &dyn Mem, l: &Layout) -> Vec<String> {
    let mut out = Vec::new();
    for (i, set) in l.sets.iter().enumerate() {
        let Some(dir) = mem
            .u64(set + l.set_dir)
            .filter(|p| *p != 0)
            .map(|p| p as usize)
        else {
            out.push(format!("SAVEDIR set {} has no directory yet", i + 1));
            continue;
        };
        for (kind, ptr, count) in [
            ("code", l.code_ptr, l.code_count),
            ("script", l.script_ptr, l.script_count),
        ] {
            let entries = mem.u64(dir + ptr).unwrap_or(0) as usize;
            let n = mem.u16(dir + count).unwrap_or(0) as usize;
            out.push(format!("SAVEDIR set {} {kind} blocks: {n}", i + 1));
            if entries == 0 || n > MAX_ITEMS {
                continue;
            }
            for k in 0..n {
                let at = entries + k * 20;
                let (Some(hash), Some(a), Some(b), Some(offset), Some(len)) = (
                    mem.u32(at),
                    mem.u32(at + 4),
                    mem.u32(at + 8),
                    mem.u32(at + 12),
                    mem.u32(at + 16),
                ) else {
                    break;
                };
                out.push(format!(
                    "SAVEDIR set {} {kind} block {k}: name {hash:08X} ({a:08X} {b:08X}) offset {offset} length {len}",
                    i + 1
                ));
            }
        }
    }
    if out.is_empty() {
        out.push("SAVEDIR no save sets configured".into());
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Threads,
    Snapshot,
    Directories,
    /// A snapshot of the user-interface state (see `ui_probe`).
    Ui,
    /// A dump of the engine's vehicle record list and the vehicle registry tables.
    Vehicles,
    /// A copy of the loaded script programs (see `programs`).
    Programs,
    /// A copy of the vehicle-tracking objects (see `tracking`).
    Tracking,
    /// A numbered marker line in the log, to tell later which step of the session a log line or
    /// a snapshot belongs to.
    Note,
}

/// Bytes of heap the tracking scan looks through per frame.
const TRK_SCAN_PER_FRAME: usize = 16 << 20;

/// The experiment: where the snapshot files go and how many were taken.
pub struct Plan {
    dir: PathBuf,
    next: u32,
    notes: u32,
    ui: Option<crate::ui_probe::UiLayout>,
    ui_last: Option<std::collections::BTreeSet<u32>>,
    veh: Option<crate::vehicles::VehLayout>,
    veh_dump: crate::vehicles::Dumper,
    /// After the first program dump: the programs already written, and a frame counter.
    prg_seen: Option<Vec<u32>>,
    prg_frames: u32,
    trk: Option<crate::tracking::TrkLayout>,
    trk_scan: Option<crate::tracking::Scanner>,
    fleet: crate::fleet::Fleet,
    query: crate::query::Query,
}

impl Plan {
    pub fn new(dir: PathBuf) -> Plan {
        let dir_for_query = dir.join("estates-cmd.txt");
        Plan {
            dir,
            next: 1,
            notes: 1,
            ui: None,
            ui_last: None,
            veh: None,
            veh_dump: crate::vehicles::Dumper::new(),
            prg_seen: None,
            prg_frames: 0,
            trk: None,
            trk_scan: None,
            fleet: Default::default(),
            query: crate::query::Query::new(dir_for_query),
        }
    }

    /// Adds the vehicle-tracking copy.
    pub fn with_tracking(mut self, trk: Option<crate::tracking::TrkLayout>) -> Plan {
        self.trk = trk;
        self
    }

    /// Adds the vehicle record dump.
    pub fn with_vehicles(mut self, veh: Option<crate::vehicles::VehLayout>) -> Plan {
        self.veh = veh;
        self
    }

    /// Adds the user-interface snapshot.
    pub fn with_ui(mut self, ui: Option<crate::ui_probe::UiLayout>) -> Plan {
        self.ui = ui;
        self
    }

    /// Teleports the query channel asked for since the last call.
    pub fn take_teleports(&mut self) -> Vec<Option<[f32; 3]>> {
        std::mem::take(&mut self.query.teleports)
    }

    /// The tracked vehicles of the last fleet read (for the live probes).
    pub fn fleet_vehicles(&self) -> &[crate::fleet::Tracked] {
        self.fleet.vehicles()
    }

    pub fn step(
        &mut self,
        mem: &dyn Mem,
        l: &Layout,
        action: Option<Action>,
        out: &mut Vec<String>,
    ) {
        match action {
            Some(Action::Threads) => match threads(mem, l) {
                Ok(list) => {
                    let total: usize = list.iter().map(|t| t.len).sum();
                    out.push(format!(
                        "SCRIPTS {} running thread(s) with data, {total} bytes in all",
                        list.len()
                    ));
                    for t in list {
                        out.push(format!(
                            "SCRIPTS slot {} id {} name {:08X} program {:08X} data {} bytes",
                            t.slot, t.id, t.name, t.program, t.len
                        ));
                    }
                }
                Err(e) => out.push(format!("SCRIPTS cannot list threads: {e}")),
            },
            Some(Action::Snapshot) => self.take(mem, l, out),
            Some(Action::Directories) => out.extend(directories(mem, l)),
            Some(Action::Ui) => match &self.ui {
                Some(l) => crate::ui_probe::snapshot(mem, l, &mut self.ui_last, out),
                None => out.push("UI snapshot: the [layout] entries for it are missing".into()),
            },
            Some(Action::Tracking) => match (&self.trk, &self.trk_scan) {
                (None, _) => out.push("TRK the [layout] entries for it are missing".into()),
                (Some(_), Some(_)) => out.push("TRK a scan is still running".into()),
                (Some(t), None) if !t.wants_scan() => {
                    let blocks = crate::tracking::candidate_blocks(mem, t, out);
                    crate::tracking::dump(mem, t, &blocks, &[], &self.dir, out)
                }
                (Some(_), None) => {
                    // the heap scan runs a little each frame; the dump follows when it is done
                    let sc = crate::tracking::Scanner::new(crate::win::private_regions());
                    out.push(format!(
                        "TRK scanning {} MiB of heap over the next frames",
                        sc.total() >> 20
                    ));
                    self.trk_scan = Some(sc);
                }
            },
            Some(Action::Programs) => {
                // the key dumps everything and then keeps watching for programs that start later
                let mut seen = Vec::new();
                crate::programs::dump(mem, l, &self.dir, &mut seen, false, out);
                self.prg_seen = Some(seen);
                out.push(
                    "PROGRAMS watching: programs that start later are copied as they appear".into(),
                );
            }
            Some(Action::Vehicles) => match &self.veh {
                Some(v) => {
                    let statics: Vec<(usize, usize)> = threads(mem, l)
                        .map(|t| t.iter().map(|t| (t.base, t.len)).collect())
                        .unwrap_or_default();
                    let dir = self.dir.clone();
                    self.veh_dump.dump(mem, v, &statics, &dir, out);
                }
                None => out
                    .push("VEHICLES the [layout] entries VEH_LIST and REG_BASE are missing".into()),
            },
            Some(Action::Note) => {
                out.push(format!(
                    "NOTE {}: snapshots so far {}",
                    self.notes,
                    self.next - 1
                ));
                self.notes += 1;
            }
            None => {
                let base = self.trk.as_ref().map_or(0, |t| t.base());
                self.query.step(mem, base, l, self.trk.as_ref(), out);
                if crate::fleet::Fleet::wanted(self.trk.as_ref()) {
                    self.fleet.step(mem, l, self.trk.as_ref(), out);
                }
                for r in std::mem::take(&mut self.query.requests) {
                    let action = match r.as_str() {
                        "ui" => Action::Ui,
                        "veh" => Action::Vehicles,
                        "trk" => Action::Tracking,
                        "snap" => Action::Snapshot,
                        "dirs" => Action::Directories,
                        "prg" => Action::Programs,
                        _ => continue,
                    };
                    self.step(mem, l, Some(action), out);
                }
                if let (Some(t), Some(sc)) = (&self.trk, &mut self.trk_scan) {
                    if sc.advance(mem, t, TRK_SCAN_PER_FRAME) {
                        if let Some(sc) = self.trk_scan.take() {
                            out.push(format!("TRK scan done, {} MiB", sc.scanned >> 20));
                            let found = sc.finish();
                            let blocks = crate::tracking::candidate_blocks(mem, t, out);
                            crate::tracking::dump(mem, t, &blocks, &found, &self.dir, out);
                        }
                    }
                }
                if let Some(seen) = &mut self.prg_seen {
                    self.prg_frames += 1;
                    if self.prg_frames >= 30 {
                        self.prg_frames = 0;
                        crate::programs::dump(mem, l, &self.dir, seen, true, out);
                    }
                }
            }
        }
    }

    fn take(&mut self, mem: &dyn Mem, l: &Layout, out: &mut Vec<String>) {
        let started = std::time::Instant::now();
        let blocks = match snapshot(mem, l) {
            Ok(b) => b,
            Err(e) => {
                out.push(format!("SNAPSHOT not taken: {e}"));
                return;
            }
        };
        // never overwrite an earlier run's file
        while self
            .dir
            .join(format!("estates-snap-{:02}.bin", self.next))
            .exists()
        {
            self.next += 1;
        }
        let name = format!("estates-snap-{:02}.bin", self.next);
        let bytes: usize = blocks.iter().map(|(_, d)| d.len()).sum();
        match std::fs::write(self.dir.join(&name), encode(&blocks)) {
            Ok(()) => {
                out.push(format!(
                    "SNAPSHOT {} written to {name}: {} block(s), {bytes} bytes, {} ms",
                    self.next,
                    blocks.len(),
                    started.elapsed().as_millis()
                ));
                self.next += 1;
            }
            Err(e) => out.push(format!("SNAPSHOT not written: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Memory made of separate regions.
    #[derive(Default)]
    struct Fake {
        regions: Vec<(usize, Vec<u8>)>,
    }

    impl Fake {
        fn put(&mut self, addr: usize, bytes: &[u8]) {
            self.regions.push((addr, bytes.to_vec()));
        }
        fn set(&mut self, addr: usize, bytes: &[u8]) {
            for (base, data) in &mut self.regions {
                if addr >= *base && addr + bytes.len() <= *base + data.len() {
                    data[addr - *base..addr - *base + bytes.len()].copy_from_slice(bytes);
                    return;
                }
            }
            panic!("not in a region");
        }
    }

    impl Mem for Fake {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            self.regions.iter().find_map(|(base, data)| {
                (addr >= *base && addr + len <= *base + data.len())
                    .then(|| data[addr - *base..addr - *base + len].to_vec())
            })
        }
    }

    fn layout() -> Layout {
        Layout {
            threads: 0x1000,
            count: 0x1010,
            id: 0x40,
            state: 0x44,
            program: 0x48,
            statics: 0x50,
            name: 0x58,
            program_len: 0x20,
            program_hash: 0x10,
            sets: vec![0x2000],
            set_dir: 0x8,
            code_ptr: 0x30,
            code_count: 0x38,
            script_ptr: 0x40,
            script_count: 0x48,
        }
    }

    /// Two live threads (slots 0 and 2), one empty slot, one killed.
    fn world() -> Fake {
        let mut m = Fake::default();
        let l = layout();
        m.put(0x1000, &0x5000u64.to_le_bytes());
        m.put(0x1010, &4u16.to_le_bytes());
        let mut array = Vec::new();
        for t in [0x6000u64, 0x6200, 0x6400, 0x6600] {
            array.extend_from_slice(&t.to_le_bytes());
        }
        m.put(0x5000, &array);
        // (id, state, name, program address, data address, data)
        let specs = [
            (
                0x6000usize,
                11u32,
                2u8,
                0xAAu32,
                0x7000usize,
                0x7100usize,
                8usize,
            ),
            (0x6200, 0, 1, 0, 0x7000, 0x7100, 8),
            (0x6400, 12, 3, 0xBB, 0x7200, 0x7300, 16),
            (0x6600, 13, 5, 0xCC, 0x7000, 0x7100, 8),
        ];
        for (t, id, state, name, prog, data, len) in specs {
            let mut obj = vec![0u8; 0x80];
            obj[l.id..l.id + 4].copy_from_slice(&id.to_le_bytes());
            obj[l.state] = state;
            obj[l.program..l.program + 8].copy_from_slice(&(prog as u64).to_le_bytes());
            obj[l.statics..l.statics + 8].copy_from_slice(&(data as u64).to_le_bytes());
            obj[l.name..l.name + 4].copy_from_slice(&name.to_le_bytes());
            m.put(t, &obj);
            let mut program = vec![0u8; 0x40];
            program[l.program_hash..l.program_hash + 4]
                .copy_from_slice(&(name ^ 0xF0).to_le_bytes());
            program[l.program_len..l.program_len + 4].copy_from_slice(&(len as u32).to_le_bytes());
            m.regions.push((prog, program));
            m.put(data, &(0..len as u8).collect::<Vec<u8>>());
        }
        m
    }

    #[test]
    fn only_live_threads_with_a_data_block_are_listed() {
        let m = world();
        let list = threads(&m, &layout()).unwrap();
        let slots: Vec<u32> = list.iter().map(|t| t.slot).collect();
        assert_eq!(slots, vec![0, 2], "slot 1 is empty, slot 3 is dying");
        assert_eq!((list[1].id, list[1].len, list[1].base), (12, 16, 0x7300));
    }

    #[test]
    fn a_missing_table_or_a_wild_count_is_reported() {
        let l = layout();
        assert!(threads(&Fake::default(), &l).is_err());
        let mut m = world();
        m.set(0x1010, &9000u16.to_le_bytes());
        assert!(threads(&m, &l).unwrap_err().contains("looks wrong"));
    }

    #[test]
    fn a_snapshot_holds_every_block_and_encodes_with_a_header() {
        let m = world();
        let blocks = snapshot(&m, &layout()).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].1, (0..16u8).collect::<Vec<u8>>());
        let bytes = encode(&blocks);
        assert_eq!(&bytes[..4], b"SNP1");
        assert_eq!(bytes.len(), 2 * (4 + 20) + 8 + 16);
        assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 8);
    }

    #[test]
    fn the_plan_numbers_and_writes_its_snapshots() {
        let dir = std::env::temp_dir().join(format!("estates-scripts-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plan = Plan::new(dir.clone());
        let m = world();
        let mut out = Vec::new();
        plan.step(&m, &layout(), Some(Action::Snapshot), &mut out);
        plan.step(&m, &layout(), Some(Action::Snapshot), &mut out);
        assert!(out[0].contains("SNAPSHOT 1 written to estates-snap-01.bin: 2 block(s), 24 bytes"));
        assert!(out[1].contains("SNAPSHOT 2"));
        assert_eq!(
            std::fs::read(dir.join("estates-snap-02.bin"))
                .unwrap()
                .len(),
            72
        );
        let mut out = Vec::new();
        plan.step(&m, &layout(), Some(Action::Threads), &mut out);
        assert!(out[0].contains("2 running thread(s) with data, 24 bytes"));
        assert!(out[2].contains("slot 2 id 12"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notes_are_numbered_and_say_how_many_snapshots_exist() {
        let dir = std::env::temp_dir().join(format!("estates-scripts-note-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plan = Plan::new(dir.clone());
        let m = world();
        let mut out = Vec::new();
        plan.step(&m, &layout(), Some(Action::Note), &mut out);
        plan.step(&m, &layout(), Some(Action::Snapshot), &mut out);
        plan.step(&m, &layout(), Some(Action::Note), &mut out);
        assert_eq!(out[0], "NOTE 1: snapshots so far 0");
        assert_eq!(out[2], "NOTE 2: snapshots so far 1");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_table_gives_a_message_and_no_file() {
        let dir = std::env::temp_dir().join(format!("estates-scripts-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut plan = Plan::new(dir.clone());
        let mut out = Vec::new();
        plan.step(
            &Fake::default(),
            &layout(),
            Some(Action::Snapshot),
            &mut out,
        );
        assert!(out[0].contains("SNAPSHOT not taken"));
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_save_directories_list_name_offset_and_length_of_every_block() {
        let mut m = world();
        let l = layout();
        m.put(0x2000, &{
            let mut set = vec![0u8; 0x20];
            set[l.set_dir..l.set_dir + 8].copy_from_slice(&0x3000u64.to_le_bytes());
            set
        });
        let mut dir = vec![0u8; 0x60];
        dir[l.code_ptr..l.code_ptr + 8].copy_from_slice(&0x4000u64.to_le_bytes());
        dir[l.code_count..l.code_count + 2].copy_from_slice(&0u16.to_le_bytes());
        dir[l.script_ptr..l.script_ptr + 8].copy_from_slice(&0x4100u64.to_le_bytes());
        dir[l.script_count..l.script_count + 2].copy_from_slice(&1u16.to_le_bytes());
        m.put(0x3000, &dir);
        let mut entry = Vec::new();
        for v in [0xDEADu32, 1, 2, 4096, 25600] {
            entry.extend_from_slice(&v.to_le_bytes());
        }
        m.put(0x4100, &entry);
        let lines = directories(&m, &l);
        assert!(lines.iter().any(|s| s.contains("script blocks: 1")));
        assert!(lines
            .iter()
            .any(|s| s.contains("name 0000DEAD") && s.contains("offset 4096 length 25600")));
        let none = directories(&Fake::default(), &l);
        assert!(none[0].contains("has no directory yet"));
    }

    #[test]
    fn the_layout_needs_every_entry_and_adds_the_image_base() {
        let mut map: HashMap<String, usize> = Layout::NAMES
            .iter()
            .map(|n| ((*n).to_owned(), 0x10))
            .collect();
        map.insert("SAVE_SET_1".into(), 0x100);
        let l = Layout::from_map(&map, 0x1000).unwrap();
        assert_eq!(
            (l.threads, l.sets.clone(), l.code_count),
            (0x1010, vec![0x1100], 0x18)
        );
        map.remove("PRG_LEN");
        assert_eq!(
            Layout::from_map(&map, 0x1000).unwrap_err(),
            "[layout] PRG_LEN is missing"
        );
    }
}
