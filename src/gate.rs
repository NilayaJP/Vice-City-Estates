//! The action lock: while the mod's menu is open the game's input actions are switched off.
//!
//! The title keeps an enable bit in the flags of every input action, and an action whose bit is
//! clear reads as "not pressed" (value 0) whatever fed it. That filter sits behind every input
//! system that feeds the actions: a controller, the native key bindings of the larp action-keys
//! plug-in, any other source. So one lock at this level covers all of them, and the mod does not
//! need to know which one is in use.
//!
//! The gate clears the bit of every action it finds while locked and sets it again afterwards, but
//! only for the actions it cleared itself (an action the title had switched off stays off). The
//! title may set a bit again during a frame, so the gate looks at the bits on every step and
//! clears them again; the count is logged when the lock ends.
//!
//! Not covered by this filter (see the larp action-keys sources): code that reads the pressed bit
//! of an action inline or the history of its rows. A supervised run shows whether the menu keys
//! still leak through there.
//!
//! All places come from the private settings file (`[layout]`); nothing about the title is stored
//! here. The logic works on [`GateMem`] and a [`Resolver`], so it is tested against fakes.

use std::collections::{BTreeMap, BTreeSet};

/// Reads and writes game memory; reads and writes fail (`None`, `false`) instead of faulting.
pub trait GateMem {
    fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>>;
    fn write(&mut self, addr: usize, bytes: &[u8]) -> bool;
}

/// The real game memory.
pub struct RealMem;

impl GateMem for RealMem {
    fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
        crate::win::read_bytes(addr, len)
    }
    fn write(&mut self, addr: usize, bytes: &[u8]) -> bool {
        bytes
            .iter()
            .enumerate()
            .all(|(i, b)| crate::win::write::<u8>(addr + i, *b))
    }
}

/// The title's own lookup that turns (action list, control scheme, action index, binding scheme)
/// into the address of an action. Returns 0 when there is none.
pub trait Resolver {
    fn find(&self, actions: usize, scheme: u8, index: u16, binding_scheme: u8) -> usize;
}

impl<F: Fn(usize, u8, u16, u8) -> usize> Resolver for F {
    fn find(&self, actions: usize, scheme: u8, index: u16, binding_scheme: u8) -> usize {
        self(actions, scheme, index, binding_scheme)
    }
}

/// The title's lookup, called on the game thread (only from the frame hook).
pub struct TitleResolver(pub usize);

impl Resolver for TitleResolver {
    fn find(&self, actions: usize, scheme: u8, index: u16, binding_scheme: u8) -> usize {
        // SAFETY: the address is a function the config's byte pattern matched exactly once; the
        // signature is the one the title's own callers use (Windows x64: four integer arguments).
        let f: extern "system" fn(usize, u8, u16, u8) -> usize =
            unsafe { std::mem::transmute(self.0) };
        f(actions, scheme, index, binding_scheme)
    }
}

/// Where the action table is: absolute address of the control object and byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub pad: usize,
    pub actions_off: usize,
    pub scheme_off: usize,
    pub binding_off: usize,
    pub flags_off: usize,
    pub flag_bit: u8,
    /// The number of action indexes tried (from 0).
    pub count: u32,
}

/// Most action indexes ever tried.
const MAX_COUNT: u32 = 4096;
/// Steps between two new lookups of the action addresses while locked.
const REFRESH_STEPS: u32 = 120;

impl Layout {
    #[cfg(test)]
    pub const NAMES: [&'static str; 5] = [
        "ACT_PAD",
        "ACT_ACTIONS_OFF",
        "ACT_SCHEME_OFF",
        "ACT_BINDING_OFF",
        "ACT_FLAGS_OFF",
    ];

    /// From the `[layout]` entries; `ACT_PAD` is an image-relative address. `ACT_FLAG_BIT`
    /// (default 2) and `ACT_COUNT` (default 1024) are optional.
    pub fn from_map(
        map: &std::collections::HashMap<String, usize>,
        base: usize,
    ) -> Result<Layout, String> {
        let get = |name: &str| {
            map.get(name)
                .copied()
                .ok_or_else(|| format!("[layout] {name} is missing"))
        };
        let bit = map.get("ACT_FLAG_BIT").copied().unwrap_or(2);
        if !(1..=128).contains(&bit) || !bit.is_power_of_two() {
            return Err("[layout] ACT_FLAG_BIT must be a single bit (1, 2, 4 ... 128)".into());
        }
        Ok(Layout {
            pad: base + get("ACT_PAD")?,
            actions_off: get("ACT_ACTIONS_OFF")?,
            scheme_off: get("ACT_SCHEME_OFF")?,
            binding_off: get("ACT_BINDING_OFF")?,
            flags_off: get("ACT_FLAGS_OFF")?,
            flag_bit: bit as u8,
            count: map
                .get("ACT_COUNT")
                .copied()
                .unwrap_or(1024)
                .min(MAX_COUNT as usize) as u32,
        })
    }
}

