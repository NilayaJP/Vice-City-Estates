//! The real game behind [`crate::run2::Game`]: script commands found in the game's code by id,
//! called from the frame hook, with the F6/F7/F8 keys that start the experiments.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::natives::{invoke, Args, Results};
use crate::run2::{Action, Game, Plan};

/// Virtual-key codes: F6, F7, F8.
const KEYS: [(i32, Action); 3] = [
    (0x75, Action::Read),
    (0x76, Action::SkipHour),
    (0x77, Action::Save),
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
    fn call(&mut self, name: &str, args: &Args, results: u32) -> Option<Results> {
        let handler = *self.handlers.get(name)?;
        // SAFETY: `handler` was found by its id in this build's code, the plan passes the argument
        // cells of the command it names, and this runs inside the frame hook.
        Some(unsafe { invoke(handler, args, results) })
    }
}

struct Active {
    game: NativeGame,
    plan: Plan,
    held: [bool; KEYS.len()],
    start: Instant,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Turns the experiments on.
pub fn start(game: NativeGame) {
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(Active {
            game,
            plan: Plan::new(),
            held: [false; KEYS.len()],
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
    let mut action = None;
    for (i, (vk, what)) in KEYS.iter().enumerate() {
        let down = crate::win::key_down(*vk);
        if down && !active.held[i] && action.is_none() {
            action = Some(*what);
        }
        active.held[i] = down;
    }
    let mut out = Vec::new();
    active.plan.step(&mut active.game, action, now, &mut out);
    if !out.is_empty() {
        if let Ok(mut pending) = PENDING.lock() {
            pending.extend(out);
        }
    }
}
