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

#[allow(dead_code)] // not wired to the game yet: tested offline first
mod canvas;
mod config;
mod core;
mod estates;
#[allow(dead_code)] // not wired to the game yet: tested offline first
mod fleet;
mod gate;
#[allow(dead_code)] // not wired to the game yet: tested offline first
mod gfx;
mod inventory;
mod livetest;
#[allow(dead_code)] // not wired to the game yet: tested offline first
mod menu_view;
#[allow(dead_code)] // keys off the key map in the script-data session; code kept for reuse
mod money;
mod native_game;
mod natives;
#[allow(dead_code)] // not wired to the game yet: tested offline first
mod overlay_menu;
#[allow(dead_code)] // not wired to the game yet: tested offline first
mod overlay_window;
mod probe;
#[allow(dead_code)] // reads only; its key is set in native_game
mod programs;
mod query;
#[allow(dead_code)] // keys off the key map in the script-data session; code kept for reuse
mod run2;
#[allow(dead_code)] // keys off the key map in the script-data session; code kept for reuse
mod run4;
mod scan;
mod scripts;
#[allow(dead_code)] // reads only; its key is set in native_game
mod tracking;
#[allow(dead_code)] // reads only; its keys are set in native_game
mod ui_probe;
#[allow(dead_code)] // reads only; its key is set in native_game
mod vehicles;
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
    let mut cfg = config::parse(&text);
    for n in &cfg.notes {
        log.line(&format!("config: {n}"));
    }
    let (Some(game), Some(frame)) = (cfg.game.take(), cfg.frame.take()) else {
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
    let (estates_settings, estates_notes) = estates::settings::parse(&cfg.estates);
    for n in estates_notes {
        log.line(&format!("config: {n}"));
    }
    let estates_on = estates_settings.enabled;
    let wallet_limit = estates_settings.wallet_limit;
    if !estates_on && !cfg.estates.is_empty() {
        log.line("[estates] estates_enabled is off: the estates feature does nothing");
    }
    let (funcs, globals) = if cfg.run3 || cfg.run4 || estates_on {
        resolve(&mut log, &image, &cfg)
    } else {
        Default::default()
    };
    let purse = if cfg.run3 {
        build_purse(&mut log, &cfg, &funcs, &globals, image.base)
    } else {
        None
    };
    let run4 = cfg
        .run4
        .then(|| build_run4(&mut log, &cfg, &funcs, &globals));
    let run5 = if cfg.run5 {
        match scripts::Layout::from_map(&cfg.layout, image.base) {
            Ok(l) => {
                let ui = ui_probe::UiLayout::from_map(&cfg.layout, image.base).ok();
                if ui.is_none() {
                    log.line("run5: no [layout] UI_* entries: NumPad 6 does nothing");
                }
                let veh = vehicles::VehLayout::from_map(&cfg.layout, image.base).ok();
                if veh.is_none() {
                    log.line("run5: no [layout] VEH_LIST/REG_BASE entries: NumPad 7 does nothing");
                }
                let trk = tracking::TrkLayout::from_map(&cfg.layout, image.base).ok();
                if trk.is_none() {
                    log.line("run5: no [layout] TRK_* entries: NumPad 9 does nothing");
                }
                Some((l, folder.clone(), ui, veh, trk))
            }
            Err(e) => {
                log.line(&format!("run5: {e}: no script snapshots"));
                None
            }
        }
    } else {
        None
    };
    let frequency = win::qpc_frequency();
    if !frame.patch {
        log.line("patch = off: nothing changed, probe ends");
        return;
    }
    probe::init(frequency, handler);
    if estates_on {
        start_estates(
            &mut log,
            &cfg,
            estates_settings,
            &handlers,
            (&funcs, &globals),
            image.base,
            &folder,
        );
    }
    if cfg.run2 || purse.is_some() || run4.is_some() || run5.is_some() {
        if cfg.run2 {
            log.line(&format!(
                "run2: loaded, its keys are off the key map ({} of {} commands found)",
                run2::ALL_COMMANDS
                    .iter()
                    .filter(|c| handlers.contains_key(**c))
                    .count(),
                run2::ALL_COMMANDS.len()
            ));
        }
        if run4.is_some() {
            log.line("run4: NumPad 4 reads the vehicle (the other run4 keys are off the key map)");
        }
        if run5.is_some() {
            log.line("run5: NumPad 1 lists the script threads, 2 takes a snapshot of their data into a file, 3 logs the save block directories, 5 writes a numbered marker, 6 logs the UI state, 7 dumps the vehicle records, 8 copies the loaded script programs, 9 copies the vehicle-tracking objects (read-only)");
        }
        if purse.is_some() {
            log.line("run3: loaded, its keys are off the key map");
        }
        livetest::configure(
            vehicles::VehLayout::from_map(&cfg.layout, image.base).ok(),
            wallet_limit,
            livetest::regions_from(&cfg.layout, image.base),
            image.base,
        );
        native_game::start(
            native_game::NativeGame::new(handlers),
            purse.map(|p| Box::new(p) as Box<dyn money::Purse + Send>),
            cfg.run2,
            run4,
            run5,
        );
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

/// Finds the configured functions by their bytes (each must match exactly once).
fn find_functions(
    log: &mut Log,
    image: &win::Image,
    wanted: &[(String, scan::Pattern)],
    hints: &[(String, usize)],
) -> std::collections::HashMap<String, usize> {
    let mut found = std::collections::HashMap::new();
    for (name, pattern) in wanted {
        // A hint needs every match to choose from; without one two are enough to call it ambiguous.
        let limit = if hints.iter().any(|(n, _)| n == name) {
            4096
        } else {
            2
        };
        let mut hits = Vec::new();
        for i in 0..image.code.len() {
            let bytes = image.code_bytes(i);
            hits.extend(
                pattern
                    .find_all(bytes, limit)
                    .into_iter()
                    .map(|at| image.code[i].0 + at),
            );
        }
        match hits.as_slice() {
            [one] => {
                log.line(&format!("funcs: {name} at rva {:#x}", one - image.base));
                found.insert(name.clone(), *one);
            }
            [] => log.line(&format!("funcs: {name} not found")),
            many => {
                let hint = hints.iter().find(|(n, _)| n == name).map(|(_, rva)| *rva);
                match hint.and_then(|rva| many.iter().find(|at| **at - image.base == rva)) {
                    Some(at) => {
                        log.line(&format!(
                            "funcs: {name} at rva {:#x} (one of {} matches, picked by its position)",
                            at - image.base,
                            many.len()
                        ));
                        found.insert(name.clone(), *at);
                    }
                    None => log.line(&format!("funcs: {name} matches more than once: not used")),
                }
            }
        }
    }
    found
}

/// The address a `rip`-relative operand points at: `disp_at` is where the 32-bit displacement
/// sits in the function, `next` where the instruction after it starts.
fn rip_target(function: usize, disp_at: usize, next: usize) -> Option<usize> {
    let disp = win::read::<i32>(function + disp_at)?;
    usize::try_from((function + next) as i64 + i64::from(disp)).ok()
}

type Named = std::collections::HashMap<String, usize>;

/// The configured functions and the globals read through them.
fn resolve(log: &mut Log, image: &win::Image, cfg: &config::Config) -> (Named, Named) {
    let funcs = find_functions(log, image, &cfg.funcs, &cfg.func_hints);
    let mut globals = Named::new();
    for (name, func, disp, next) in &cfg.globals {
        match funcs.get(func).and_then(|f| rip_target(*f, *disp, *next)) {
            Some(at) => {
                log.line(&format!(
                    "globals: {name} at rva {:#x}",
                    at.wrapping_sub(image.base)
                ));
                globals.insert(name.clone(), at);
            }
            None => log.line(&format!("globals: {name} cannot be read from {func}")),
        }
    }
    (funcs, globals)
}

/// What run 4 uses besides script commands; every missing piece is only reported.
fn build_run4(
    log: &mut Log,
    cfg: &config::Config,
    funcs: &Named,
    globals: &Named,
) -> native_game::Run4 {
    let engine = native_game::RealEngine {
        handle_to_entity: funcs.get("SCRIPT_HANDLE_TO_ENTITY").copied(),
        show_text: funcs.get("UI_SHOW_TEXT").copied(),
        show_text_timed: funcs.get("UI_SHOW_TEXT_TIMED").copied(),
        queue_cell: globals.get("UI_QUEUE").copied(),
    };
    let layout = run4::EntityLayout {
        archetype: cfg.layout.get("ENTITY_ARCHETYPE").copied().unwrap_or(0),
        model_hash: cfg.layout.get("ARCH_MODEL_HASH").copied().unwrap_or(0),
        model_type: cfg.layout.get("ARCH_MODEL_TYPE").copied().unwrap_or(0),
    };
    let missing: Vec<&str> = run4::ALL_COMMANDS
        .iter()
        .copied()
        .filter(|c| !cfg.natives.iter().any(|(n, _)| n == c))
        .collect();
    if !missing.is_empty() {
        log.line(&format!("run4: not in [natives]: {}", missing.join(", ")));
    }
    log.line(&format!(
        "run4: entity lookup {}, notice {}, model layout {}",
        if run4::Engine::can_read_entities(&engine) {
            "ready"
        } else {
            "missing"
        },
        if run4::Engine::can_show_text(&engine) {
            "ready"
        } else {
            "missing"
        },
        if layout.archetype != 0 && layout.model_hash != 0 {
            "set"
        } else {
            "missing"
        }
    ));
    native_game::Run4 { engine, layout }
}

/// Everything the cash experiments need; `None` (with the reason logged) if any piece is missing.
fn build_purse(
    log: &mut Log,
    cfg: &config::Config,
    funcs: &Named,
    globals: &Named,
    image_base: usize,
) -> Option<inventory::GamePurse> {
    let missing = |what: &str, name: &str| {
        let m = format!("run3: {what} {name} is missing: no cash experiments");
        Err::<usize, String>(m)
    };
    let result = (|| {
        let f = |n: &str| {
            funcs
                .get(n)
                .copied()
                .map_or_else(|| missing("function", n), Ok)
        };
        let g = |n: &str| {
            globals
                .get(n)
                .copied()
                .map_or_else(|| missing("global", n), Ok)
        };
        let id = |n: &str| {
            cfg.ids
                .get(n)
                .copied()
                .ok_or_else(|| format!("run3: [ids] {n} is missing: no cash experiments"))
        };
        Ok::<_, String>(inventory::GamePurse {
            ped_cell: g("LOCAL_PLAYER_PED")?,
            txn_none: g("INV_TXN_NONE")?,
            inventory_get: f("INVENTORY_GET")?,
            item_count_fn: f("INV_ITEM_COUNT")?,
            add_fn: f("INV_ADD_ITEMS_CHECKED")?,
            remove_fn: f("INV_REMOVE_ITEMS")?,
            layout: inventory::Layout::from_map(&cfg.layout)?,
            item: id("CASH_ITEM")?,
            add_reason: id("CASH_ADD_REASON")?,
            remove_reason: id("CASH_REMOVE_REASON")?,
            refresh: match (
                cfg.layout.get("BUS_CELL_RVA"),
                cfg.layout.get("BUS_FLAG"),
                cfg.layout.get("BUS_PENDING"),
            ) {
                (Some(cell), Some(flag), Some(pending)) => Some(inventory::Refresh {
                    cell: image_base + cell,
                    flag: *flag,
                    pending: *pending,
                }),
                _ => None,
            },
        })
    })();
    match result {
        Ok(purse) => Some(purse),
        Err(e) => {
            log.line(&e);
            None
        }
    }
}

/// The estates feature: its host from the game adapters, the input lock, the overlay window.
/// Every piece that is missing is logged and turns only its own part off.
fn start_estates(
    log: &mut Log,
    cfg: &config::Config,
    settings: estates::settings::Settings,
    handlers: &std::collections::HashMap<String, usize>,
    (funcs, globals): (&Named, &Named),
    base: usize,
    folder: &std::path::Path,
) {
    let mut out = Vec::new();
    let controller = estates::load_controller(folder, &mut out);
    for l in out {
        log.line(&l);
    }
    let Some(controller) = controller else {
        estates::mark_no_catalog();
        return;
    };
    let purse = build_purse(log, cfg, funcs, globals, base)
        .map(|p| Box::new(p) as Box<dyn money::Purse + Send>);
    let notices = native_game::RealEngine {
        handle_to_entity: funcs.get("SCRIPT_HANDLE_TO_ENTITY").copied(),
        show_text: funcs.get("UI_SHOW_TEXT").copied(),
        show_text_timed: funcs.get("UI_SHOW_TEXT_TIMED").copied(),
        queue_cell: globals.get("UI_QUEUE").copied(),
    };
    let pool = match estates::pool::PoolLayout::from_map(&cfg.layout, base) {
        Ok(p) => Some(p),
        Err(e) => {
            log.line(&format!("ESTATES interior pool: {e}"));
            None
        }
    };
    let fleet = match (
        scripts::Layout::from_map(&cfg.layout, base),
        tracking::TrkLayout::from_map(&cfg.layout, base),
    ) {
        (Ok(sl), Ok(t)) if fleet::Fleet::wanted(Some(&t)) => Some((sl, t)),
        (Err(e), _) | (_, Err(e)) => {
            log.line(&format!("ESTATES parked vehicles: {e}"));
            None
        }
        _ => {
            log.line("ESTATES parked vehicles: [layout] QRY_FLEET is 0 or missing");
            None
        }
    };
    let pause_cells = ["EST_PAUSE_A", "EST_PAUSE_B"]
        .iter()
        .filter_map(|n| cfg.layout.get(*n).map(|rva| base + rva))
        .collect::<Vec<_>>();
    if pause_cells.is_empty() {
        log.line("ESTATES pause: no [layout] EST_PAUSE_A/B, the rules also run while paused");
    }
    let interiors = controller
        .catalog
        .properties
        .iter()
        .filter_map(|p| p.interior.clone().map(|i| (p.id.clone(), i)))
        .collect();
    let host = estates::host::GameHost::new(estates::host::Parts {
        game: Box::new(native_game::NativeGame::new(handlers.clone())),
        mem: Box::new(scripts::RealMem),
        purse,
        notices: Some(Box::new(notices)),
        pool,
        fleet,
        wallet_limit: settings.wallet_limit,
        interiors,
        pause_cells,
    });
    let (gate, gate_mem, resolver): (
        gate::Gate,
        Box<dyn gate::GateMem + Send>,
        Box<dyn gate::Resolver + Send>,
    ) = match (
        gate::Layout::from_map(&cfg.layout, base),
        funcs.get(estates::GATE_FUNC),
    ) {
        (Ok(l), Some(f)) => (
            gate::Gate::new(l),
            Box::new(gate::RealMem),
            Box::new(gate::TitleResolver(*f)),
        ),
        (l, f) => {
            log.line(&format!(
                "ESTATES input lock unavailable ({}{}): the menu keys also reach the game",
                l.err().unwrap_or_default(),
                if f.is_none() {
                    format!(" [funcs] {} missing", estates::GATE_FUNC)
                } else {
                    String::new()
                }
            ));
            (
                estates::no_gate(),
                Box::new(estates::NoGateMem),
                Box::new(estates::NoResolver),
            )
        }
    };
    let display: Box<dyn overlay_menu::Display + Send> =
        match overlay_window::OverlayWindow::start(Box::new(overlay_window::RealDesktop)) {
            Some(w) => Box::new(w),
            None => {
                log.line("ESTATES the overlay window could not be made: the menu is not shown");
                Box::new(estates::NoDisplay)
            }
        };
    estates::start(
        host,
        controller,
        estates::Setup {
            settings,
            gate,
            gate_mem,
            resolver,
            display,
            assets: menu_view::Assets::new(folder.join(estates::ASSETS_DIR)),
        },
    );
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
    let index = natives::Index::build(starts.iter().filter_map(|&at| {
        image
            .code_at(at, natives::DECODE_WINDOW)
            .map(|code| (at, code))
    }));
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
        for line in estates::take_log() {
            log.line(&line);
        }
        for line in livetest::logger_tick() {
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
