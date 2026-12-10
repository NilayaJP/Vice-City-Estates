//! The real [`Host`]: the controller's wishes carried out in the running game.
//!
//! Every piece comes from the existing game adapters: script commands by name through the
//! private `[natives]` map ([`Game`]), memory reads through the checked `win` helpers ([`Mem`]),
//! the cash item through the [`Purse`], the vehicle list through [`Fleet`], the interior pool
//! through [`pool`], moves of the player through the [`Mover`] (the run 4 teleport recipe).
//!
//! What is missing in the private file, or not proven in the game yet, is refused the safe way
//! (`false`, nothing, 0) and named once in the log at start ([`GameHost::report`]). Nothing here
//! guesses: a missing entry turns a feature off, it never turns it into a different action.

use std::collections::HashMap;

use super::mover::{Goal, Mover};
use super::pool::{self, PoolCache, PoolLayout};
use crate::core::calendar::{Clock, GameDate};
use crate::core::controller::{Host, MoveState};
use crate::core::events::Context;
use crate::core::parking::Tracked;
use crate::fleet::Fleet;
use crate::money::Purse;
use crate::natives::{Args, Handle};
use crate::run2::{self, Game};
use crate::run4::{self, Engine};
use crate::scripts::{self, Mem};
use crate::tracking::TrkLayout;

/// Script commands the host uses besides those of run 2 and run 4 (names of `[natives]` keys).
pub const CLOCK_DAY: &str = "GET_CLOCK_DAY_OF_MONTH";
/// 0 is January.
pub const CLOCK_MONTH: &str = "GET_CLOCK_MONTH";
pub const CLOCK_YEAR: &str = "GET_CLOCK_YEAR";
/// (ped) -> wanted level.
pub const WANTED: &str = "GET_PED_WANTED_LEVEL";
/// (ped, vehicle) -> whether the ped sits in that vehicle now.
pub const IN_VEHICLE: &str = "IS_PED_IN_VEHICLE";
/// (entity) -> interior handle, 0 outdoors.
pub const INTERIOR_OF: &str = "GET_INTERIOR_FROM_ENTITY";
/// (interior handle, set key).
pub const SET_ON: &str = "ACTIVATE_INTERIOR_ENTITY_SET";
pub const SET_OFF: &str = "DEACTIVATE_INTERIOR_ENTITY_SET";

/// How long a queued cash transaction may take before the wallet is trusted again.
const MONEY_SETTLE_MS: u64 = 3_000;
const NOTICE_MS: f32 = 6_000.0;

/// What the host is built from (all optional pieces are reported when missing).
pub struct Parts {
    pub game: Box<dyn Game + Send>,
    pub mem: Box<dyn Mem + Send>,
    pub purse: Option<Box<dyn Purse + Send>>,
    pub notices: Option<Box<dyn Engine + Send>>,
    pub pool: Option<PoolLayout>,
    pub fleet: Option<(scripts::Layout, TrkLayout)>,
    /// The most cash the player can carry (credits that would pass it are refused).
    pub wallet_limit: Option<i64>,
    /// Property id -> its interior key, from the catalog (for the furnishing sets).
    pub interiors: HashMap<String, String>,
    /// Absolute addresses of bytes that are not 0 while the game clock is paused (optional).
    pub pause_cells: Vec<usize>,
}

/// Readings taken once per frame, for the `&self` questions of the trait.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    calm: bool,
    in_vehicle: bool,
    any_interior: bool,
    wanted: u32,
}

/// A cash change the game has queued but may not show yet.
#[derive(Clone, Copy, Debug)]
struct InFlight {
    expected: i64,
    until: u64,
}

pub struct GameHost {
    parts: Parts,
    now: u64,
    seen: Seen,
    /// The highest wanted level since the events last asked.
    max_wanted: u32,
    pools: PoolCache,
    mover: Mover,
    fleet: Fleet,
    money: Option<InFlight>,
    /// Interiors already told to lie outside their own box (told once each).
    odd_boxes: std::collections::HashSet<u64>,
    /// Money refusals already logged since the last money step that went through: a refund
    /// retried by every tick is told once per amount and reason.
    money_said: std::collections::HashSet<String>,
    log: Vec<String>,
}

impl GameHost {
    pub fn new(parts: Parts) -> GameHost {
        GameHost {
            parts,
            now: 0,
            seen: Seen::default(),
            max_wanted: 0,
            pools: PoolCache::default(),
            mover: Mover::new(),
            fleet: Fleet::default(),
            money: None,
            odd_boxes: Default::default(),
            money_said: Default::default(),
            log: Vec::new(),
        }
    }

    /// A money refusal, logged once until a money step goes through.
    fn money_note(&mut self, line: String) {
        if self.money_said.len() >= 32 {
            self.money_said.clear();
        }
        if self.money_said.insert(line.clone()) {
            self.log.push(line);
        }
    }

    /// Stops a running move (the mod shuts down after an error): the focus is given back, the
    /// move counts as failed.
    pub fn abort_move(&mut self) {
        let mut out = Vec::new();
        self.mover.abort(self.parts.game.as_mut(), &mut out);
        self.log.extend(out);
    }

    fn has(&self, names: &[&str]) -> bool {
        names.iter().all(|n| self.parts.game.available(n))
    }

