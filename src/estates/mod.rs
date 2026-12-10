//! The game connection of the real-estate logic: a real [`host::GameHost`] for the controller,
//! the driver that runs it in the game's frame, the menu in the overlay window, and the files.
//!
//! All of it is switched by `[estates] estates_enabled` in the private settings file (default
//! off: the DLL then behaves exactly as the probe it was). The files live next to the DLL:
//! `estates-properties.txt` (the catalog), `estates.ini` (the player's options) and
//! `estates-state.txt` (the mod's own save file, written atomically by `core::persist`). Without
//! a catalog the feature stays idle.
//!
//! The live-test probes reach the real host only through [`ask`]: a request is queued, and the
//! thread that drives the mod serves it on its next frame ([`desk`]).

pub mod desk;
pub mod driver;
pub mod host;
pub mod mover;
pub mod pool;
pub mod settings;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, TryLockError};
use std::time::Instant;

use crate::core::controller::Controller;
use crate::core::{catalog, options};
use crate::gate::{Gate, GateMem, Resolver};
use crate::menu_view::Assets;
use crate::overlay_menu::{Display, KeyReader, OverlayMenu};
use desk::{Desk, HostAsk, Scene};
use driver::{Driver, Frame, Guard, MenuParts};
use host::GameHost;

pub const CATALOG_FILE: &str = "estates-properties.txt";
pub const OPTIONS_FILE: &str = "estates.ini";
pub const STATE_FILE: &str = "estates-state.txt";
pub const ASSETS_DIR: &str = "estates-assets";

/// Where the input lock finds the game's actions: `[funcs] ACT_FIND` and the `ACT_*` layout.
pub const GATE_FUNC: &str = "ACT_FIND";

/// What the frame hook drives.
struct Active {
    inner: Inner,
    guard: Guard,
}

struct Inner {
    host: GameHost,
    driver: Driver,
    gate: Gate,
    gate_mem: Box<dyn GateMem + Send>,
    resolver: Box<dyn Resolver + Send>,
    display: Box<dyn Display + Send>,
    settings: settings::Settings,
    start: Instant,
    out: Vec<String>,
    /// The live-test probes' requests for the host (`lt enter/leave/furnish`).
    desk: Desk,
}

impl Inner {
    fn frame(&mut self) {
        let now = self.start.elapsed().as_millis() as u64;
        let keys = self.settings.keys;
        self.host.begin(now);
        let ready = self.host.ready();
        let paused = self.host.paused();
        for (n, ask) in take_asks(&ASKS) {
            let controller = self.driver.controller();
            let scene = Scene {
                catalog: &controller.catalog,
                now,
                ready,
                mod_moving: controller.moving(),
                menu_open: self.driver.menu_open(),
            };
            self.desk
                .serve(n, ask, &scene, &mut self.host, &mut self.out);
        }
        let down = |vk: i32| crate::win::key_down(vk);
        let frame = Frame {
            now,
            ready,
            paused,
            focused: crate::win::own_window_in_front(),
            keys: [
                down(keys.toggle),
                down(keys.up),
                down(keys.down),
                down(keys.select),
                down(keys.back),
            ],
        };
        let parts = MenuParts {
            gate: &mut self.gate,
            mem: self.gate_mem.as_mut(),
            res: self.resolver.as_ref(),
            display: self.display.as_ref(),
        };
        self.driver
            .step(frame, &mut self.host, parts, &mut self.out);
        self.host.drive();
        self.desk.step(&mut self.host, now, &mut self.out);
        self.out.extend(self.display.take_log());
    }