/// What the lock is doing after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unlocked,
    Locked,
    /// A lock was asked for but no action could be found: nothing is changed.
    Unavailable,
}

pub struct Gate {
    layout: Layout,
    locked: bool,
    /// Index -> address of its flags byte, found when the lock started (renewed now and then).
    flags: BTreeMap<u32, usize>,
    /// Flag addresses whose bit this gate cleared and has not restored yet.
    held: BTreeSet<usize>,
    steps: u32,
    /// How often the title set a bit again while locked.
    reenabled: u64,
    complained: bool,
}

impl Gate {
    pub fn new(layout: Layout) -> Gate {
        Gate {
            layout,
            locked: false,
            flags: BTreeMap::new(),
            held: BTreeSet::new(),
            steps: 0,
            reenabled: 0,
            complained: false,
        }
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Looks up the flags address of every action index; reads are checked.
    fn find_all(&self, mem: &dyn GateMem, res: &dyn Resolver) -> BTreeMap<u32, usize> {
        let l = &self.layout;
        let mut found = BTreeMap::new();
        let (Some(actions), Some(scheme)) = (
            mem.bytes(l.pad + l.actions_off, 8),
            mem.bytes(l.pad + l.scheme_off, 1),
        ) else {
            return found;
        };
        let actions = u64::from_le_bytes(actions[..8].try_into().unwrap()) as usize;
        if actions == 0 {
            return found;
        }
        for id in 0..l.count {
            let at = l.pad + l.binding_off + 4 * id as usize;
            let Some(b) = mem.bytes(at, 3) else {
                continue;
            };
            let (index, binding_scheme) = (u16::from_le_bytes([b[0], b[1]]), b[2]);
            if index == 0 || binding_scheme == 0 {
                continue;
            }
            let action = res.find(actions, scheme[0], index, binding_scheme);
            if action == 0 {
                continue;
            }
            let flags = action.wrapping_add(l.flags_off);
            if mem.bytes(flags, 1).is_some() {
                found.insert(id, flags);
            }
        }
        found
    }

    /// One step, once per frame on the game thread: `want_locked` is whether the menu is open.
    pub fn step(
        &mut self,
        mem: &mut dyn GateMem,
        res: &dyn Resolver,
        want_locked: bool,
        out: &mut Vec<String>,
    ) -> Status {
        let bit = self.layout.flag_bit;
        if !want_locked {
            if self.locked {
                let mut restored = 0;
                for at in std::mem::take(&mut self.held) {
                    if let Some(b) = mem.bytes(at, 1) {
                        if b[0] & bit == 0 && mem.write(at, &[b[0] | bit]) {
                            restored += 1;
                        }
                    }
                }
                out.push(format!(
                    "GATE unlocked: {restored} action(s) switched on again, the title set a bit again {} time(s) meanwhile",
                    self.reenabled
                ));
                self.locked = false;
                self.flags.clear();
                self.reenabled = 0;
            }
            self.complained = false;
            return Status::Unlocked;
        }
        if !self.locked {
            let found = self.find_all(mem, res);
            if found.is_empty() {
                if !self.complained {
                    out.push("GATE not locked: no input action found (control object not ready or layout wrong)".into());
                    self.complained = true;
                }
                return Status::Unavailable;
            }
            out.push(format!(
                "GATE locked: {} input action(s) found",
                found.len()
            ));
            self.flags = found;
            self.locked = true;
            self.steps = 0;
            self.reenabled = 0;
        } else {
            self.steps += 1;
            if self.steps % REFRESH_STEPS == 0 {
                let found = self.find_all(mem, res);
                if !found.is_empty() {
                    self.flags = found;
                }
            }
        }
        let mut cleared = 0;
        for at in self.flags.values().copied().collect::<Vec<_>>() {
            let Some(b) = mem.bytes(at, 1) else {
                continue;
            };
            if b[0] & bit != 0 && mem.write(at, &[b[0] & !bit]) {
                if !self.held.insert(at) {
                    self.reenabled += 1;
                }
                cleared += 1;
            }
        }
        if cleared > 0 && self.steps == 0 {
            out.push(format!("GATE first step: {cleared} action(s) switched off"));
        }
        Status::Locked
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    pub(crate) struct Fake {
        pub mem: HashMap<usize, u8>,
        pub writes: usize,
    }

    impl Fake {
        pub fn put(&mut self, addr: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.mem.insert(addr + i, *b);
            }
        }
        pub fn byte(&self, addr: usize) -> u8 {
            self.mem[&addr]
        }
    }

    impl GateMem for Fake {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            (0..len)
                .map(|i| self.mem.get(&(addr + i)).copied())
                .collect()
        }
        fn write(&mut self, addr: usize, bytes: &[u8]) -> bool {
            if !(0..bytes.len()).all(|i| self.mem.contains_key(&(addr + i))) {
                return false;
            }
            self.put(addr, bytes);
            self.writes += 1;
            true
        }
    }