    fn missing(&self, names: &[&str]) -> Vec<String> {
        names
            .iter()
            .filter(|n| !self.parts.game.available(n))
            .map(|n| format!("[natives] {n}"))
            .collect()
    }

    /// One line per feature: ready, or unavailable with the private entries it lacks.
    pub fn report(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = |what: &str, missing: Vec<String>| {
            lines.push(if missing.is_empty() {
                format!("ESTATES {what}: ready")
            } else {
                format!(
                    "ESTATES {what}: unavailable, missing {}",
                    missing.join(", ")
                )
            });
        };
        let pos = [run2::PLAYER_PED, run2::ENTITY_COORDS];
        line("player position", self.missing(&pos));
        line(
            "game date and clock",
            self.missing(&[
                CLOCK_DAY,
                CLOCK_MONTH,
                CLOCK_YEAR,
                run2::CLOCK_HOURS,
                run2::CLOCK_MINUTES,
            ]),
        );
        line("time skip", self.missing(&[run2::CLOCK_ADD]));
        line(
            "game save",
            self.missing(&[run2::AUTOSAVE, run2::AUTOSAVE_BUSY]),
        );
        line(
            "calm (wanted level)",
            self.missing(&[run2::PLAYER_PED, WANTED]),
        );
        line(
            "in a vehicle",
            self.missing(&[run2::PLAYER_PED, run4::PLAYER_VEHICLE, IN_VEHICLE]),
        );
        line(
            "in any interior",
            self.missing(&[run2::PLAYER_PED, INTERIOR_OF]),
        );
        let mut moves = self.missing(&super::mover::COMMANDS);
        moves.extend(self.missing(&[run2::ENTITY_COORDS]));
        line("moving the player (travel, leaving)", moves.clone());
        let pool_missing = || match &self.parts.pool {
            Some(_) => Vec::new(),
            None => vec![format!("[layout] {}", pool::NAMES.join("/"))],
        };
        let mut enter = moves;
        enter.extend(pool_missing());
        line("entering an interior", enter);
        line("which interior the player is in", pool_missing());
        let mut sets = self.missing(&[SET_ON, SET_OFF]);
        sets.extend(pool_missing());
        if self
            .parts
            .pool
            .as_ref()
            .is_some_and(|p| p.ready_above.is_none())
        {
            sets.push("[layout] QRY_INT_READY".into());
        }
        line("furnishing sets", sets);
        line(
            "money",
            match self.parts.purse {
                Some(_) => Vec::new(),
                None => vec!["the cash layer ([funcs]/[globals]/[layout]/[ids] of run 3)".into()],
            },
        );
        line("money credits", {
            let mut m = Vec::new();
            if self.parts.purse.is_none() {
                m.push("the cash layer".to_string());
            }
            if self.parts.wallet_limit.is_none() {
                m.push("[estates] wallet_limit".to_string());
            }
            m
        });
        line(
            "parked vehicles",
            match self.parts.fleet {
                Some(_) => Vec::new(),
                None => vec!["[layout] QRY_FLEET_* / TRK_* / SCR_* entries".into()],
            },
        );
        line(
            "notices on screen",
            match &self.parts.notices {
                Some(n) if n.can_show_text() => Vec::new(),
                _ => {
                    vec!["[funcs] UI_SHOW_TEXT, [globals] UI_QUEUE (notices go to the log)".into()]
                }
            },
        );
        lines.push("ESTATES moving parked vehicles: unavailable (not proven in the game; cars stay where they are)".into());
        lines
            .push("ESTATES rest effect: unavailable (no health or armour command is known)".into());
        lines.push("ESTATES storing items: unavailable (the item mapping is not proven; cash in the safe works through money)".into());
        lines.push("ESTATES game progress: unknown, prices use 0 percent".into());
        lines
    }

    /// Lines written since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Start of a frame: the time (ms since the mod started) and the readings for this frame.
    pub fn begin(&mut self, now: u64) {
        self.now = now;
        let ped = self.ped();
        let wanted = match (ped, self.has(&[WANTED])) {
            (Some(p), true) => {
                let mut a = Args::new();
                a.handle(p);
                self.parts.game.call(WANTED, &a, 1).map(|r| r.u32() as i32)
            }
            _ => None,
        };
        self.seen.wanted = wanted.map_or(0, |w| w.max(0) as u32);
        self.max_wanted = self.max_wanted.max(self.seen.wanted);
        // unknown is not calm: resting, travel and selling wait for a known level 0
        self.seen.calm = wanted == Some(0);
        self.seen.in_vehicle = ped.is_some_and(|p| self.sits_in_vehicle(p));
        self.seen.any_interior = ped.is_some_and(|p| {
            let mut a = Args::new();
            a.handle(p);
            self.parts
                .game
                .call(INTERIOR_OF, &a, 1)
                .is_some_and(|r| r.u32() != 0)
        });
    }

    /// Per frame, after the logic: the running move and the vehicle list advance.
    pub fn drive(&mut self) {
        let mut out = Vec::new();
        self.mover
            .step(self.parts.game.as_mut(), self.now, &mut out);
        if let Some((sl, trk)) = &self.parts.fleet {
            self.fleet
                .step(self.parts.mem.as_ref(), sl, Some(trk), &mut out);
        }
        self.log.extend(out);
    }

    /// The game can be played: the player exists and has a position.
    pub fn ready(&mut self) -> bool {
        self.player_position().is_some()
    }

