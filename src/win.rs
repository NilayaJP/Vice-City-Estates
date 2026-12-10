//! The few Windows calls the mod needs, declared by hand (no dependencies).

use std::ffi::c_void;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, size: u32) -> u32;
    fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
    fn FlushInstructionCache(process: *mut c_void, addr: *const c_void, size: usize) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcessId() -> u32;
    fn QueryPerformanceCounter(out: *mut i64) -> i32;
    fn QueryPerformanceFrequency(out: *mut i64) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
}

pub fn thread_id() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetCurrentThreadId() }
}

pub fn qpc() -> i64 {
    let mut v = 0;
    // SAFETY: a valid out pointer.
    unsafe { QueryPerformanceCounter(&mut v) };
    v
}

pub fn qpc_frequency() -> i64 {
    let mut v = 1;
    // SAFETY: a valid out pointer.
    unsafe { QueryPerformanceFrequency(&mut v) };
    v.max(1)
}

/// Whether the key is down right now, system-wide: count it only while [`own_window_in_front`].
pub fn key_down(vk: i32) -> bool {
    // SAFETY: no pointers.
    unsafe { GetAsyncKeyState(vk) < 0 }
}

/// Whether the window in front belongs to this process (and not to a program the player
/// switched to: keys typed there must not reach the mod).
pub fn own_window_in_front() -> bool {
    let mut pid = 0u32;
    // SAFETY: a valid out pointer; for no foreground window the call leaves it 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    // SAFETY: no arguments.
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// The folder of this DLL, from an address inside it.
pub fn own_folder() -> Option<std::path::PathBuf> {
    const FROM_ADDRESS: u32 = 0x4 | 0x2; // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | UNCHANGED_REFCOUNT
    let mut module = std::ptr::null_mut();
    // SAFETY: the address is a function of this module; the out pointer is valid.
    let ok = unsafe { GetModuleHandleExW(FROM_ADDRESS, own_folder as *const c_void, &mut module) };
    if ok == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    // SAFETY: the buffer holds `buf.len()` units.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    path.parent().map(std::path::Path::to_path_buf)
}

#[repr(C)]
struct MemoryInfo {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn VirtualQuery(addr: *const c_void, info: *mut MemoryInfo, len: usize) -> usize;
}

fn query(addr: usize) -> Option<MemoryInfo> {
    let mut info = MemoryInfo {
        base: 0,
        allocation_base: 0,
        allocation_protect: 0,
        partition: 0,
        region_size: 0,
        state: 0,
        protect: 0,
        kind: 0,
    };
    // SAFETY: a valid out structure of the size passed.
    let n = unsafe {
        VirtualQuery(
            addr as *const c_void,
            &mut info,
            std::mem::size_of::<MemoryInfo>(),
        )
    };
    (n != 0).then_some(info)
}

const COMMITTED: u32 = 0x1000;
const READABLE: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80 | 0x10;
const EXECUTABLE: u32 = 0x10 | 0x20 | 0x40 | 0x80;

/// The game's image as mapped in this process: where it is, what build it is and which of its
/// pages are committed code (only those are ever read).
pub struct Image {
    pub base: usize,
    pub size: usize,
    pub timestamp: u32,
    /// (address, length) of each committed executable region.
    pub code: Vec<(usize, usize)>,
    /// (rva, size) of the exception directory (one entry per function).
    exception_table: (usize, usize),
}

/// Looks for a PE image mapped at `base` (None until the game has been mapped there).
pub fn image_at(base: usize) -> Option<Image> {
    let head = query(base)?;
    if head.state != COMMITTED || head.protect & READABLE == 0 || head.region_size < 0x1000 {
        return None;
    }
    let read_u32 = |at: usize| -> u32 {
        // SAFETY: inside the committed first page of the region just checked (offsets < 0x1000).
        unsafe { ((base + at) as *const u32).read_unaligned() }
    };
    if read_u32(0) & 0xFFFF != 0x5A4D {
        return None;
    }
    let nt = read_u32(0x3C) as usize;
    if nt > 0x800 || read_u32(nt) != 0x0000_4550 {
        return None;
    }
    let timestamp = read_u32(nt + 8);
    let size = read_u32(nt + 24 + 56) as usize;
    // Data directory 3 is the exception table (optional header 112 bytes in, 8 per entry).
    let exception_table = (
        read_u32(nt + 24 + 112 + 3 * 8) as usize,
        read_u32(nt + 24 + 112 + 3 * 8 + 4) as usize,
    );
    let mut code = Vec::new();
    let mut at = base;
    while at < base + size {
        let Some(r) = query(at) else { break };
        if r.region_size == 0 {
            break;
        }
        let end = (r.base + r.region_size).min(base + size);
        if r.state == COMMITTED && r.protect & EXECUTABLE != 0 && r.protect & 0x100 == 0 {
            code.push((r.base.max(base), end - r.base.max(base)));
        }
        at = r.base + r.region_size;
    }
    Some(Image {
        base,
        size,
        timestamp,
        code,
        exception_table,
    })
}

/// The committed, readable, non-executable private regions of the process (the heaps), as
/// (address, length). Used to look for objects by what they contain.
pub fn private_regions() -> Vec<(usize, usize)> {
    regions(0x20000)
}

/// What `VirtualQuery` says about an address: (base, size, state, protect, type).
pub fn region_info(addr: usize) -> Option<(usize, usize, u32, u32, u32)> {
    query(addr).map(|r| (r.base, r.region_size, r.state, r.protect, r.kind))
}

/// The committed, readable, non-executable regions of the given memory type (0x20000 private,
/// 0x40000 mapped, 0x1000000 image), as (address, length).
pub fn regions(kind: u32) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0x1_0000usize;
    while at < 0x7FFF_FFFF_0000 {
        let Some(r) = query(at) else {
            break;
        };
        if r.region_size == 0 {
            break;
        }
        if r.state == COMMITTED
            && r.kind == kind
            && r.protect & READABLE != 0
            && (r.protect & EXECUTABLE == 0 || kind == 0x100_0000)
            && r.protect & 0x101 == 0
        {
            out.push((r.base, r.region_size));
        }
        at = r.base + r.region_size;
    }
    out
}

