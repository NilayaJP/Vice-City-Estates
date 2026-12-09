//! Vice City Estates: a real-estate mod for the larp mod loader.
//!
//! One self-contained DLL for the `mods\` folder. The community loader only loads it, so the mod
//! finds what it needs in the game's image itself (byte patterns kept in a private file next to
//! the DLL; nothing about the game is stored in this repository).
//!
//! This version is the measurement probe (see `probe.rs`): it reads and logs, and changes one
//! 14-byte stub only when the private file says `patch = on`. With `[run2] enabled = on` it also
//! finds the game's script commands by id (`natives.rs`) and offers three supervised
//! experiments on F6, F7 and F8 (`run2.rs`).

mod config;
mod native_game;
mod natives;
mod probe;
mod run2;
mod scan;
mod win;

use std::ffi::c_void;
use std::io::Write;
use std::time::{Duration, Instant};

const CONFIG_FILE: &str = "estates.private.ini";
const LOG_FILE: &str = "estates-probe.log";
const REPORT_EVERY: Duration = Duration::from_secs(5);
const KEYS: [(i32, &str); 4] = [(0x78, "F9"), (0x79, "F10"), (0x7A, "F11"), (0x7B, "F12")];

/// DLL entry: only starts the worker thread (nothing else may run under the loader lock).
///
/// # Safety
/// Called by the Windows loader.
#[no_mangle]
pub unsafe extern "system" fn DllMain(
    _module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == 1 {
        let _ = std::thread::Builder::new()
            .name("estates".into())
            .spawn(|| {
                let _ = std::panic::catch_unwind(run);
            });
    }
    1
}

struct Log {
    file: std::fs::File,
    start: Instant,
}

impl Log {
    fn line(&mut self, text: &str) {
        let _ = writeln!(
            self.file,
            "{:9.3} {text}",
            self.start.elapsed().as_secs_f64()
        );
        let _ = self.file.flush();
    }
}

fn run() {
    let Some(folder) = win::own_folder() else {
        return;
    };
    let Ok(file) = std::fs::File::create(folder.join(LOG_FILE)) else {
        return;
    };
    let mut log = Log {
        file,
        start: Instant::now(),
    };
    log.line(&format!(
        "estates probe {} started",
        env!("CARGO_PKG_VERSION")
    ));
    let Ok(text) = std::fs::read_to_string(folder.join(CONFIG_FILE)) else {
        log.line(&format!("no {CONFIG_FILE} next to the DLL: idle"));
        return;
    };
    let cfg = config::parse(&text);
    for n in &cfg.notes {
        log.line(&format!("config: {n}"));
    }
    let (Some(game), Some(frame)) = (cfg.game, cfg.frame) else {
        log.line("config has no [game] or no [frame] section: idle");
        return;
    };
    let (Some(anchor), Some(target)) = (frame.anchor, frame.target) else {
        log.line("config [frame] needs anchor and target: idle");
        return;
    };

    // Wait for the game image to be mapped (the proxy loads this DLL before the game starts).
    let image = loop {
        if let Some(img) = win::image_at(game.base) {
            break img;
        }
        if log.start.elapsed() > Duration::from_secs(180) {
            log.line("the game image was not mapped within 180 s: idle");
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    log.line(&format!(
        "game image found: size {:#x} timestamp {:#x}, {} code region(s)",
        image.size,
        image.timestamp,
        image.code.len()
    ));
    if game.timestamp.is_some_and(|t| t != image.timestamp)
        || game.size.is_some_and(|s| s as usize != image.size)
    {
        log.line("this is not the build the config is for: idle (nothing is changed)");
        return;
    }

    let mut found = None;
    for i in 0..image.code.len() {
        let bytes = image.code_bytes(i);
        match scan::find_by_anchor(bytes, &anchor, &target, frame.window) {
            Ok(at) => {
                if found.is_some() {
                    log.line("the update function was found in two code regions: idle");
                    return;
                }
                found = Some((image.code[i].0 + at, bytes, at));
            }
            Err(scan::FindError::NoAnchor) => {}
            Err(e) => {
                log.line(&format!("update function search: {e:?}: idle"));
                return;
            }
        }
    }
    let Some((addr, bytes, at)) = found else {
        log.line("update function search: anchor not found in any code region: idle");
        return;
    };
    let Some(handler) = scan::call_target(bytes, at + 4).map(|t| addr - at + t) else {
        log.line("the update function has no call where expected: idle");
        return;
    };
    log.line(&format!(
        "update function found (rva {:#x}), its handler at rva {:#x}",
        addr - image.base,
        handler - image.base
    ));

    let handlers = find_commands(&mut log, &image, &cfg.natives);
    let frequency = win::qpc_frequency();
    if !frame.patch {
        log.line("patch = off: nothing changed, probe ends");
        return;
    }
    probe::init(frequency, handler);
    if cfg.run2 {
        log.line(&format!(
            "run2: F6 reads player and clock, F7 skips one hour, F8 requests an autosave ({} of {} commands found)",
            handlers.len(),
            run2::ALL_COMMANDS.len()
        ));
        native_game::start(native_game::NativeGame::new(handlers));
    }
    let jump = scan::jump_absolute(probe::frame_hook as *const () as usize as u64);
    // SAFETY: the 16-byte function was matched byte for byte; the jump is 14 bytes inside it.
    if !unsafe { win::write_code(addr, &jump) } {
        log.line("could not make the code writable: nothing changed");
        return;
    }
    log.line("patched: the update now passes through the probe");
    report(&mut log, frequency);
}

/// Builds the id table from the game's exception table and looks up the configured commands.
fn find_commands(
    log: &mut Log,
    image: &win::Image,
    wanted: &[(String, u64)],
) -> std::collections::HashMap<String, usize> {
    let mut found = std::collections::HashMap::new();
    if wanted.is_empty() {
        return found;
    }
    let started = Instant::now();
    let starts = image.function_starts();
    let index = natives::Index::build(
        starts
            .iter()
            .filter_map(|&at| image.code_at(at, natives::DECODE_WINDOW).map(|code| (at, code))),
    );
    log.line(&format!(
        "natives: {} functions in the exception table, {} script command ids read in {} ms",
        index.functions,
        index.handlers(),
        started.elapsed().as_millis()
    ));
    for (name, id) in wanted {
        match index.lookup(*id) {
            natives::Lookup::Found(at) => {
                log.line(&format!("natives: {name} at rva {:#x}", at - image.base));
                found.insert(name.clone(), at);
            }
            natives::Lookup::Missing => log.line(&format!("natives: {name} not found")),
            natives::Lookup::Ambiguous => {
                log.line(&format!("natives: {name} found twice: not used"))
            }
        }
    }
    found
}

fn report(log: &mut Log, frequency: i64) {
    let mut last_report = Instant::now();
    let mut held = [false; KEYS.len()];
    loop {
        std::thread::sleep(Duration::from_millis(50));
        for line in native_game::take_log() {
            log.line(&line);
        }
        for (i, (vk, name)) in KEYS.iter().enumerate() {
            let down = win::key_down(*vk);
            if down && !held[i] {
                log.line(&format!(
                    "MARK {name} (calls so far {})",
                    probe::total_calls()
                ));
            }
            held[i] = down;
        }
        if last_report.elapsed() >= REPORT_EVERY {
            let seconds = last_report.elapsed().as_secs_f64();
            last_report = Instant::now();
            let interval = probe::take();
            log.line(&probe::describe(&interval, seconds, frequency));
        }
    }
}