    pub(crate) const PAD: usize = 0x10000;
    pub(crate) const LIST: usize = 0x20000;

    pub(crate) fn layout(count: u32) -> Layout {
        Layout {
            pad: PAD,
            actions_off: 0x10,
            scheme_off: 0x18,
            binding_off: 0x100,
            flags_off: 0x8,
            flag_bit: 2,
            count,
        }
    }

    /// Action `id` (index id+1) sits at LIST + 0x100 * (id + 1); its flags byte holds `flags[id]`.
    pub(crate) fn world(flags: &[u8]) -> Fake {
        let mut m = Fake::default();
        m.put(PAD + 0x10, &(LIST as u64).to_le_bytes());
        m.put(PAD + 0x18, &[3]);
        for (id, f) in flags.iter().enumerate() {
            m.put(PAD + 0x100 + 4 * id, &[(id + 1) as u8, 0, 1]);
            m.put(LIST + 0x100 * (id + 1) + 0x8, &[*f]);
        }
        m
    }

    pub(crate) fn resolver(actions: usize, scheme: u8, index: u16, bscheme: u8) -> usize {
        if actions == LIST && scheme == 3 && bscheme == 1 {
            LIST + 0x100 * index as usize
        } else {
            0
        }
    }

    pub(crate) fn flag(id: usize) -> usize {
        LIST + 0x100 * (id + 1) + 0x8
    }

    #[test]
    fn the_lock_clears_the_enable_bit_and_the_unlock_restores_it() {
        let mut m = world(&[0x03, 0x02, 0x0F]);
        let mut g = Gate::new(layout(3));
        let mut out = Vec::new();
        assert_eq!(g.step(&mut m, &resolver, true, &mut out), Status::Locked);
        assert_eq!(
            (m.byte(flag(0)), m.byte(flag(1)), m.byte(flag(2))),
            (0x01, 0x00, 0x0D)
        );
        assert!(out[0].contains("3 input action(s) found"), "{out:?}");
        assert_eq!(g.step(&mut m, &resolver, false, &mut out), Status::Unlocked);
        assert_eq!(
            (m.byte(flag(0)), m.byte(flag(1)), m.byte(flag(2))),
            (0x03, 0x02, 0x0F)
        );
        assert!(out
            .last()
            .unwrap()
            .contains("3 action(s) switched on again"));
        assert!(!g.locked());
    }

    #[test]
    fn an_action_the_title_had_switched_off_stays_off() {
        let mut m = world(&[0x01, 0x03]);
        let mut g = Gate::new(layout(2));
        let mut out = Vec::new();
        g.step(&mut m, &resolver, true, &mut out);
        g.step(&mut m, &resolver, false, &mut out);
        assert_eq!((m.byte(flag(0)), m.byte(flag(1))), (0x01, 0x03));
        assert!(out
            .last()
            .unwrap()
            .contains("1 action(s) switched on again"));
    }