    /// The game clock is paused (a pause menu, a loading screen), if the private file says where
    /// to look; `false` when it cannot be told.
    pub fn paused(&self) -> bool {
        self.parts
            .pause_cells
            .iter()
            .any(|c| self.parts.mem.u8(*c).is_some_and(|b| b != 0))
    }

    fn ped(&mut self) -> Option<Handle> {
        if !self.has(&[run2::PLAYER_PED]) {
            return None;
        }
        run4::player(self.parts.game.as_mut())
    }

    fn sits_in_vehicle(&mut self, ped: Handle) -> bool {
        if !self.has(&[run4::PLAYER_VEHICLE, IN_VEHICLE]) {
            return false;
        }
        let g = self.parts.game.as_mut();
        // the command also returns the last vehicle, so ask whether the player sits in it
        let Some(v) = g
            .call(run4::PLAYER_VEHICLE, &Args::new(), 2)
            .map(|r| r.handle())
            .filter(|h| *h != Handle::default())
        else {
            return false;
        };
        let mut a = Args::new();
        a.handle(ped).handle(v);
        g.call(IN_VEHICLE, &a, 1).is_some_and(|r| r.bool())
    }

    fn records(&mut self) -> Vec<pool::Record> {
        let Some(l) = &self.parts.pool else {
            return Vec::new();
        };
        self.pools
            .get(self.parts.mem.as_ref(), l, self.now, &mut self.log)
            .to_vec()
    }

    /// The wallet: the game's own count of the cash item, which is the cash on screen (measured).
    /// No sum of stacks is used: the stacks also hold the bank and a group no display shows,
    /// and a split by stack size was measured wrong. The bank is neither counted nor touched.
    fn wallet_now(&mut self) -> Option<i64> {
        let purse = self.parts.purse.as_mut()?;
        match purse.wallet() {
            Ok(w) if w >= 0 => Some(w),
            Ok(w) => {
                self.money_note(format!("ESTATES money: the game counts a wallet of {w}"));
                None
            }
            Err(e) => {
                self.money_note(format!("ESTATES money: {e}"));
                None
            }
        }
    }

    /// The wallet as the mod may count it: a queued change counts only when it is a loss (a gain
    /// counts once the game shows it).
    fn wallet(&mut self) -> Option<i64> {
        let read = self.wallet_now()?;
        if let Some(f) = self.money {
            if self.now < f.until && read != f.expected {
                return Some(read.min(f.expected));
            }
            if read != f.expected {
                self.log.push(format!(
                    "ESTATES money: expected the wallet at {}, it shows {read}",
                    f.expected
                ));
            }
            self.money = None;
        }
        Some(read)
    }

    fn start_move(&mut self, target: [f32; 3], goal: Goal, with_vehicle: bool) -> bool {
        let mut out = Vec::new();
        let r = self.mover.start(
            self.parts.game.as_mut(),
            target,
            goal,
            with_vehicle,
            self.now,
            &mut out,
        );
        self.log.extend(out);
        match r {
            Ok(()) => true,
            Err(e) => {
                self.log.push(format!("ESTATES move not started: {e}"));
                false
            }
        }
    }

    fn clock_u32(&mut self, name: &str) -> Option<u32> {
        self.parts.game.call(name, &Args::new(), 1).map(|r| r.u32())
    }
}

impl Host for GameHost {
    fn available_money(&mut self) -> i64 {
        self.wallet().unwrap_or(0)
    }

    fn charge(&mut self, amount: i64) -> bool {
        if amount == 0 {
            return true;
        }
        let Ok(n) = u32::try_from(amount) else {
            return false;
        };
        let Some(wallet) = self.wallet() else {
            return false;
        };
        if amount > wallet {
            return false; // never ask for more than the wallet holds (the game would take it all)
        }
        let Some(purse) = self.parts.purse.as_mut() else {
            return false;
        };
        match purse.take(n) {
            Ok(true) => {
                self.money = Some(InFlight {
                    expected: wallet - amount,
                    until: self.now + MONEY_SETTLE_MS,
                });
                self.log.push(format!("ESTATES money: charged ${amount}"));
                self.money_said.clear();
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.log.push(format!("ESTATES money: charge failed: {e}"));
                false
            }
        }
    }

    fn credit(&mut self, amount: i64) -> bool {
        if amount == 0 {
            return true;
        }
        let Ok(n) = u32::try_from(amount) else {
            return false;
        };
        let Some(limit) = self.parts.wallet_limit else {
            return false;
        };
        let Some(wallet) = self.wallet() else {
            return false;
        };
        if wallet.saturating_add(amount) > limit {
            self.money_note(format!(
                "ESTATES money: a credit of ${amount} would pass the wallet limit (${limit}): refused"
            ));
            return false;
        }
        let Some(purse) = self.parts.purse.as_mut() else {
            return false;
        };
        match purse.give(n) {
            Ok(true) => {
                self.money = Some(InFlight {
                    expected: wallet + amount,
                    until: self.now + MONEY_SETTLE_MS,
                });
                self.log.push(format!("ESTATES money: credited ${amount}"));
                self.money_said.clear();
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.money_note(format!("ESTATES money: credit failed: {e}"));
                false
            }
        }
    }

