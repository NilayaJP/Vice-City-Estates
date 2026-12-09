//! Loads the built DLL into this process next to a fake game image and checks that it finds the
//! update function by pattern, patches it, keeps calling the original handler, and refuses a
//! build it was not configured for. No real game is involved.
//!
//! Run `cargo build` first (the DLL must exist in target/debug).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn VirtualAlloc(addr: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut u8;
}

const SIZE: usize = 0x10000;
const STUB: usize = 0x2000;
const HANDLER: usize = 0x3000;
const COUNTER: usize = 0x4000;

fn dll_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.parent().unwrap().parent().unwrap().join("estates.dll")
}

/// A fake image: PE header, the anchor and lea, the 16-byte update stub, its handler, a counter.
fn fake_image(timestamp: u32) -> *mut u8 {
    // SAFETY: a fresh allocation of SIZE bytes, written only inside it.
    unsafe {
        let base = VirtualAlloc(std::ptr::null_mut(), SIZE, 0x3000, 0x40);
        assert!(!base.is_null());
        let put = |at: usize, bytes: &[u8]| {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(at), bytes.len())
        };
        put(0, b"MZ");
        put(0x3C, &0x80u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x80 + 8, &timestamp.to_le_bytes());
        put(0x80 + 24 + 56, &(SIZE as u32).to_le_bytes());
        // lea rcx,[rip+stub]; mov edx,0x12345678 (the anchor)
        put(0x1000, &[0x48, 0x8D, 0x0D]);
        put(0x1003, &((STUB as i32) - (0x1000 + 7)).to_le_bytes());
        put(0x1010, &[0xBA, 0x78, 0x56, 0x34, 0x12]);
        // stub: sub rsp,28h; call handler; mov al,1; add rsp,28h; ret
        put(STUB, &[0x48, 0x83, 0xEC, 0x28, 0xE8]);
        put(
            STUB + 5,
            &((HANDLER as i32) - (STUB as i32 + 9)).to_le_bytes(),
        );
        put(STUB + 9, &[0xB0, 0x01, 0x48, 0x83, 0xC4, 0x28, 0xC3]);
        // handler: mov eax,[rip+counter]; inc eax; mov [rip+counter],eax; ret
        put(HANDLER, &[0x8B, 0x05]);
        put(
            HANDLER + 2,
            &((COUNTER as i32) - (HANDLER as i32 + 6)).to_le_bytes(),
        );
        put(HANDLER + 6, &[0xFF, 0xC0, 0x89, 0x05]);
        put(
            HANDLER + 10,
            &((COUNTER as i32) - (HANDLER as i32 + 14)).to_le_bytes(),
        );
        put(HANDLER + 14, &[0xC3]);
        base
    }
}

fn setup(name: &str, base: *mut u8, config_timestamp: u32, patch: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("estates-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(dll_path(), dir.join("estates.dll")).expect("run cargo build first");
    let ini = format!(
        "[game]\nbase = {:x}\ntimestamp = {:x}\nsize = {:x}\n[frame]\nanchor = BA 78 56 34 12\n\
         target = 48 83 EC 28 E8 ?? ?? ?? ?? B0 01 48 83 C4 28 C3\nwindow = 64\npatch = {patch}\n",
        base as usize, config_timestamp, SIZE
    );
    std::fs::write(dir.join("estates.private.ini"), ini).unwrap();
    dir
}

fn load(dir: &Path) {
    let wide: Vec<u16> = dir
        .join("estates.dll")
        .to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: a NUL-terminated path to the DLL under test.
    assert!(!unsafe { LoadLibraryW(wide.as_ptr()) }.is_null());
}

fn wait_for(dir: &Path, needle: &str) -> String {
    let start = Instant::now();
    loop {
        let log = std::fs::read_to_string(dir.join("estates-probe.log")).unwrap_or_default();
        if log.contains(needle) || start.elapsed() > Duration::from_secs(10) {
            return log;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn counter(base: *mut u8) -> u32 {
    // SAFETY: inside the fake image.
    unsafe { (base.add(COUNTER) as *const u32).read_volatile() }
}

fn call_stub(base: *mut u8) -> u8 {
    // SAFETY: the fake stub is real machine code in executable memory.
    unsafe {
        let f: unsafe extern "system" fn(usize, usize, usize, usize) -> u8 =
            std::mem::transmute(base.add(STUB));
        f(1, 2, 3, 4)
    }
}

#[test]
fn patches_the_update_and_still_runs_the_original() {
    let base = fake_image(0xABCD_0001);
    assert_eq!(call_stub(base), 1);
    assert_eq!(counter(base), 1); // unpatched: the handler ran once
    let dir = setup("patch", base, 0xABCD_0001, "on");
    load(&dir);
    let log = wait_for(&dir, "patched");
    assert!(log.contains("update function found"), "{log}");
    assert!(log.contains("patched"), "{log}");
    for _ in 0..3 {
        assert_eq!(call_stub(base), 1);
    }
    assert_eq!(counter(base), 4); // the handler still ran for each call
    let log = wait_for(&dir, "calls=3");
    assert!(log.contains("TICK"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn patch_off_only_finds_the_function() {
    let base = fake_image(0xABCD_0002);
    let dir = setup("off", base, 0xABCD_0002, "off");
    load(&dir);
    let log = wait_for(&dir, "probe ends");
    assert!(
        log.contains("update function found") && log.contains("nothing changed"),
        "{log}"
    );
    call_stub(base);
    assert_eq!(counter(base), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_build_is_left_alone() {
    let base = fake_image(0xABCD_0003);
    let dir = setup("other", base, 0x1111_1111, "on");
    load(&dir);
    let log = wait_for(&dir, "not the build");
    assert!(log.contains("not the build"), "{log}");
    assert!(!log.contains("patched"), "{log}");
    call_stub(base);
    assert_eq!(counter(base), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_config_it_is_idle() {
    let dir = std::env::temp_dir().join(format!("estates-test-idle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(dll_path(), dir.join("estates.dll")).expect("run cargo build first");
    load(&dir);
    let log = wait_for(&dir, "idle");
    assert!(log.contains("idle"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}