    /// After an error: a running move is stopped, the menu is hidden and the input given back.
    fn release(&mut self) {
        self.host.abort_move();
        self.desk.abort(&mut self.out);
        let parts = MenuParts {
            gate: &mut self.gate,
            mem: self.gate_mem.as_mut(),
            res: self.resolver.as_ref(),
            display: self.display.as_ref(),
        };
        self.driver.release(&mut self.host, parts, &mut self.out);
    }
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
/// The thread that drives the mod (the first one that ran the frame hook; 0: none yet).
static FRAME_THREAD: AtomicU32 = AtomicU32::new(0);
static OTHER_THREAD_TOLD: AtomicBool = AtomicBool::new(false);
/// Where the feature is: [`OFF`], [`NO_CATALOG`] or [`ON`].
static STATUS: AtomicU8 = AtomicU8::new(OFF);
/// The live-test requests waiting for the mod's frame thread.
static ASKS: Mutex<VecDeque<(usize, HostAsk)>> = Mutex::new(VecDeque::new());

const OFF: u8 = 0;
const NO_CATALOG: u8 = 1;
const ON: u8 = 2;
/// Live-test requests kept waiting at most.
const ASKS_MAX: usize = 8;

/// The feature was switched on but found no catalog (the live-test requests say so).
pub(crate) fn mark_no_catalog() {
    STATUS.store(NO_CATALOG, Relaxed);
}

/// Queues a live-test request (`lt enter/leave/furnish`) for the real host. Called from the
/// query channel: it never touches the host; the thread that drives the mod serves the request on
/// its next frame, inside the mod's panic guard. `Ok` is the line that says it was queued.
pub(crate) fn ask(n: usize, ask: HostAsk) -> Result<String, String> {
    admit(STATUS.load(Relaxed), STOPPED.load(Relaxed), &ASKS, n, ask)
}

fn admit(
    status: u8,
    stopped: bool,
    queue: &Mutex<VecDeque<(usize, HostAsk)>>,
    n: usize,
    ask: HostAsk,
) -> Result<String, String> {
    match status {
        OFF => {
            return Err(
                "refused: [estates] estates_enabled is off, the host does not run; nothing done"
                    .into(),
            )
        }
        NO_CATALOG => {
            return Err(format!(
                "refused: no {CATALOG_FILE} next to the DLL (the catalog names the property ids), the host is idle; nothing done"
            ))
        }
        _ => {}
    }
    if stopped {
        return Err("refused: the estates feature stopped after an error; nothing done".into());
    }
    let Ok(mut q) = queue.lock() else {
        return Err("refused: the request queue is broken; nothing done".into());
    };
    if q.len() >= ASKS_MAX {
        return Err(format!(
            "refused: {ASKS_MAX} requests are already waiting; nothing done"
        ));
    }
    q.push_back((n, ask));
    Ok("queued for the mod's frame thread (answer on its next frame)".into())
}

/// The waiting requests (none while another thread holds the queue: next frame).
fn take_asks(queue: &Mutex<VecDeque<(usize, HostAsk)>>) -> Vec<(usize, HostAsk)> {
    queue
        .try_lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

/// Lines kept for the logger thread at most. If it stopped (its own error ends it and nothing
/// restarts it), the oldest lines are dropped instead of the buffer growing.
const LOG_MAX: usize = 4_096;

fn push_bounded(buf: &mut Vec<String>, lines: Vec<String>, max: usize) {
    buf.extend(lines);
    if buf.len() > max {
        let extra = buf.len() - max;
        buf.drain(..extra);
    }
}

fn log(lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    if let Ok(mut l) = LOG.lock() {
        push_bounded(&mut l, lines, LOG_MAX);
    }
}

/// Whether thread `id` may drive the mod: the first thread that asks becomes the frame thread
/// (logged), any other one is skipped (told once). The game state is only ever touched from
/// the thread that runs the game's update.
fn frame_thread(cell: &AtomicU32, told: &AtomicBool, id: u32, out: &mut Vec<String>) -> bool {
    match cell.compare_exchange(0, id, Relaxed, Relaxed) {
        Ok(_) => {
            out.push(format!("ESTATES driven by the frame hook on thread {id}"));
            true
        }
        Err(first) if first == id => true,
        Err(first) => {
            if !told.swap(true, Relaxed) {
                out.push(format!(
                    "ESTATES the frame hook also ran on thread {id}: skipped there (the mod stays on thread {first})"
                ));
            }
            false
        }
    }
}

/// Lines written since the last call (the logger thread writes them out).
pub fn take_log() -> Vec<String> {
    LOG.lock()
        .map(|mut l| std::mem::take(&mut *l))
        .unwrap_or_default()
}

/// Whether the estates menu is open (the probe keys rest meanwhile: they share the NumPad).
pub fn menu_open() -> bool {
    MENU_OPEN.load(Relaxed)
}

/// The controller from the files in `folder`; `None` (with the reason in `out`) without a catalog.
pub fn load_controller(folder: &Path, out: &mut Vec<String>) -> Option<Controller> {
    let Ok(text) = std::fs::read_to_string(folder.join(CATALOG_FILE)) else {
        out.push(format!(
            "ESTATES no {CATALOG_FILE} next to the DLL: the estates feature stays idle"
        ));
        return None;
    };
    let (catalog, notes) = catalog::parse(&text);
    for n in notes.iter().take(20) {
        out.push(format!("ESTATES catalog: {n}"));
    }
    out.push(format!(
        "ESTATES catalog: {} properties, {} offered",
        catalog.properties.len(),
        catalog.offered_count()
    ));
    let options = match std::fs::read_to_string(folder.join(OPTIONS_FILE)) {
        Ok(text) => {
            let (o, notes) = options::parse(&text);
            for n in notes.iter().take(20) {
                out.push(format!("ESTATES options: {n}"));
            }
            o
        }
        Err(_) => {
            out.push(format!(
                "ESTATES no {OPTIONS_FILE}: the default options are used"
            ));
            options::Options::default()
        }
    };
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let c = Controller::start(
        catalog,
        options,
        Some(folder.join(STATE_FILE)),
        seed,
        Vec::new(),
    );
    if c.is_frozen() {
        out.push(format!(
            "ESTATES {STATE_FILE} belongs to a newer mod: nothing is saved over it"
        ));
    }
    Some(c)
}

/// The pieces `start` needs besides the host.
pub struct Setup {
    pub settings: settings::Settings,
    pub gate: Gate,
    pub gate_mem: Box<dyn GateMem + Send>,
    pub resolver: Box<dyn Resolver + Send>,
    pub display: Box<dyn Display + Send>,
    pub assets: Assets,
}

/// Turns the feature on; the frame hook drives it from now on.
pub fn start(host: GameHost, controller: Controller, setup: Setup) {
    let mut lines = host.report();
    lines.push(format!(
        "ESTATES on: {} opens the menu",
        settings::key_name(setup.settings.keys.toggle)
    ));
    log(lines);
    let menu = OverlayMenu::new(setup.assets).with_hint(settings::hint(&setup.settings.keys));
    let driver = Driver::new(controller, menu, KeyReader::new(setup.settings.keys));
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active {
            inner: Inner {
                host,
                driver,
                gate: setup.gate,
                gate_mem: setup.gate_mem,
                resolver: setup.resolver,
                display: setup.display,
                settings: setup.settings,
                start: Instant::now(),
                out: Vec::new(),
                desk: Desk::default(),
            },
            guard: Guard::default(),
        });
        STATUS.store(ON, Relaxed);
    }
}