    fn today(&mut self) -> Option<GameDate> {
        if !self.has(&[CLOCK_DAY, CLOCK_MONTH, CLOCK_YEAR]) {
            return None;
        }
        let day = self.clock_u32(CLOCK_DAY)?;
        let month = self.clock_u32(CLOCK_MONTH)?;
        let year = self.clock_u32(CLOCK_YEAR)? as i32;
        GameDate::new(year, month.checked_add(1)?, day)
    }

    fn clock(&mut self) -> Option<Clock> {
        let date = self.today()?;
        let hour = self.clock_u32(run2::CLOCK_HOURS).filter(|h| *h < 24)?;
        let minute = self.clock_u32(run2::CLOCK_MINUTES).filter(|m| *m < 60)?;
        Some(Clock { date, hour, minute })
    }

    fn add_time(&mut self, hours: u32, minutes: u32) -> bool {
        let mut a = Args::new();
        a.u32(hours).u32(minutes).u32(0);
        self.parts.game.call(run2::CLOCK_ADD, &a, 0).is_some()
    }

    fn autosave(&mut self) -> bool {
        if !self.has(&[run2::AUTOSAVE, run2::AUTOSAVE_BUSY]) {
            return false;
        }
        let g = self.parts.game.as_mut();
        if g.call(run2::AUTOSAVE_BUSY, &Args::new(), 1)
            .map(|r| r.bool())
            != Some(false)
        {
            return false;
        }
        g.call(run2::AUTOSAVE, &Args::new(), 1).map(|r| r.bool()) == Some(true)
    }

    fn real_seconds(&mut self) -> u64 {
        self.now / 1000
    }

    fn is_calm(&mut self) -> bool {
        self.seen.calm
    }

    fn progress_percent(&mut self) -> u32 {
        0
    }

    fn player_position(&mut self) -> Option<[f32; 3]> {
        if !self.has(&[run2::PLAYER_PED, run2::ENTITY_COORDS]) {
            return None;
        }
        let ped = self.ped()?;
        run4::coords(self.parts.game.as_mut(), ped).filter(|p| p.iter().all(|v| v.is_finite()))
    }

    fn event_context(&mut self, month_of_year: u32) -> Context {
        let max_wanted = std::mem::replace(&mut self.max_wanted, self.seen.wanted);
        Context {
            max_wanted: max_wanted.min(5),
            month_of_year,
            ..Context::default()
        }
    }

    fn notify(&mut self, text: &str) {
        self.log.push(format!("ESTATES notice: {text}"));
        if let Some(n) = self.parts.notices.as_mut() {
            if n.can_show_text() {
                n.show_text(text, NOTICE_MS);
            }
        }
    }

    fn enter_interior(&mut self, interior: &str) -> bool {
        if self.mover.busy() {
            return false;
        }
        let Some(key) = pool::parse_key(interior) else {
            self.log.push(format!(
                "ESTATES enter: the catalog interior {interior:?} is not a pool key (hex)"
            ));
            return false;
        };
        let near = self.player_position();
        let records = self.records();
        let Some(target) = pool::nearest(&records, key, near) else {
            self.log.push(format!(
                "ESTATES enter: interior {key:016x} is not in the pool now"
            ));
            return false;
        };
        if !target.contains(target.pos) {
            // its spot is not inside its own box: the record is not read right, nobody is moved
            if self.odd_boxes.insert(key) {
                self.log.push(format!(
                    "ESTATES enter: interior {key:016x} has its spot outside its own box: not entered"
                ));
            }
            return false;
        }
        let boxes = pool::named(&records, key).map(|r| (r.min, r.max)).collect();
        self.start_move(target.pos, Goal::Inside(boxes), false)
    }

    fn leave_interior(&mut self, door: [f32; 3]) -> bool {
        if self.mover.busy() {
            return false;
        }
        self.start_move(door, Goal::Near, false)
    }

    fn player_in_interior(&mut self, interior: &str) -> bool {
        let Some(key) = pool::parse_key(interior) else {
            return false;
        };
        let Some(at) = self.player_position() else {
            return false;
        };
        let records = self.records();
        let inside = pool::named(&records, key).any(|r| r.contains(at));
        inside
    }

    fn tracked_vehicles(&mut self) -> Vec<Tracked> {
        self.fleet
            .vehicles()
            .iter()
            .map(|v| Tracked {
                key: v.key,
                pos: v.pos,
            })
            .collect()
    }

    fn move_vehicle(&mut self, _key: u32, _to: [f32; 3]) -> bool {
        false // not proven: a parked car that is not streamed in has no entity to move
    }

    fn skip_time(&mut self, hours_forward: u32) -> bool {
        if hours_forward == 0 {
            return true;
        }
        if hours_forward > 24 {
            return false;
        }
        self.add_time(hours_forward, 0)
    }

    fn calm(&self) -> bool {
        self.seen.calm
    }

    fn apply_rest(&mut self, _level: u8) -> bool {
        false // no health or armour command is known yet
    }

    fn item_count(&self, _id: &str) -> u32 {
        0
    }

    fn take_item(&mut self, _id: &str, _count: u32) -> bool {
        false
    }

    fn give_item(&mut self, _id: &str, _count: u32) -> bool {
        false
    }

    fn travel_to(&mut self, pos: [f32; 3]) -> bool {
        if self.mover.busy() {
            return false;
        }
        self.start_move(pos, Goal::Near, true)
    }

    fn in_vehicle(&self) -> bool {
        self.seen.in_vehicle
    }

    fn in_any_interior(&self) -> bool {
        self.seen.any_interior
    }

