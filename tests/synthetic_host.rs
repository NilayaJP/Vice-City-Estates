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
/// A fake script command handler, and the id it stores for a negative argument count.
const COMMAND: usize = 0x5000;
const COMMAND_ID: u64 = 0x1122_3344_5566_7788;
/// The fake exception table: one entry per function.
const TABLE: usize = 0x6000;
/// A fake function that reads a global through a rip-relative operand (COUNTER is the global).
const FINDER: usize = 0x7000;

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
        // a script command handler: cmp dword [rcx+0x10],0; js id; result[0] = 11; ret;
        // id: movabs rax,ID; mov rdx,[rcx]; mov [rdx],rax; ret
        let mut command = vec![0x83, 0x79, 0x10, 0x00, 0x78, 0x0B];
        command.extend([0x48, 0x8B, 0x41, 0x08, 0xC7, 0x00, 11, 0, 0, 0, 0xC3]);
        command.extend([0x48, 0xB8]);
        command.extend(COMMAND_ID.to_le_bytes());
        command.extend([0x48, 0x8B, 0x11, 0x48, 0x89, 0x02, 0xC3]);
        put(COMMAND, &command);
        // finder: test cl,cl; jnz +8; mov rax,[rip+COUNTER]; ret
        put(FINDER, &[0x84, 0xC9, 0x75, 0x08, 0x48, 0x8B, 0x05]);
        put(
            FINDER + 7,
            &((COUNTER as i32) - (FINDER as i32 + 11)).to_le_bytes(),
        );
        put(FINDER + 11, &[0xC3]);
        // exception table (data directory 3): the command, and the update stub as noise
        for (i, begin) in [COMMAND, STUB, HANDLER].iter().enumerate() {
            put(TABLE + i * 12, &(*begin as u32).to_le_bytes());
        }
        put(0x80 + 24 + 112 + 3 * 8, &(TABLE as u32).to_le_bytes());
        put(0x80 + 24 + 112 + 3 * 8 + 4, &36u32.to_le_bytes());
        base
    }
}

fn setup(name: &str, base: *mut u8, config_timestamp: u32, patch: &str) -> PathBuf {
    setup_with(name, base, config_timestamp, patch, "")
}

fn setup_with(
    name: &str,
    base: *mut u8,
    config_timestamp: u32,
    patch: &str,
    extra: &str,
) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("estates-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(dll_path(), dir.join("estates.dll")).expect("run cargo build first");
    let ini = format!(
        "[game]\nbase = {:x}\ntimestamp = {:x}\nsize = {:x}\n[frame]\nanchor = BA 78 56 34 12\n\
         target = 48 83 EC 28 E8 ?? ?? ?? ?? B0 01 48 83 C4 28 C3\nwindow = 64\npatch = {patch}\n",
        base as usize, config_timestamp, SIZE
    );
    std::fs::write(dir.join("estates.private.ini"), ini + extra).unwrap();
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

#[test]
fn finds_script_commands_by_their_id_and_keeps_the_frame_running() {
    let base = fake_image(0xABCD_0004);
    let ini = format!(
        "[natives]\nPLAYER_PED_ID = {COMMAND_ID:X}\nGET_CLOCK_HOURS = 00000000DEADBEEF\n[run2]\nenabled = on\n"
    );
    let dir = setup_with("natives", base, 0xABCD_0004, "on", &ini);
    load(&dir);
    let log = wait_for(&dir, "run2:");
    assert!(
        log.contains("3 functions in the exception table, 1 script command ids"),
        "{log}"
    );
    assert!(log.contains("PLAYER_PED_ID at rva 0x5000"), "{log}");
    assert!(log.contains("GET_CLOCK_HOURS not found"), "{log}");
    assert!(
        log.contains("run2: loaded") && log.contains("(1 of 8 commands found)"),
        "{log}"
    );
    // the frame hook runs the experiments' per-frame step (no key is down) and the original
    for _ in 0..3 {
        assert_eq!(call_stub(base), 1);
    }
    assert_eq!(counter(base), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finds_functions_by_their_bytes_and_globals_through_them() {
    let base = fake_image(0xABCD_0005);
    let ini = "[funcs]\nFINDER = 84 C9 75 08 48 8B 05 ?? ?? ?? ?? C3\nTWICE = C3\nPICKED = C3 @ 700B\nNOPE = DE AD BE EF 01\n\
               [globals]\nPED = FINDER, 7, B\nLOST = NOPE, 7, B\n[run3]\nenabled = on\n";
    let dir = setup_with("funcs", base, 0xABCD_0005, "on", ini);
    load(&dir);
    let log = wait_for(&dir, "run3: ");
    assert!(log.contains("funcs: FINDER at rva 0x7000"), "{log}");
    assert!(
        log.contains("funcs: TWICE matches more than once: not used"),
        "{log}"
    );
    assert!(log.contains("funcs: NOPE not found"), "{log}");
    assert!(
        log.contains("funcs: PICKED at rva 0x700b (one of"),
        "a hint picks among several matches: {log}"
    );
    assert!(
        log.contains("globals: PED at rva 0x4000"),
        "the global is the counter: {log}"
    );
    assert!(
        log.contains("globals: LOST cannot be read from NOPE"),
        "{log}"
    );
    assert!(
        log.contains("run3: global LOCAL_PLAYER_PED is missing: no cash experiments"),
        "{log}"
    );
    let log = wait_for(&dir, "patched");
    assert!(
        log.contains("patched"),
        "the probe still runs without the cash layer: {log}"
    );
    for _ in 0..2 {
        assert_eq!(call_stub(base), 1);
    }
    assert_eq!(counter(base), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run4_reports_what_it_has_and_what_is_missing_and_keeps_the_frame_running() {
    let base = fake_image(0xABCD_0006);
    let finder = "84 C9 75 08 48 8B 05 ?? ?? ?? ?? C3";
    let ini = format!(
        "[natives]\nPLAYER_PED_ID = {COMMAND_ID:X}\n[funcs]\nSCRIPT_HANDLE_TO_ENTITY = {finder}\nUI_SHOW_TEXT = {finder}\n\
         [globals]\nUI_QUEUE = SCRIPT_HANDLE_TO_ENTITY, 7, B\n[layout]\nENTITY_ARCHETYPE = 20\n[run4]\nenabled = on\n"
    );
    let dir = setup_with("run4", base, 0xABCD_0006, "on", &ini);
    load(&dir);
    let log = wait_for(&dir, "run4: entity");
    assert!(
        log.contains("run4: not in [natives]: GET_PLAYER_VEHICLE"),
        "{log}"
    );
    assert!(
        log.contains("run4: entity lookup ready, notice ready, model layout missing"),
        "{log}"
    );
    let log = wait_for(&dir, "patched");
    assert!(log.contains("run4: NumPad 4 reads the vehicle"), "{log}");
    assert!(log.contains("patched"), "{log}");
    for _ in 0..2 {
        assert_eq!(call_stub(base), 1);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