/// Called once per frame by the hook. Never blocks and never lets a panic out.
pub fn on_frame() {
    if STOPPED.load(Relaxed) {
        return;
    }
    let mut said = Vec::new();
    let mine = frame_thread(
        &FRAME_THREAD,
        &OTHER_THREAD_TOLD,
        crate::win::thread_id(),
        &mut said,
    );
    log(said);
    if !mine {
        return;
    }
    let mut guard = match ACTIVE.try_lock() {
        Ok(g) => g,
        Err(TryLockError::WouldBlock) => return,
        Err(TryLockError::Poisoned(_)) => {
            STOPPED.store(true, Relaxed);
            MENU_OPEN.store(false, Relaxed);
            log(vec![
                "ESTATES stopped: its state was left broken by an error".into(),
            ]);
            return;
        }
    };
    let Some(a) = guard.as_mut() else {
        return;
    };
    let mut out = Vec::new();
    let ran = a
        .guard
        .run(&mut a.inner, Inner::frame, Inner::release, &mut out);
    if !ran {
        STOPPED.store(true, Relaxed);
    }
    MENU_OPEN.store(ran && a.inner.driver.menu_open(), Relaxed);
    let mut lines = std::mem::take(&mut a.inner.out);
    lines.extend(out);
    // the host's own lines (taking them cannot fail, also after an error)
    lines.extend(a.inner.host.take_log());
    log(lines);
}

/// A memory the gate cannot find anything in: the input stays unlocked, the hint says so.
pub struct NoGateMem;

impl GateMem for NoGateMem {
    fn bytes(&self, _: usize, _: usize) -> Option<Vec<u8>> {
        None
    }
    fn write(&mut self, _: usize, _: &[u8]) -> bool {
        false
    }
}

/// A resolver that finds no action.
pub struct NoResolver;

impl Resolver for NoResolver {
    fn find(&self, _: usize, _: u8, _: u16, _: u8) -> usize {
        0
    }
}

/// A gate that never locks (its layout points nowhere).
pub fn no_gate() -> Gate {
    Gate::new(crate::gate::Layout {
        pad: 0,
        actions_off: 0,
        scheme_off: 0,
        binding_off: 0,
        flags_off: 0,
        flag_bit: 2,
        count: 0,
    })
}

/// A display for a run without the overlay window: nothing is shown.
pub struct NoDisplay;