    fn set_furnishing(&mut self, property: &str, set: &str, active: bool) -> bool {
        if !self.has(&[SET_ON, SET_OFF]) {
            return false;
        }
        let set_key = match u32::from_str_radix(set, 16) {
            Ok(k) if set.len() == 8 => k,
            _ => {
                self.log.push(format!(
                    "ESTATES furnishing: set {set:?} is not an 8-digit hex key: not switched"
                ));
                return false;
            }
        };
        let Some(key) = self
            .parts
            .interiors
            .get(property)
            .and_then(|i| pool::parse_key(i))
        else {
            return false;
        };
        let near = self.player_position();
        let records = self.records();
        let Some(rec) = pool::nearest(&records, key, near).filter(|r| r.ready()) else {
            return false; // the interior is not loaded: tried again on arrival
        };
        // the cache may be a moment old: the slot must still hold the same, loaded record
        let fresh = self
            .parts
            .pool
            .as_ref()
            .and_then(|l| pool::read_all(self.parts.mem.as_ref(), l).ok())
            .and_then(|all| all.into_iter().find(|r| r.slot == rec.slot));
        if !fresh.is_some_and(|f| f.handle == rec.handle && f.name == rec.name && f.ready()) {
            self.log.push(format!(
                "ESTATES furnishing: interior {key:016x} changed since it was read: not switched"
            ));
            return false;
        }
        let mut a = Args::new();
        a.u32(rec.handle).u32(set_key);
        let name = if active { SET_ON } else { SET_OFF };
        let done = self.parts.game.call(name, &a, 0).is_some();
        if done {
            self.log.push(format!(
                "ESTATES furnishing: {set} {} in interior {key:016x}",
                if active { "on" } else { "off" }
            ));
        }
        done
    }

    fn move_state(&mut self) -> MoveState {
        self.mover.state()
    }
}

#[cfg(test)]
mod tests {
    use super::super::mover::tests::{FakeGame, PED};
    use super::super::pool::tests::{house, layout, world, FakeMem};
    use super::*;
    use crate::money::{Snapshot, Stack};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct PurseLog {
        /// The game's own count (the wallet on screen).
        wallet: i64,
        bank: i64,
        /// Further stacks besides the wallet and bank stack (bank, other groups).
        extra: Vec<i64>,
        takes: Vec<u32>,
        gives: Vec<u32>,
        refuse: bool,
    }

    #[derive(Clone, Default)]
    struct FakePurse(Arc<Mutex<PurseLog>>);

    impl Purse for FakePurse {
        fn read(&mut self) -> Result<Snapshot, String> {
            let p = self.0.lock().unwrap();
            let mut stacks = vec![
                Stack {
                    count: p.wallet,
                    head: vec![],
                },
                Stack {
                    count: p.bank,
                    head: vec![],
                },
            ];
            stacks.extend(p.extra.iter().map(|c| Stack {
                count: *c,
                head: vec![],
            }));
            Ok(Snapshot {
                total: p.wallet,
                stacks,
            })
        }
        fn give(&mut self, n: u32) -> Result<bool, String> {
            let mut p = self.0.lock().unwrap();
            p.gives.push(n);
            Ok(!p.refuse)
        }
        fn take(&mut self, n: u32) -> Result<bool, String> {
            let mut p = self.0.lock().unwrap();
            p.takes.push(n);
            Ok(!p.refuse)
        }
        fn adjust_stack(&mut self, _: usize, _: i64, _: i64) -> Result<i64, String> {
            Err("not in the test".into())
        }
    }

    #[derive(Default)]
    struct FakeNotices(Arc<Mutex<Vec<String>>>);
    impl Engine for FakeNotices {
        fn entity(&mut self, _: Handle) -> usize {
            0
        }
        fn read_u64(&self, _: usize) -> Option<u64> {
            None
        }
        fn read_u8(&self, _: usize) -> Option<u8> {
            None
        }
        fn show_text(&mut self, text: &str, _: f32) -> bool {
            self.0.lock().unwrap().push(text.into());
            true
        }
        fn can_show_text(&self) -> bool {
            true
        }
        fn can_read_entities(&self) -> bool {
            false
        }
    }

    const KEY: u64 = 0xA1B2_C3D4_E5F6_0718;
    const ROOM: [f32; 3] = [100.0, 200.0, 10.0];

    /// Everything configured: clock, wanted, interiors, sets, money with a wallet limit.
    fn full() -> (GameHost, Arc<Mutex<PurseLog>>, Arc<Mutex<Vec<String>>>) {
        let mut g = FakeGame::new().with(&[
            run2::CLOCK_HOURS,
            run2::CLOCK_MINUTES,
            run2::CLOCK_ADD,
            SET_ON,
            SET_OFF,
        ]);
        g.answer(CLOCK_DAY, &[9]);
        g.answer(CLOCK_MONTH, &[4]);
        g.answer(CLOCK_YEAR, &[2026]);
        g.answer(run2::CLOCK_HOURS, &[22]);
        g.answer(run2::CLOCK_MINUTES, &[30]);
        g.answer(WANTED, &[0]);
        g.answer(INTERIOR_OF, &[0]);
        g.answer(IN_VEHICLE, &[0]);
        g.answer(run2::AUTOSAVE_BUSY, &[0]);
        g.answer(run2::AUTOSAVE, &[1]);
        g.pos = [0.0, 0.0, 0.0];
        let purse = FakePurse::default();
        purse.0.lock().unwrap().wallet = 5_000;
        purse.0.lock().unwrap().bank = 2_500_000;
        let notes = FakeNotices::default();
        let (pl, nl) = (purse.0.clone(), notes.0.clone());
        let mem = world(
            16,
            &[house(2, KEY, ROOM), house(9, KEY, [5000.0, 0.0, 0.0])],
        );
        let host = GameHost::new(Parts {
            game: shared(g),
            mem: Box::new(mem),
            purse: Some(Box::new(purse)),
            notices: Some(Box::new(notes)),
            pool: Some(layout()),
            fleet: None,
            wallet_limit: Some(20_000),
            interiors: [("villa".to_string(), format!("{KEY:016x}"))].into(),
            pause_cells: vec![],
        });
        (host, pl, nl)
    }

