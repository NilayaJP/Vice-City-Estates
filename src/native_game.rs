//! The real game behind [`crate::run2::Game`]: script commands found in the game's code by id,
//! called from the frame hook, with the F6/F7/F8 keys that start the experiments.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::money::{MoneyAction, MoneyPlan, Purse};
use crate::natives::{invoke, Args, Results};
use crate::run2::{Action, Game, Plan};
use crate::run4::{self, Engine};
use crate::scripts;

#[derive(Clone, Copy)]
#[allow(dead_code)] // the earlier experiments are off the key map
enum Press {
    Run2(Action),
    Money(MoneyAction),
    Run4(run4::Action),
    Run5(scripts::Action),
}

/// Virtual-key codes: only NumPad 1-6 are used in this session (the script data look and the
/// vehicle read). The keys of the earlier experiments (clock, cash, bank, teleport, notices,
/// interiors) are off the key map; their code stays for the tests and later reuse.
const KEYS: [(i32, Press); 9] = [
    (0x61, Press::Run5(scripts::Action::Threads)),
    (0x62, Press::Run5(scripts::Action::Snapshot)),
    (0x63, Press::Run5(scripts::Action::Directories)),
    (0x64, Press::Run4(run4::Action::VehicleInfo)),
    (0x65, Press::Run5(scripts::Action::Note)),
    (0x66, Press::Run5(scripts::Action::Ui)),
    (0x67, Press::Run5(scripts::Action::Vehicles)),
    (0x68, Press::Run5(scripts::Action::Programs)),
    (0x69, Press::Run5(scripts::Action::Tracking)),
];

pub struct NativeGame {
    handlers: HashMap<String, usize>,
}

impl NativeGame {
    pub fn new(handlers: HashMap<String, usize>) -> NativeGame {
        NativeGame { handlers }
    }
}

impl Game for NativeGame {
    fn available(&self, name: &str) -> bool {
        self.handlers.contains_key(name)
    }

    fn call(&mut self, name: &str, args: &Args, results: u32) -> Option<Results> {
        let handler = *self.handlers.get(name)?;
        // SAFETY: `handler` was found by its id in this build's code, the plan passes the argument
        // cells of the command it names, and this runs inside the frame hook.
        Some(unsafe { invoke(handler, args, results) })
    }
}

/// The game's own functions run 4 uses directly (all optional: what is missing is reported).
#[derive(Default)]
pub struct RealEngine {
    /// `fn(*const [u64; 2]) -> *mut u8`: script handle to entity.
    pub handle_to_entity: Option<usize>,
    /// `fn(queue, utf8)`: plain text with a duration the game picks.
    pub show_text: Option<usize>,
    /// `fn(queue, ms: f32, utf8)`.
    pub show_text_timed: Option<usize>,
    /// Address of the cell holding the message queue pointer.
    pub queue_cell: Option<usize>,
}

impl RealEngine {
    fn queue(&self) -> Option<usize> {
        let q = crate::win::read::<usize>(self.queue_cell?)?;
        (q != 0).then_some(q)
    }
}

impl Engine for RealEngine {
    fn entity(&mut self, h: crate::natives::Handle) -> usize {
        let Some(f) = self.handle_to_entity else {
            return 0;
        };
        let handle = h.0;
        // SAFETY: `f` is the game's handle lookup, found by its bytes; it takes a pointer to the
        // 16-byte handle and returns the entity or null.
        let f: unsafe extern "system" fn(*const [u64; 2]) -> usize =
            unsafe { std::mem::transmute(f) };
        unsafe { f(&handle) }
    }

    fn read_u64(&self, addr: usize) -> Option<u64> {
        crate::win::read::<u64>(addr)
    }

    fn read_u8(&self, addr: usize) -> Option<u8> {
        crate::win::read::<u8>(addr)
    }

    fn show_text(&mut self, text: &str, ms: f32) -> bool {
        let Some(queue) = self.queue() else {
            return false;
        };
        let Ok(c) = std::ffi::CString::new(text) else {
            return false;
        };
        if let Some(f) = self.show_text {
            // SAFETY: the game's `ShowText(queue, utf8)`; the text is copied by the game.
            let f: unsafe extern "system" fn(usize, *const std::ffi::c_char) =
                unsafe { std::mem::transmute(f) };
            unsafe { f(queue, c.as_ptr()) };
            return true;
        }
        if let Some(f) = self.show_text_timed {
            // SAFETY: the game's `ShowTextTimed(queue, ms, utf8)`; the text is copied by the game.
            let f: unsafe extern "system" fn(usize, f32, *const std::ffi::c_char) =
                unsafe { std::mem::transmute(f) };
            unsafe { f(queue, ms, c.as_ptr()) };
            return true;
        }
        false
    }

    fn can_show_text(&self) -> bool {
        self.queue_cell.is_some() && (self.show_text.is_some() || self.show_text_timed.is_some())
    }