    #[test]
    fn a_bit_the_title_sets_again_is_cleared_again_and_counted() {
        let mut m = world(&[0x02]);
        let mut g = Gate::new(layout(1));
        let mut out = Vec::new();
        g.step(&mut m, &resolver, true, &mut out);
        m.put(flag(0), &[0x02]);
        g.step(&mut m, &resolver, true, &mut out);
        assert_eq!(m.byte(flag(0)), 0x00);
        g.step(&mut m, &resolver, false, &mut out);
        assert_eq!(m.byte(flag(0)), 0x02);
        assert!(
            out.last().unwrap().contains("set a bit again 1 time(s)"),
            "{out:?}"
        );
    }

    #[test]
    fn a_steady_lock_writes_nothing() {
        let mut m = world(&[0x02, 0x02]);
        let mut g = Gate::new(layout(2));
        let mut out = Vec::new();
        g.step(&mut m, &resolver, true, &mut out);
        let before = m.writes;
        for _ in 0..10 {
            g.step(&mut m, &resolver, true, &mut out);
        }
        assert_eq!(m.writes, before);
    }

    #[test]
    fn without_a_control_object_nothing_is_written_and_it_is_said_once() {
        let mut m = Fake::default();
        let mut g = Gate::new(layout(5));
        let mut out = Vec::new();
        for _ in 0..3 {
            assert_eq!(
                g.step(&mut m, &resolver, true, &mut out),
                Status::Unavailable
            );
        }
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("no input action found"));
        assert_eq!(m.writes, 0);
        assert_eq!(g.step(&mut m, &resolver, false, &mut out), Status::Unlocked);
        assert_eq!(
            out.len(),
            1,
            "unlocking something never locked says nothing"
        );
    }

    #[test]
    fn unbound_actions_and_actions_the_title_cannot_find_are_skipped() {
        let mut m = world(&[0x02, 0x02, 0x02]);
        m.put(PAD + 0x100, &[0, 0, 1]); // id 0: no binding index
        m.put(PAD + 0x100 + 4 * 2, &[3, 0, 9]); // id 2: a binding scheme the lookup does not know
        let mut g = Gate::new(layout(3));
        let mut out = Vec::new();
        g.step(&mut m, &resolver, true, &mut out);
        assert!(out[0].contains("1 input action(s) found"), "{out:?}");
        assert_eq!(
            (m.byte(flag(0)), m.byte(flag(1)), m.byte(flag(2))),
            (0x02, 0x00, 0x02)
        );
    }

    #[test]
    fn moved_action_rows_are_found_again_after_a_refresh() {
        let moved = RefCell::new(false);
        let res = |actions: usize, scheme: u8, index: u16, bscheme: u8| {
            let base = resolver(actions, scheme, index, bscheme);
            if base != 0 && *moved.borrow() {
                base + 0x4000
            } else {
                base
            }
        };
        let mut m = world(&[0x02]);
        m.put(flag(0) + 0x4000, &[0x02]);
        let mut g = Gate::new(layout(1));
        let mut out = Vec::new();
        g.step(&mut m, &res, true, &mut out);
        assert_eq!(m.byte(flag(0)), 0x00);
        *moved.borrow_mut() = true;
        for _ in 0..REFRESH_STEPS {
            g.step(&mut m, &res, true, &mut out);
        }
        assert_eq!(m.byte(flag(0) + 0x4000), 0x00);
        g.step(&mut m, &res, false, &mut out);
        assert_eq!(m.byte(flag(0)), 0x02);
        assert_eq!(m.byte(flag(0) + 0x4000), 0x02);
    }

    #[test]
    fn the_layout_needs_its_entries_and_checks_the_bit() {
        let mut map: HashMap<String, usize> = Layout::NAMES
            .iter()
            .map(|n| ((*n).to_owned(), 0x10))
            .collect();
        let l = Layout::from_map(&map, 0x1000).unwrap();
        assert_eq!((l.pad, l.flag_bit, l.count), (0x1010, 2, 1024));
        map.insert("ACT_FLAG_BIT".into(), 3);
        assert!(Layout::from_map(&map, 0)
            .unwrap_err()
            .contains("single bit"));
        map.insert("ACT_FLAG_BIT".into(), 4);
        map.insert("ACT_COUNT".into(), 1_000_000);
        let l = Layout::from_map(&map, 0).unwrap();
        assert_eq!((l.flag_bit, l.count), (4, MAX_COUNT));
        map.remove("ACT_PAD");
        assert_eq!(
            Layout::from_map(&map, 0).unwrap_err(),
            "[layout] ACT_PAD is missing"
        );
    }
}