    /// Nothing configured but the player's position.
    fn bare() -> GameHost {
        let mut g = FakeGame::new();
        g.have
            .retain(|n| n == run2::PLAYER_PED || n == run2::ENTITY_COORDS);
        GameHost::new(Parts {
            game: shared(g),
            mem: Box::new(FakeMem::default()),
            purse: None,
            notices: None,
            pool: None,
            fleet: None,
            wallet_limit: None,
            interiors: HashMap::new(),
            pause_cells: vec![],
        })
    }

    /// The fake game, shared with the test so it can be changed under the host.
    struct Shared(Arc<Mutex<FakeGame>>);

    impl Game for Shared {
        fn available(&self, name: &str) -> bool {
            self.0.lock().unwrap().available(name)
        }
        fn call(
            &mut self,
            name: &str,
            args: &Args,
            results: u32,
        ) -> Option<crate::natives::Results> {
            self.0.lock().unwrap().call(name, args, results)
        }
    }

    thread_local! {
        static GAME: std::cell::RefCell<Option<Arc<Mutex<FakeGame>>>> = const { std::cell::RefCell::new(None) };
    }

    /// Wraps a fake game for a host and keeps a handle to it for [`game`].
    fn shared(g: FakeGame) -> Box<Shared> {
        let a = Arc::new(Mutex::new(g));
        GAME.with(|c| *c.borrow_mut() = Some(a.clone()));
        Box::new(Shared(a))
    }

