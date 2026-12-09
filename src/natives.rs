//! Calling the game's script commands without a stored address.
//!
//! Every script command is a handler `void h(Ctx*)`; the context holds the argument cells, the
//! result cells and their counts. A handler starts by checking the argument count (`cmp dword
//! [rcx+0x10], 0`); a negative count makes it store its own 64-bit id instead of running, so the
//! id sits in the code as a `movabs` at the branch target. The mod reads that id from the code
//! (it never calls a handler to learn it), builds a table id -> function once and looks commands
//! up by id. Only ids are kept in the private settings file; no address is stored anywhere.

use std::collections::HashMap;

/// Most argument cells one call can pass.
pub const MAX_ARGS: usize = 32;
/// Result cells of one call (the buffer is always this long, zeroed).
pub const MAX_RESULT: usize = 8;
/// How many bytes of a function to read to decode it.
pub const DECODE_WINDOW: usize = 192;

/// The id a command handler stores for a negative argument count, read from its code.
///
/// `code` starts at the function. `None` if it is not a handler.
pub fn decode_handler(code: &[u8]) -> Option<u64> {
    let head = &code[..code.len().min(64 + 4)];
    let i = head
        .windows(4)
        .position(|w| w == [0x83, 0x79, 0x10, 0x00])?;
    let j = i + 4;
    // `js` follows the compare, possibly after one 3-byte `mov`.
    for k in [j, j + 3] {
        let target = match (code.get(k)?, code.get(k + 1)?) {
            (0x78, rel) => k as isize + 2 + *rel as i8 as isize,
            (0x0F, 0x88) => {
                let b = code.get(k + 2..k + 6)?;
                k as isize + 6 + i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as isize
            }
            _ => continue,
        };
        let target = usize::try_from(target).ok()?;
        let site = code.get(target..(target + 40).min(code.len()))?;
        for (p, w) in site.windows(2).enumerate() {
            if (w[0] == 0x48 || w[0] == 0x49) && (0xB8..=0xBF).contains(&w[1]) {
                let b = site.get(p + 2..p + 10)?;
                return Some(u64::from_le_bytes([
                    b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                ]));
            }
        }
        return None;
    }
    None
}

/// What the table says about an id.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup {
    Found(usize),
    Missing,
    /// Two functions claim the id: it is not used.
    Ambiguous,
}

/// id -> the function(s) that store it.
#[derive(Default)]
pub struct Index {
    by_id: HashMap<u64, Vec<usize>>,
    pub functions: usize,
}

impl Index {
    /// Decodes each function (`code_at` gives its first bytes and its address) and keeps the ids.
    pub fn build<I>(functions: I) -> Index
    where
        I: IntoIterator<Item = (usize, &'static [u8])>,
    {
        let mut index = Index::default();
        for (addr, code) in functions {
            index.functions += 1;
            if let Some(id) = decode_handler(code) {
                index.by_id.entry(id).or_default().push(addr);
            }
        }
        index
    }

    pub fn handlers(&self) -> usize {
        self.by_id.len()
    }

    pub fn lookup(&self, id: u64) -> Lookup {
        match self.by_id.get(&id).map(Vec::as_slice) {
            None | Some([]) => Lookup::Missing,
            Some([one]) => Lookup::Found(*one),
            Some(_) => Lookup::Ambiguous,
        }
    }
}

/// The game's 16-byte handle of an entity, as its commands take and return it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Handle(pub [u64; 2]);

/// The argument cells of one call.
#[repr(C, align(16))]
#[derive(Clone)]
pub struct Args {
    cells: [u64; MAX_ARGS],
    len: usize,
}

impl Default for Args {
    fn default() -> Self {
        Self::new()
    }
}

impl Args {
    pub const fn new() -> Self {
        Self {
            cells: [0; MAX_ARGS],
            len: 0,
        }
    }

    #[cfg(test)]
    pub fn cells(&self) -> &[u64] {
        &self.cells[..self.len]
    }

    fn push(&mut self, v: &[u64]) -> &mut Self {
        assert!(self.len + v.len() <= MAX_ARGS, "too many command arguments");
        self.cells[self.len..self.len + v.len()].copy_from_slice(v);
        self.len += v.len();
        self
    }

    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.push(&[v as u64])
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.push(&[v as u64])
    }

    pub fn handle(&mut self, h: Handle) -> &mut Self {
        self.push(&h.0)
    }

    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.push(&[u64::from(v.to_bits())])
    }

    /// Three floats packed into two cells.
    pub fn vec3(&mut self, v: [f32; 3]) -> &mut Self {
        self.push(&[
            u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32,
            u64::from(v[2].to_bits()),
        ])
    }

    /// A pointer to a buffer the command writes to (it must stay valid during the call).
    pub fn ptr<T>(&mut self, p: *mut T) -> &mut Self {
        self.push(&[p as usize as u64])
    }
}

/// The result cells of one call.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Results(pub [u64; MAX_RESULT]);

impl Results {
    pub fn u32(&self) -> u32 {
        self.0[0] as u32
    }

    pub fn bool(&self) -> bool {
        self.0[0] as u32 != 0
    }

    pub fn handle(&self) -> Handle {
        Handle([self.0[0], self.0[1]])
    }

    /// Three floats packed into two cells.
    pub fn vec3(&self) -> [f32; 3] {
        let (a, b) = (self.0[0], self.0[1]);
        [
            f32::from_bits(a as u32),
            f32::from_bits((a >> 32) as u32),
            f32::from_bits(b as u32),
        ]
    }
}