impl Display for NoDisplay {
    fn show(&self, _: crate::overlay_window::Frame) {}
    fn hide(&self) {}
    fn client_size(&self) -> (i32, i32) {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_catalog_the_feature_is_idle_and_options_default() {
        let dir = std::env::temp_dir().join(format!("estates-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        assert!(load_controller(&dir, &mut out).is_none());
        assert!(out[0].contains(CATALOG_FILE));
        std::fs::write(dir.join(CATALOG_FILE), catalog::SAMPLE).unwrap();
        let mut out = Vec::new();
        let c = load_controller(&dir, &mut out).unwrap();
        assert!(out.iter().any(|l| l.contains("default options")));
        assert!(out.iter().any(|l| l.contains("6 properties")), "{out:?}");
        assert_eq!(c.options, options::Options::default());
        // the options file is read, and the state is written next to the DLL atomically
        std::fs::write(dir.join(OPTIONS_FILE), "price_percent = 150\nbogus = 1\n").unwrap();
        let mut out = Vec::new();
        let mut c = load_controller(&dir, &mut out).unwrap();
        assert_eq!(c.options.price_percent, 150);
        assert!(out.iter().any(|l| l.contains("options:")));
        let mut h = crate::core::controller::tests::FakeHost::new();
        c.buy(&mut h, "loft_01", crate::core::state::Payment::Cash)
            .unwrap();
        let saved = std::fs::read_to_string(dir.join(STATE_FILE)).unwrap();
        assert!(saved.contains("loft_01"));
        assert!(
            !dir.join("estates-state.txt.tmp").exists(),
            "no half-written file left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_buffer_drops_its_oldest_lines_past_its_size() {
        let mut buf: Vec<String> = Vec::new();
        push_bounded(&mut buf, (0..10).map(|i| i.to_string()).collect(), 4);
        assert_eq!(buf, ["6", "7", "8", "9"]);
        push_bounded(&mut buf, vec!["10".into()], 4);
        assert_eq!(buf, ["7", "8", "9", "10"]);
    }

    #[test]
    fn only_the_first_frame_thread_drives_the_mod() {
        let cell = std::sync::atomic::AtomicU32::new(0);
        let warned = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(frame_thread(&cell, &warned, 7, &mut out));
        assert!(out[0].contains("thread 7"), "{out:?}");
        assert!(frame_thread(&cell, &warned, 7, &mut out));
        assert!(!frame_thread(&cell, &warned, 9, &mut out));
        assert!(!frame_thread(&cell, &warned, 9, &mut out));
        assert_eq!(out.len(), 2, "the other thread is told once: {out:?}");
        assert!(frame_thread(&cell, &warned, 7, &mut out));
    }

    #[test]
    fn host_requests_are_refused_unless_the_host_runs() {
        let q = Mutex::new(VecDeque::new());
        let a = || HostAsk::Enter("house_a".into());
        let off = admit(OFF, false, &q, 1, a()).unwrap_err();
        assert!(off.contains("estates_enabled is off"), "{off}");
        let none = admit(NO_CATALOG, false, &q, 2, a()).unwrap_err();
        assert!(none.contains(CATALOG_FILE), "{none}");
        let stopped = admit(ON, true, &q, 3, a()).unwrap_err();
        assert!(stopped.contains("stopped after an error"), "{stopped}");
        assert!(q.lock().unwrap().is_empty());
        for n in 0..ASKS_MAX {
            assert!(admit(ON, false, &q, n, a()).unwrap().contains("queued"));
        }
        assert!(admit(ON, false, &q, 99, a())
            .unwrap_err()
            .contains("already waiting"));
        assert_eq!(take_asks(&q).len(), ASKS_MAX);
        assert!(take_asks(&q).is_empty());
    }

    #[test]
    fn a_request_from_another_thread_is_only_queued_until_the_frame_serves_it() {
        use crate::core::controller::tests::{controller, FakeHost};
        static Q: Mutex<VecDeque<(usize, HostAsk)>> = Mutex::new(VecDeque::new());
        let mut h = FakeHost::new();
        h.async_moves = true;
        // the query channel's thread only queues
        std::thread::spawn(|| admit(ON, false, &Q, 5, HostAsk::Enter("loft_01".into())))
            .join()
            .unwrap()
            .unwrap();
        assert!(
            h.queued.is_none(),
            "the host is not touched by the asking thread"
        );
        // a queue held by the other side is not waited for: next frame
        {
            let _held = Q.lock().unwrap();
            assert!(take_asks(&Q).is_empty());
        }
        let c = controller(None);
        let mut desk = Desk::default();
        let mut out = Vec::new();
        for (n, ask) in take_asks(&Q) {
            let scene = Scene {
                catalog: &c.catalog,
                now: 0,
                ready: true,
                mod_moving: false,
                menu_open: false,
            };
            desk.serve(n, ask, &scene, &mut h, &mut out);
        }
        assert_eq!(
            h.queued,
            Some(crate::core::controller::tests::FakeMove::Enter(
                "sample_loft_room".into()
            ))
        );
        assert!(out[0].starts_with("Q5 LT enter loft_01"), "{out:?}");
    }

    #[test]
    fn the_null_gate_never_locks() {
        let mut g = no_gate();
        let mut out = Vec::new();
        let s = g.step(&mut NoGateMem, &NoResolver, true, &mut out);
        assert_eq!(s, crate::gate::Status::Unavailable);
        assert!(!g.locked());
    }
}
