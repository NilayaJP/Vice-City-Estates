//! The real game behind [`crate::run2::Game`]: script commands found in the game's code by id,
//! called from the frame hook, with the F6/F7/F8 keys that start the experiments.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::money::{MoneyAction, MoneyPlan, Purse};
use crate::natives::{invoke, Args, Results};
use crate::run2::{Action, Game, Plan};

#[derive(Clone, Copy)]
enum Press {
    Run2(Action),
    Money(MoneyAction),
}

/// Virtual-key codes: F6, F7, F8 (script commands) and NumPad 1, 2, 3 (cash).
const KEYS: [(i32, Press); 7] = [
    (0x75, Press::Run2(Action::Read)),
    (0x76, Press::Run2(Action::SkipHour)),
    (0x77, Press::Run2(Action::Save)),
    (0x61, Press::Money(MoneyAction::Read)),
    (0x62, Press::Money(MoneyAction::Take)),
    (0x63, Press::Money(MoneyAction::Give)),
    (0x64, Press::Run2(Action::Interiors)),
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

struct Active {
    game: NativeGame,
    plan: Plan,
    purse: Option<Box<dyn Purse + Send>>,
    money: MoneyPlan,
    held: [bool; KEYS.len()],
    start: Instant,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Turns the experiments on; `purse` enables the cash keys.
pub fn start(game: NativeGame, purse: Option<Box<dyn Purse + Send>>) {
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(Active {
            game,
            plan: Plan::new(),
            purse,
            money: MoneyPlan::new(),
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
    let mut press = None;
    for (i, (vk, what)) in KEYS.iter().enumerate() {
        let down = crate::win::key_down(*vk);
        if down && !active.held[i] && press.is_none() {
            press = Some(*what);
        }
        active.held[i] = down;
    }
    let (action, money) = match press {
        Some(Press::Run2(a)) => (Some(a), None),
        Some(Press::Money(m)) => (None, Some(m)),
        None => (None, None),
    };
    let mut out = Vec::new();
    active.plan.step(&mut active.game, action, now, &mut out);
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