/// Reads a `T` from game memory if (and only if) the whole range is committed and readable.
pub fn read<T: Copy>(addr: usize) -> Option<T> {
    if addr < 0x1_0000 || !readable(addr, std::mem::size_of::<T>()) {
        return None;
    }
    // SAFETY: the range was just checked to be committed and readable.
    Some(unsafe { (addr as *const T).read_unaligned() })
}

/// Copies `len` bytes of game memory if (and only if) the whole range is committed and readable.
pub fn read_bytes(addr: usize, len: usize) -> Option<Vec<u8>> {
    if addr < 0x1_0000 || !readable(addr, len) {
        return None;
    }
    let mut out = vec![0u8; len];
    // SAFETY: the range was just checked to be committed and readable.
    unsafe { std::ptr::copy_nonoverlapping(addr as *const u8, out.as_mut_ptr(), len) };
    Some(out)
}

/// Whether `addr..addr+len` is committed, readable memory.
pub fn readable(addr: usize, len: usize) -> bool {
    // A range that wraps around the address space is never readable (an unchecked sum let the
    // all-ones address through once and crashed the game).
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    let mut at = addr;
    while at < end {
        match query(at) {
            Some(r)
                if r.state == COMMITTED
                    && r.protect & READABLE != 0
                    && r.protect & 0x101 == 0
                    && r.region_size > 0 =>
            {
                match r.base.checked_add(r.region_size) {
                    Some(next) if next > at => at = next,
                    _ => return false,
                }
            }
            _ => return false,
        }
    }
    true
}

/// Writes a `T` into game memory if (and only if) the whole range is committed, readable and
/// writable data (never code, never guard pages).
pub fn write<T: Copy>(addr: usize, value: T) -> bool {
    const WRITABLE: u32 = 0x04 | 0x08;
    let len = std::mem::size_of::<T>();
    if addr < 0x1_0000 || !readable(addr, len) {
        return false;
    }
    let mut at = addr;
    while at < addr + len {
        match query(at) {
            Some(r) if r.protect & WRITABLE != 0 && r.region_size > 0 => {
                at = r.base + r.region_size;
            }
            _ => return false,
        }
    }
    // SAFETY: the range was just checked to be committed, readable and writable data.
    unsafe { (addr as *mut T).write_unaligned(value) };
    true
}

impl Image {
    /// The start address of every function the exception table lists.
    pub fn function_starts(&self) -> Vec<usize> {
        let (rva, bytes) = self.exception_table;
        if rva == 0 || rva + bytes > self.size || !readable(self.base + rva, bytes) {
            return Vec::new();
        }
        // SAFETY: the range was just checked to be committed and readable.
        let table = unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, bytes) };
        table
            .chunks_exact(12)
            .map(|e| u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize)
            .filter(|begin| *begin != 0 && *begin < self.size)
            .map(|begin| self.base + begin)
            .collect()
    }

    /// Up to `len` bytes of code at `addr` (fewer at the end of a code region); `None` if `addr`
    /// is not in committed code.
    pub fn code_at(&self, addr: usize, len: usize) -> Option<&'static [u8]> {
        let (start, size) = *self
            .code
            .iter()
            .find(|(start, size)| (*start..*start + *size).contains(&addr))?;
        let n = len.min(start + size - addr);
        // SAFETY: inside a committed executable region of the mapped image.
        Some(unsafe { std::slice::from_raw_parts(addr as *const u8, n) })
    }

    /// The bytes of executable region `i`.
    pub fn code_bytes(&self, i: usize) -> &'static [u8] {
        let (addr, len) = self.code[i];
        // SAFETY: a committed executable region of the mapped image (checked with VirtualQuery).
        unsafe { std::slice::from_raw_parts(addr as *const u8, len) }
    }
}

/// Writes `bytes` over code at `addr` (makes the page writable for the moment).
///
/// # Safety
/// `addr..addr+bytes.len()` must be code in this process that nothing is executing right now.
pub unsafe fn write_code(addr: usize, bytes: &[u8]) -> bool {
    let mut old = 0u32;
    if VirtualProtect(addr as *mut c_void, bytes.len(), 0x40, &mut old) == 0 {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
    let mut ignore = 0u32;
    VirtualProtect(addr as *mut c_void, bytes.len(), old, &mut ignore);
    FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, bytes.len());
    true
}

#[cfg(test)]
mod readable_tests {
    use super::*;

    #[test]
    fn a_range_that_wraps_or_reaches_past_the_address_space_is_not_readable() {
        assert!(!readable(usize::MAX, 8));
        assert!(!readable(usize::MAX - 3, 8));
        assert!(!readable(usize::MAX, 0) || read_bytes(usize::MAX, 8).is_none());
        assert_eq!(read_bytes(usize::MAX, 8), None);
        assert_eq!(read_bytes(0xFFFF_FFFF_FFFF_FFF0, 0x20), None);
    }

    #[test]
    fn memory_of_this_process_is_readable() {
        let data = [1u8, 2, 3, 4];
        assert!(readable(data.as_ptr() as usize, data.len()));
        assert_eq!(read_bytes(data.as_ptr() as usize, 4), Some(data.to_vec()));
    }
}