#[repr(C)]
struct Context {
    args: *mut u64,
    result: *mut u64,
    arg_count: u32,
    result_count: u32,
}

/// Calls the handler at `handler`; `result_slots` is what the command returns.
///
/// The handler gets its own copy of the arguments (it may write through the pointer).
///
/// # Safety
/// `handler` must be a script command handler of this build, `args` must be what the command
/// expects, and the call must happen where the game allows script calls (inside the frame hook).
pub unsafe fn invoke(handler: usize, args: &Args, result_slots: u32) -> Results {
    let mut cells = args.clone();
    let mut results = Results::default();
    let mut ctx = Context {
        args: cells.cells.as_mut_ptr(),
        result: results.0.as_mut_ptr(),
        arg_count: args.len as u32,
        result_count: result_slots.min(MAX_RESULT as u32),
    };
    let f: unsafe extern "system" fn(*mut Context) = std::mem::transmute(handler);
    f(&mut ctx);
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handler as the game builds them: count check, result store, and the id at the branch
    /// target (`js` at offset 4 jumps over the body).
    fn handler_code(id: u64, with_mov: bool) -> Vec<u8> {
        let mut c = vec![0x48, 0x89, 0xce]; // mov rsi, rcx (filler before the compare)
        c.extend([0x83, 0x79, 0x10, 0x00]); // cmp dword [rcx+0x10], 0
        if with_mov {
            c.extend([0x48, 0x89, 0xce]); // one 3-byte mov before the branch
        }
        let body = [0x90u8; 5];
        c.extend([0x78, body.len() as u8]); // js +5
        c.extend(body);
        c.extend([0x48, 0xB9]); // movabs rcx, id
        c.extend(id.to_le_bytes());
        c.extend([0xC3]);
        c
    }

    #[test]
    fn reads_the_id_of_a_handler() {
        assert_eq!(
            decode_handler(&handler_code(0x1122_3344_5566_7788, false)),
            Some(0x1122_3344_5566_7788)
        );
        assert_eq!(
            decode_handler(&handler_code(0x0123_4567_89AB_CDEF, true)),
            Some(0x0123_4567_89AB_CDEF)
        );
    }

    #[test]
    fn far_branches_and_other_functions() {
        // js rel32 (0F 88)
        let mut c = vec![0x83, 0x79, 0x10, 0x00, 0x0F, 0x88, 0x04, 0x00, 0x00, 0x00];
        c.extend([0x90; 4]);
        c.extend([0x49, 0xBA]); // movabs r10, id
        c.extend(7u64.to_le_bytes());
        assert_eq!(decode_handler(&c), Some(7));
        // not a handler: no count check, or a branch that is not a js
        assert_eq!(decode_handler(&[0x48, 0x83, 0xEC, 0x28, 0xC3]), None);
        assert_eq!(
            decode_handler(&[0x83, 0x79, 0x10, 0x00, 0x74, 0x02, 0x90, 0x90]),
            None
        );
        // truncated code never panics
        assert_eq!(decode_handler(&[0x83, 0x79, 0x10, 0x00, 0x78]), None);
        assert_eq!(decode_handler(&[]), None);
    }

    #[test]
    fn the_index_finds_unique_ids_and_refuses_doubles() {
        let a: &'static [u8] = Box::leak(handler_code(1, false).into_boxed_slice());
        let b: &'static [u8] = Box::leak(handler_code(2, true).into_boxed_slice());
        let c: &'static [u8] = Box::leak(handler_code(2, false).into_boxed_slice());
        let junk: &'static [u8] = &[0xC3];
        let index = Index::build([(0x100, a), (0x200, b), (0x300, c), (0x400, junk)]);
        assert_eq!((index.functions, index.handlers()), (4, 2));
        assert_eq!(index.lookup(1), Lookup::Found(0x100));
        assert_eq!(index.lookup(2), Lookup::Ambiguous);
        assert_eq!(index.lookup(3), Lookup::Missing);
    }

    /// A stand-in handler that follows the same context layout: writes args[0] + args[1] as the
    /// result and the argument count as the second result cell.
    unsafe extern "system" fn add_handler(ctx: *mut Context) {
        let c = &*ctx;
        *c.result = *c.args + *c.args.add(1);
        *c.result.add(1) = c.arg_count as u64;
        // a handler may scribble over its arguments
        *c.args = 0xDEAD;
    }

    #[test]
    fn invoke_passes_cells_and_returns_results() {
        let mut args = Args::new();
        args.u32(40).u32(2);
        let r = unsafe { invoke(add_handler as *const () as usize, &args, 2) };
        assert_eq!(r.0[0], 42);
        assert_eq!(r.0[1], 2);
        assert_eq!(
            args.cells(),
            &[40, 2],
            "the caller's cells stay as they were"
        );
    }

    #[test]
    fn handles_and_vectors_round_trip() {
        let mut args = Args::new();
        args.handle(Handle([5, 6])).bool(false);
        assert_eq!(args.cells(), &[5, 6, 0]);
        let r = Results([
            1.5f32.to_bits() as u64 | (2.5f32.to_bits() as u64) << 32,
            3.5f32.to_bits() as u64,
            0,
            0,
            0,
            0,
            0,
            0,
        ]);
        assert_eq!(r.vec3(), [1.5, 2.5, 3.5]);
        assert_eq!(r.handle(), Handle([r.0[0], r.0[1]]));
    }
}