    fn can_read_entities(&self) -> bool {
        self.handle_to_entity.is_some()
    }
}

/// Everything run 4 needs besides the script commands.
pub struct Run4 {
    pub engine: RealEngine,
    pub layout: run4::EntityLayout,
}

struct Active {
    game: NativeGame,
    plan: Plan,
    run2: bool,
    run4: Option<(run4::Plan, Run4)>,
    run5: Option<(scripts::Plan, scripts::Layout)>,
    purse: Option<Box<dyn Purse + Send>>,
    money: MoneyPlan,
    /// When each key was last seen down (a key counts as pressed again only after it was up for
    /// `DEBOUNCE_MS`: some input paths flicker the key state while a key is held).
    last_down: [Option<u64>; KEYS.len()],
    start: Instant,
}

const DEBOUNCE_MS: u64 = 300;

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Turns the experiments on; `purse` enables the cash keys, `run4` the teleport, notice and
/// vehicle keys, `run2` the clock, save and interior keys.
pub fn start(
    game: NativeGame,
    purse: Option<Box<dyn Purse + Send>>,
    run2: bool,
    run4: Option<Run4>,
    run5: Option<(
        scripts::Layout,
        std::path::PathBuf,
        Option<crate::ui_probe::UiLayout>,
        Option<crate::vehicles::VehLayout>,
        Option<crate::tracking::TrkLayout>,
    )>,
) {
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(Active {
            game,
            plan: Plan::new(),
            run2,
            run4: run4.map(|r| (run4::Plan::new(), r)),
            run5: run5.map(|(l, dir, ui, veh, trk)| {
                (
                    scripts::Plan::new(dir)
                        .with_ui(ui)
                        .with_vehicles(veh)
                        .with_tracking(trk),
                    l,
                )
            }),
            purse,
            money: MoneyPlan::new(),
            last_down: [None; KEYS.len()],
            start: Instant::now(),
        });
    }
}

/// Lines the experiments wrote since the last call (the logger thread writes them out).
pub fn take_log() -> Vec<String> {
    PENDING
        .lock()
        .map(|mut p| std::mem::take(&mut *p))
        .unwrap_or_default()
}

/// Called once per frame by the hook. Never blocks: another frame thread running the plan means
/// this call does nothing.
pub fn on_frame() {
    let Ok(mut guard) = ACTIVE.try_lock() else {
        return;
    };
    let Some(active) = guard.as_mut() else {
        return;
    };
    let now = active.start.elapsed().as_millis() as u64;
    let mut press = None;
    // the keys are read system-wide: typed into another program they do not count
    let front = crate::win::own_window_in_front();
    for (i, (vk, what)) in KEYS.iter().enumerate() {
        if front && crate::win::key_down(*vk) {
            let fresh = active.last_down[i].map_or(true, |t| now.saturating_sub(t) > DEBOUNCE_MS);
            if fresh && press.is_none() {
                press = Some(*what);
            }
            active.last_down[i] = Some(now);
        }
    }
    if crate::estates::menu_open() {
        // the estates menu uses NumPad keys too: the probe keys rest while it is open
        press = None;
    }
    let (action, money, action4) = match press {
        Some(Press::Run2(a)) if active.run2 => (Some(a), None, None),
        Some(Press::Money(m)) => (None, Some(m), None),
        Some(Press::Run4(a)) => (None, None, Some(a)),
        _ => (None, None, None),
    };
    let action5 = match press {
        Some(Press::Run5(a)) => Some(a),
        _ => None,
    };
    let mut out = Vec::new();
    if active.run2 {
        active.plan.step(&mut active.game, action, now, &mut out);
    }
    match &mut active.run4 {
        Some((plan, setup)) => plan.step(
            &mut active.game,
            &mut setup.engine,
            &setup.layout,
            action4,
            now,
            &mut out,
        ),
        None if action4.is_some() => out.push("RUN4 not enabled".into()),
        None => {}
    }
    if let Some((plan, layout)) = &mut active.run5 {
        plan.step(&scripts::RealMem, layout, action5, &mut out);
        for to in plan.take_teleports() {
            match &mut active.run4 {
                Some((p4, _)) => p4.go(&mut active.game, to, now, &mut out),
                None => out.push("TELEPORT not available: run4 is not enabled".into()),
            }
        }
    }
    // the live-test probes asked through the query channel (`lt ...` lines)
    crate::livetest::on_frame(
        &mut active.game,
        active.purse.as_deref_mut(),
        active.run5.as_ref().map(|(p, _)| p.fleet_vehicles()),
        now,
        &mut out,
    );
    match &mut active.purse {
        Some(purse) => active.money.step(purse.as_mut(), money, now, &mut out),
        None if money.is_some() => {
            out.push("MONEY not available: the cash layer was not set up".into())
        }
        None => {}
    }
    if !out.is_empty() {
        if let Ok(mut pending) = PENDING.lock() {
            pending.extend(out);
        }
    }
}