    /// The fake game of the host built last on this test's thread.
    fn game(_h: &mut GameHost) -> std::sync::MutexGuard<'static, FakeGame> {
        let a = GAME.with(|c| c.borrow().clone()).expect("a host was built");
        // a few bytes per call, in tests only
        let leaked: &'static Arc<Mutex<FakeGame>> = Box::leak(Box::new(a));
        leaked.lock().unwrap()
    }

    fn frames(h: &mut GameHost, from: u64, to: u64) {
        let mut t = from;
        while t <= to {
            game(h).now = t;
            h.begin(t);
            h.drive();
            t += 50;
        }
    }

    #[test]
    fn the_report_names_every_missing_entry_and_full_setup_is_ready() {
        let r = bare().report();
        for needle in [
            CLOCK_DAY,
            WANTED,
            IN_VEHICLE,
            INTERIOR_OF,
            SET_ON,
            "QRY_INT_HDR",
            "wallet_limit",
            "UI_SHOW_TEXT",
        ] {
            assert!(r.iter().any(|l| l.contains(needle)), "{needle}: {r:#?}");
        }
        assert!(r
            .iter()
            .any(|l| l.starts_with("ESTATES player position: ready")));
        let (h, _, _) = full();
        let r = h.report();
        assert!(
            r.iter().any(|l| l == "ESTATES game date and clock: ready"),
            "{r:#?}"
        );
        assert!(
            r.iter().any(|l| l == "ESTATES entering an interior: ready"),
            "{r:#?}"
        );
    }

    #[test]
    fn without_entries_every_method_refuses_safely() {
        let mut h = bare();
        h.begin(0);
        assert_eq!(h.available_money(), 0);
        assert!(!h.charge(1) && !h.credit(1));
        assert!(h.charge(0) && h.credit(0), "nothing to do is done");
        assert!(h.today().is_none() && h.clock().is_none());
        assert!(!h.add_time(1, 0) && !h.skip_time(1) && !h.autosave());
        assert!(!h.is_calm() && !h.calm(), "unknown is not calm");
        assert!(!h.in_vehicle() && !h.in_any_interior());
        assert!(!h.enter_interior(&format!("{KEY:016x}")));
        assert!(!h.player_in_interior(&format!("{KEY:016x}")));
        assert!(h.tracked_vehicles().is_empty());
        assert!(!h.move_vehicle(1, [0.0; 3]));
        assert!(!h.apply_rest(2));
        assert_eq!(h.item_count("x"), 0);
        assert!(!h.take_item("x", 1) && !h.give_item("x", 1) && h.carried_items().is_empty());
        assert!(!h.set_furnishing("villa", "0000abcd", true));
        assert_eq!(h.move_state(), MoveState::Idle);
        assert!(h.player_position().is_some() && h.ready());
        h.notify("hello");
        assert!(
            h.take_log().iter().any(|l| l.contains("hello")),
            "notices still logged"
        );
        // without the position commands there is no game to play
        let mut g = FakeGame::new();
        g.have.clear();
        let mut h = GameHost {
            parts: Parts {
                game: shared(g),
                ..bare().parts
            },
            ..bare()
        };
        assert!(!h.ready());
        assert!(!h.travel_to([1.0; 3]), "a move without commands is refused");
    }

    #[test]
    fn the_clock_date_calm_and_save_come_from_the_commands() {
        let (mut h, _, _) = full();
        h.begin(0);
        assert_eq!(h.today(), GameDate::new(2026, 5, 9));
        let c = h.clock().unwrap();
        assert_eq!((c.hour, c.minute), (22, 30));
        assert!(h.calm() && h.is_calm());
        assert!(h.autosave());
        game(&mut h).answer(run2::AUTOSAVE_BUSY, &[1]);
        assert!(!h.autosave(), "busy: not asked");
        game(&mut h).answer(WANTED, &[2]);
        h.begin(100);
        assert!(!h.calm());
        game(&mut h).answer(WANTED, &[0]);
        h.begin(200);
        assert_eq!(
            h.event_context(5).max_wanted,
            2,
            "the month's highest level"
        );
        assert_eq!(h.event_context(6).max_wanted, 0);
        assert!(h.skip_time(3) && !h.skip_time(25));
        assert!(game(&mut h).calls.iter().any(|c| c == run2::CLOCK_ADD));
        game(&mut h).answer(CLOCK_MONTH, &[12]);
        assert!(h.today().is_none(), "a month the calendar does not know");
    }

    #[test]
    fn money_comes_from_the_wallet_only_and_never_more_than_it_holds() {
        let (mut h, p, _) = full();
        h.begin(0);
        assert_eq!(h.available_money(), 5_000, "the bank stack does not count");
        assert!(!h.charge(5_001), "more than the wallet");
        assert!(p.lock().unwrap().takes.is_empty(), "the game was not asked");
        assert!(h.charge(2_000));
        // the game has not applied it yet: the mod already counts it
        assert_eq!(h.available_money(), 3_000);
        assert!(!h.charge(3_500));
        p.lock().unwrap().wallet = 3_000;
        assert_eq!(h.available_money(), 3_000);
        assert!(!h.charge(-5) && !h.charge(i64::MAX));
        // a credit counts only once the game shows it, and never past the limit
        assert!(h.credit(1_000));
        assert_eq!(h.available_money(), 3_000);
        p.lock().unwrap().wallet = 4_000;
        h.begin(10_000);
        assert_eq!(h.available_money(), 4_000);
        assert!(!h.credit(16_001), "would pass the wallet limit");
        assert!(h.take_log().iter().any(|l| l.contains("wallet limit")));
        p.lock().unwrap().refuse = true;
        assert!(!h.charge(10) && !h.credit(10));
    }

    #[test]
    fn the_wallet_is_the_games_count_not_a_split_of_the_stacks_by_size() {
        // the measured shape (made-up tags and order): the stacks below the old bank size sum to
        // 1,122,636, the screen and the game's count say 831
        let (mut h, p, _) = full();
        {
            let mut l = p.lock().unwrap();
            l.wallet = 831;
            l.bank = 0;
            l.extra = crate::money::measured_shape()
                .into_iter()
                .map(|(c, _)| c)
                .filter(|c| *c != 831)
                .collect();
        }
        h.begin(0);
        assert_eq!(h.available_money(), 831);
        assert!(!h.charge(832), "never more than the wallet on screen");
        assert!(p.lock().unwrap().takes.is_empty());
        assert!(h.charge(831));
        assert_eq!(p.lock().unwrap().takes, vec![831]);
        assert_eq!(h.available_money(), 0, "the loss counts at once");
        // a negative count from the game is not a wallet
        p.lock().unwrap().wallet = -1;
        h.begin(10_000);
        assert_eq!(h.available_money(), 0);
        assert!(!h.charge(1));
        assert!(h.take_log().iter().any(|l| l.contains("wallet of -1")));
    }

    #[test]
    fn a_refused_credit_retried_every_tick_is_logged_once_per_amount() {
        let (mut h, p, _) = full();
        h.begin(0);
        for _ in 0..5 {
            assert!(!h.credit(16_000));
        }
        assert!(!h.credit(17_000));
        let limit = |h: &mut GameHost| {
            h.take_log()
                .iter()
                .filter(|l| l.contains("wallet limit"))
                .count()
        };
        assert_eq!(limit(&mut h), 2, "once for each amount");
        // after it went through, the same refusal is news again
        assert!(h.credit(100));
        p.lock().unwrap().wallet = 5_100;
        h.begin(10_000);
        assert!(!h.credit(16_000));
        assert_eq!(limit(&mut h), 1);
    }

    #[test]
    fn a_change_the_game_never_shows_is_logged() {
        let (mut h, _, _) = full();
        h.begin(0);
        assert!(h.charge(100));
        h.begin(5_000);
        assert_eq!(h.available_money(), 5_000);
        assert!(h
            .take_log()
            .iter()
            .any(|l| l.contains("expected the wallet at 4900")));
    }

    #[test]
    fn entering_goes_to_the_nearest_record_of_the_key_and_is_done_inside_its_box() {
        let (mut h, _, _) = full();
        h.begin(0);
        let key = format!("{KEY:016x}");
        assert!(!h.player_in_interior(&key));
        assert!(h.enter_interior(&key));
        assert_eq!(h.move_state(), MoveState::Busy);
        assert!(
            !h.enter_interior(&key) && !h.leave_interior([0.0; 3]),
            "one move at a time"
        );
        frames(&mut h, 0, 3_000);
        assert_eq!(h.move_state(), MoveState::Done);
        assert_eq!(game(&mut h).pos, ROOM, "the near house, not the far copy");
        assert!(h.player_in_interior(&key));
        // leaving to a door spot
        assert!(h.leave_interior([110.0, 220.0, 9.0]));
        frames(&mut h, 3_000, 6_000);
        assert_eq!(h.move_state(), MoveState::Done);
        assert!(!h.player_in_interior(&key));
        // a key the pool does not hold, or not a key at all
        assert!(!h.enter_interior("00000000000000ff"));
        assert!(!h.enter_interior("sample_villa_room"));
        assert!(h.take_log().iter().any(|l| l.contains("not a pool key")));
    }

    #[test]
    fn entering_needs_the_player_on_foot_and_travel_may_take_the_vehicle() {
        let (mut h, _, _) = full();
        game(&mut h).seated = true;
        game(&mut h).answer(IN_VEHICLE, &[1]);
        h.begin(0);
        assert!(h.in_vehicle());
        assert!(!h.enter_interior(&format!("{KEY:016x}")));
        assert!(h.travel_to([50.0, 50.0, 1.0]));
        frames(&mut h, 0, 3_000);
        assert_eq!(h.move_state(), MoveState::Done);
    }

    #[test]
    fn furnishing_switches_a_hex_set_in_a_loaded_interior_only() {
        let (mut h, _, _) = full();
        h.begin(0);
        assert!(h.set_furnishing("villa", "0badc0de", true));
        assert!(h.set_furnishing("villa", "0badc0de", false));
        let calls = game(&mut h).calls.clone();
        assert!(calls.iter().any(|c| c == SET_ON) && calls.iter().any(|c| c == SET_OFF));
        assert!(!h.set_furnishing("villa", "kitchen", true), "not a key");
        assert!(
            !h.set_furnishing("nowhere", "0badc0de", true),
            "no interior"
        );
        // an interior that is not loaded is not touched
        let mut cold = house(2, KEY, ROOM);
        cold.6 = 1;
        h.parts.mem = Box::new(world(16, &[cold]));
        h.pools.invalidate();
        assert!(!h.set_furnishing("villa", "0badc0de", true));
    }

    #[test]
    fn an_interior_whose_spot_is_outside_its_own_box_is_refused_and_told_once() {
        let (mut h, _, _) = full();
        let mut odd = house(2, KEY, ROOM);
        odd.4 = [0.0; 3];
        odd.5 = [1.0; 3];
        h.parts.mem = Box::new(world(16, &[odd]));
        h.pools.invalidate();
        h.begin(0);
        let key = format!("{KEY:016x}");
        assert!(!h.enter_interior(&key) && !h.enter_interior(&key));
        assert_eq!(h.move_state(), MoveState::Idle, "nobody was moved");
        let told = h
            .take_log()
            .iter()
            .filter(|l| l.contains("outside its own box"))
            .count();
        assert_eq!(told, 1);
    }

    #[test]
    fn a_stopped_move_gives_the_focus_back_and_counts_as_failed() {
        let (mut h, _, _) = full();
        h.begin(0);
        assert!(h.travel_to([50.0, 50.0, 1.0]));
        h.abort_move();
        assert_eq!(h.move_state(), MoveState::Failed);
        assert_eq!(game(&mut h).calls.last().unwrap(), run4::FOCUS_CLEAR);
        h.abort_move();
        assert!(h.take_log().iter().any(|l| l.contains("stopped")));
    }

    #[test]
    fn furnishing_refuses_an_interior_that_was_replaced_since_the_last_read() {
        let (mut h, _, _) = full();
        h.begin(0);
        assert!(
            h.set_furnishing("villa", "0badc0de", true),
            "fills the cache"
        );
        // the slot now holds another generation of the record; the cache has not seen it
        let mut newer = house(2, KEY, ROOM);
        newer.1 = 4;
        h.parts.mem = Box::new(world(16, &[newer]));
        assert!(!h.set_furnishing("villa", "0badc0de", false));
        assert!(
            !game(&mut h).calls.iter().any(|c| c == SET_OFF),
            "no command was sent"
        );
        assert!(h.take_log().iter().any(|l| l.contains("changed")));
    }

    #[test]
    fn notices_reach_the_screen_and_the_log_and_any_interior_is_read() {
        let (mut h, _, shown) = full();
        h.notify("Bought");
        assert_eq!(shown.lock().unwrap().as_slice(), ["Bought".to_string()]);
        game(&mut h).answer(INTERIOR_OF, &[0x305]);
        h.begin(0);
        assert!(h.in_any_interior());
        assert_eq!(h.real_seconds(), 0);
        h.begin(61_500);
        assert_eq!(h.real_seconds(), 61);
        let _ = PED;
    }

    #[test]
    fn the_pause_cells_are_read_when_configured() {
        let mut h = bare();
        assert!(!h.paused(), "cannot be told");
        let mut m = FakeMem::default();
        m.put(0x5000, &[0]);
        m.put(0x5001, &[1]);
        h.parts.mem = Box::new(m);
        h.parts.pause_cells = vec![0x5000];
        assert!(!h.paused());
        h.parts.pause_cells.push(0x5001);
        assert!(h.paused());
    }
}
