//! Run 2 of the probe: what the game's own script commands can do for the mod.
//!
//! Three keys, each a small supervised experiment (safest first):
//!
//! * **F6** reads the player's entity, position and the clock. Nothing is changed.
//! * **F7** moves the clock forward one hour and reads it back.
//! * **F8** asks the game for an autosave and waits until it reports that it is done.
//!
//! The plan is plain logic over a [`Game`], so it is unit-tested without the game. The real game
//! is [`crate::native_game::NativeGame`], which calls the commands through [`crate::natives`].

use crate::natives::{Args, Handle, Results};

/// Names of the commands the plan uses (the private settings file maps each to its id).
pub const PLAYER_PED: &str = "PLAYER_PED_ID";
pub const ENTITY_COORDS: &str = "GET_ENTITY_COORDS";
pub const CLOCK_HOURS: &str = "GET_CLOCK_HOURS";
pub const CLOCK_MINUTES: &str = "GET_CLOCK_MINUTES";
pub const CLOCK_ADD: &str = "ADD_TO_CLOCK_TIME";
pub const AUTOSAVE: &str = "DO_AUTOSAVE";
pub const AUTOSAVE_BUSY: &str = "IS_AUTOSAVE_IN_PROGRESS";

pub const INTERIOR_LOCATION: &str = "GET_INTERIOR_LOCATION_AND_NAME";

pub const ALL_COMMANDS: [&str; 8] = [
    INTERIOR_LOCATION,
    PLAYER_PED,
    ENTITY_COORDS,
    CLOCK_HOURS,
    CLOCK_MINUTES,
    CLOCK_ADD,
    AUTOSAVE,
    AUTOSAVE_BUSY,
];

/// The game as the plan sees it.
pub trait Game {
    /// Calls a command by name; `None` if it is not available (not found, or not configured).
    fn call(&mut self, name: &str, args: &Args, results: u32) -> Option<Results>;
    /// Whether a command can be called (checked without calling it).
    fn available(&self, name: &str) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    SkipHour,
    Save,
    /// NumPad 4: list the game's interiors (where they are, their name hashes).
    Interiors,
}

/// Interior handles are `index << 7 | 1` (seen in run 2b: 32 hits at exactly that spacing).
const INTERIOR_SHIFT: u32 = 7;
/// The scan ends after this many indices in a row without an interior...
const INTERIOR_GAP: u32 = 256;
/// ...or at this index.
const INTERIOR_INDICES: u32 = 16_384;
/// Indices tried per frame, so the scan never costs a visible hitch.
const INTERIOR_PER_FRAME: u32 = 64;
/// The scan stops listing after this many interiors.
const INTERIOR_MAX: u32 = 20_000;

fn interior_handle(index: u32) -> u32 {
    index << INTERIOR_SHIFT | 1
}

/// How often the autosave state is asked, and when we give up.
const SAVE_POLL_MS: u64 = 100;
const SAVE_TIMEOUT_MS: u64 = 30_000;
/// The clock is read again this long after a skip.
const RECHECK_MS: u64 = 2_000;

#[derive(Default)]
pub struct Plan {
    save: Option<Save>,
    recheck: Option<u64>,
    scan: Option<Scan>,
}

struct Scan {
    next: u32,
    found: u32,
    misses: u32,
    /// Name hashes already listed (an interior shows up under several handles).
    seen: std::collections::HashSet<u64>,
}

struct Save {
    started: u64,
    next_poll: u64,
}

impl Plan {
    pub fn new() -> Plan {
        Plan::default()
    }

    /// One frame: runs `action` if there is one and the follow-ups that are due. `now` is in
    /// milliseconds; lines for the log are appended to `out`.
    pub fn step(
        &mut self,
        game: &mut dyn Game,
        action: Option<Action>,
        now: u64,
        out: &mut Vec<String>,
    ) {
        match action {
            Some(Action::Read) => read(game, out),
            Some(Action::Interiors) => {
                if self.scan.is_some() {
                    out.push("INTERIOR scan ignored: it is still running".into());
                } else if !game.available(INTERIOR_LOCATION) {
                    out.push(format!(
                        "INTERIOR not possible: {INTERIOR_LOCATION} is not available"
                    ));
                } else {
                    out.push("INTERIOR scan started".into());
                    self.scan = Some(Scan {
                        next: 0,
                        found: 0,
                        misses: 0,
                        seen: Default::default(),
                    });
                }
            }
            Some(Action::SkipHour) => skip_hour(game, now, &mut self.recheck, out),
            Some(Action::Save) => {
                if self.save.is_some() {
                    out.push("SAVE ignored: the last request is still running".into());
                } else {
                    self.save = start_save(game, now, out);
                }
            }
            None => {}
        }
        if let Some(scan) = &mut self.scan {
            let end = (scan.next + INTERIOR_PER_FRAME).min(INTERIOR_INDICES);
            let mut finished = false;
            for index in scan.next..end {
                if scan.found >= INTERIOR_MAX || scan.misses >= INTERIOR_GAP {
                    finished = true;
                    break;
                }
                let handle = interior_handle(index);
                scan.next = index + 1;
                let mut buf = [0u64; 3];
                let mut args = Args::new();
                args.u32(handle)
                    .ptr(buf.as_mut_ptr())
                    .ptr(buf[2..].as_mut_ptr());
                if game.call(INTERIOR_LOCATION, &args, 0).is_none() {
                    finished = true;
                    break;
                }
                if buf[2] == 0 {
                    scan.misses += 1;
                } else {
                    scan.misses = 0;
                    scan.found += 1;
                    let f = |v: u64| f32::from_bits(v as u32);
                    if scan.seen.insert(buf[2]) {
                        out.push(format!(
                        "INTERIOR handle {handle} (index {index}) at ({:.1}, {:.1}, {:.1}) name {:016X}",
                        f(buf[0]),
                        f(buf[0] >> 32),
                        f(buf[1]),
                        buf[2]
                        ));
                    }
                }
            }
            if scan.next >= INTERIOR_INDICES
                || scan.found >= INTERIOR_MAX
                || scan.misses >= INTERIOR_GAP
            {
                finished = true;
            }
            if finished {
                out.push(format!(
                    "INTERIOR scan done: {} handles ({} distinct) among {} indices",
                    scan.found,
                    scan.seen.len(),
                    scan.next
                ));
                self.scan = None;
            }
        }
        if self.recheck.is_some_and(|due| now >= due) {
            self.recheck = None;
            out.push(format!("SKIP clock {} two seconds later", clock(game)));
        }
        if let Some(save) = &mut self.save {
            if now >= save.next_poll {
                save.next_poll = now + SAVE_POLL_MS;
                match game.call(AUTOSAVE_BUSY, &Args::new(), 1).map(|r| r.bool()) {
                    Some(true) if now - save.started > SAVE_TIMEOUT_MS => {
                        out.push(format!(
                            "SAVE still busy after {} ms: giving up",
                            now - save.started
                        ));
                        self.save = None;
                    }
                    Some(true) => {}
                    Some(false) => {
                        out.push(format!("SAVE finished after {} ms", now - save.started));
                        self.save = None;
                    }
                    None => {
                        out.push("SAVE cannot ask the state any more".into());
                        self.save = None;
                    }
                }
            }
        }
    }
}

fn clock(game: &mut dyn Game) -> String {
    let hours = game.call(CLOCK_HOURS, &Args::new(), 1).map(|r| r.u32());
    let minutes = game.call(CLOCK_MINUTES, &Args::new(), 1).map(|r| r.u32());
    match (hours, minutes) {
        (Some(h), Some(m)) => format!("{h:02}:{m:02}"),
        _ => "unavailable".into(),
    }
}

fn read(game: &mut dyn Game, out: &mut Vec<String>) {
    let ped = game
        .call(PLAYER_PED, &Args::new(), 2)
        .map(|r| r.handle())
        .filter(|h| *h != Handle::default());
    let position = ped.and_then(|h| {
        let mut args = Args::new();
        args.handle(h).bool(false);
        game.call(ENTITY_COORDS, &args, 2).map(|r| r.vec3())
    });
    out.push(format!(
        "READ player entity {} position {} clock {}",
        match ped {
            Some(_) => "found",
            None => "not available",
        },
        match position {
            Some([x, y, z]) => format!("({x:.1}, {y:.1}, {z:.1})"),
            None => "unavailable".into(),
        },
        clock(game)
    ));
}

fn skip_hour(game: &mut dyn Game, now: u64, recheck: &mut Option<u64>, out: &mut Vec<String>) {
    let before = clock(game);
    let mut args = Args::new();
    args.u32(1).u32(0).u32(0);
    if game.call(CLOCK_ADD, &args, 0).is_none() {
        out.push(format!(
            "SKIP not possible: {CLOCK_ADD} is not available (clock {before})"
        ));
        return;
    }
    out.push(format!(
        "SKIP clock {before} -> {} right after the call",
        clock(game)
    ));
    *recheck = Some(now + RECHECK_MS);
}

fn start_save(game: &mut dyn Game, now: u64, out: &mut Vec<String>) -> Option<Save> {
    let busy = game.call(AUTOSAVE_BUSY, &Args::new(), 1).map(|r| r.bool());
    if busy != Some(false) {
        out.push(format!(
            "SAVE not started: state before the call is {busy:?}"
        ));
        return None;
    }
    match game.call(AUTOSAVE, &Args::new(), 1).map(|r| r.bool()) {
        Some(true) => {
            out.push("SAVE requested (the game accepted it)".into());
            Some(Save {
                started: now,
                next_poll: now + SAVE_POLL_MS,
            })
        }
        Some(false) => {
            out.push("SAVE refused by the game (returned false)".into());
            None
        }
        None => {
            out.push(format!("SAVE not possible: {AUTOSAVE} is not available"));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game with a clock, a player and an autosave that takes a while.
    #[derive(Default)]
    struct Fake {
        minutes: u32,
        autosave_ends_at: Option<u32>,
        polls: u32,
        calls: Vec<String>,
        missing: Vec<&'static str>,
        refuse_save: bool,
        never_finish: bool,
        interior_calls: u32,
    }

    impl Game for Fake {
        fn available(&self, name: &str) -> bool {
            !self.missing.contains(&name)
        }

        fn call(&mut self, name: &str, args: &Args, _results: u32) -> Option<Results> {
            if self.missing.contains(&name) {
                return None;
            }
            self.calls.push(name.to_string());
            let mut r = Results::default();
            match name {
                PLAYER_PED => r.0[0] = 0x1234,
                ENTITY_COORDS => {
                    assert_eq!(args.cells(), &[0x1234, 0, 0], "handle then the false flag");
                    r.0[0] = 10.0f32.to_bits() as u64 | (20.0f32.to_bits() as u64) << 32;
                    r.0[1] = 30.0f32.to_bits() as u64;
                }
                CLOCK_HOURS => r.0[0] = (self.minutes / 60 % 24) as u64,
                CLOCK_MINUTES => r.0[0] = (self.minutes % 60) as u64,
                CLOCK_ADD => {
                    assert_eq!(args.cells(), &[1, 0, 0]);
                    self.minutes += 60;
                }
                AUTOSAVE => {
                    r.0[0] = !self.refuse_save as u64;
                    if !self.refuse_save {
                        self.autosave_ends_at = Some(3);
                    }
                }
                AUTOSAVE_BUSY => {
                    let busy = self.autosave_ends_at.is_some();
                    if busy && !self.never_finish {
                        self.polls += 1;
                        if self.polls >= self.autosave_ends_at.unwrap() {
                            self.autosave_ends_at = None;
                        }
                    }
                    r.0[0] = busy as u64;
                }
                INTERIOR_LOCATION => {
                    // args: handle, pointer to the vector (two cells), pointer to the name cell
                    let (handle, vec_out, name_out) = (
                        args.cells()[0] as u32,
                        args.cells()[1] as *mut u64,
                        args.cells()[2] as *mut u64,
                    );
                    self.interior_calls += 1;
                    if handle == interior_handle(7) || handle == interior_handle(40) {
                        // SAFETY: the plan passes pointers into its own buffer.
                        unsafe {
                            *vec_out = 1.5f32.to_bits() as u64 | (2.5f32.to_bits() as u64) << 32;
                            *vec_out.add(1) = 3.5f32.to_bits() as u64;
                            *name_out = 0xABCD_0000 + u64::from(handle);
                        }
                    }
                }
                other => panic!("unexpected command {other}"),
            }
            Some(r)
        }
    }

    fn run(plan: &mut Plan, game: &mut Fake, action: Option<Action>, now: u64) -> Vec<String> {
        let mut out = Vec::new();
        plan.step(game, action, now, &mut out);
        out
    }

    #[test]
    fn read_reports_player_position_and_clock() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                minutes: 13 * 60 + 5,
                ..Fake::default()
            },
        );
        let out = run(&mut plan, &mut game, Some(Action::Read), 0);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].contains("(10.0, 20.0, 30.0)") && out[0].contains("13:05"),
            "{out:?}"
        );
        assert!(
            !game.calls.contains(&CLOCK_ADD.to_string()),
            "reading changes nothing"
        );
    }

    #[test]
    fn a_missing_command_is_reported_not_fatal() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                missing: vec![PLAYER_PED, CLOCK_MINUTES],
                ..Fake::default()
            },
        );
        let out = run(&mut plan, &mut game, Some(Action::Read), 0);
        assert!(
            out[0].contains("not available") && out[0].contains("unavailable"),
            "{out:?}"
        );
        let mut game = Fake {
            missing: vec![CLOCK_ADD],
            ..Fake::default()
        };
        let out = run(&mut plan, &mut game, Some(Action::SkipHour), 0);
        assert!(out[0].contains("not possible"), "{out:?}");
    }

    #[test]
    fn skipping_an_hour_is_read_back_now_and_two_seconds_later() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                minutes: 8 * 60,
                ..Fake::default()
            },
        );
        let out = run(&mut plan, &mut game, Some(Action::SkipHour), 1000);
        assert!(out[0].contains("08:00 -> 09:00"), "{out:?}");
        assert!(run(&mut plan, &mut game, None, 2500).is_empty());
        let out = run(&mut plan, &mut game, None, 3000);
        assert!(out[0].contains("09:00 two seconds later"), "{out:?}");
        assert!(
            run(&mut plan, &mut game, None, 9000).is_empty(),
            "only once"
        );
    }

    #[test]
    fn a_save_is_polled_until_the_game_is_done() {
        let (mut plan, mut game) = (Plan::new(), Fake::default());
        let out = run(&mut plan, &mut game, Some(Action::Save), 0);
        assert!(out[0].contains("requested"), "{out:?}");
        // a second press while it runs is ignored
        assert!(run(&mut plan, &mut game, Some(Action::Save), 50)[0].contains("ignored"));
        let mut lines = Vec::new();
        for t in (100..=1000).step_by(50) {
            lines.extend(run(&mut plan, &mut game, None, t));
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("SAVE finished after"), "{lines:?}");
        assert!(run(&mut plan, &mut game, None, 5000).is_empty());
    }

    #[test]
    fn a_save_that_never_ends_is_given_up_on() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                never_finish: true,
                ..Fake::default()
            },
        );
        run(&mut plan, &mut game, Some(Action::Save), 0);
        let mut last = Vec::new();
        for t in (100..=31_000).step_by(100) {
            let out = run(&mut plan, &mut game, None, t);
            if !out.is_empty() {
                last = out;
            }
        }
        assert!(last[0].contains("giving up"), "{last:?}");
    }

    #[test]
    fn the_interior_scan_lists_valid_handles_a_slice_per_frame() {
        let (mut plan, mut game) = (Plan::new(), Fake::default());
        let out = run(&mut plan, &mut game, Some(Action::Interiors), 0);
        assert_eq!(out[0], "INTERIOR scan started");
        assert_eq!(
            game.interior_calls, INTERIOR_PER_FRAME,
            "one slice in the first frame"
        );
        let mut lines = out;
        let mut frames = 1;
        while !lines.last().unwrap().contains("scan done") {
            lines.extend(run(&mut plan, &mut game, None, frames * 16));
            frames += 1;
            assert!(frames < 200);
        }
        assert!(
            lines
                .iter()
                .any(|l| l
                    == "INTERIOR handle 897 (index 7) at (1.5, 2.5, 3.5) name 00000000ABCD0381"),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("(index 40)")), "{lines:?}");
        assert!(
            lines
                .last()
                .unwrap()
                .contains("2 handles (2 distinct) among 297 indices"),
            "stops after a long gap past the last interior: {lines:?}"
        );
        assert!(game.interior_calls < 400, "{}", game.interior_calls);
        assert!(run(&mut plan, &mut game, None, 99_999).is_empty());
        // a second scan can start again; a missing command is reported
        assert_eq!(
            run(&mut plan, &mut game, Some(Action::Interiors), 0)[0],
            "INTERIOR scan started"
        );
        let mut plan = Plan::new();
        let mut game = Fake {
            missing: vec![INTERIOR_LOCATION],
            ..Fake::default()
        };
        assert!(run(&mut plan, &mut game, Some(Action::Interiors), 0)[0].contains("not available"));
        assert_eq!(
            game.interior_calls, 0,
            "nothing is called when the command is missing"
        );
    }

    #[test]
    fn a_refused_save_or_a_busy_state_does_not_start_polling() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                refuse_save: true,
                ..Fake::default()
            },
        );
        assert!(run(&mut plan, &mut game, Some(Action::Save), 0)[0].contains("refused"));
        let polls_before = game.calls.len();
        assert!(run(&mut plan, &mut game, None, 500).is_empty());
        assert_eq!(game.calls.len(), polls_before, "no polling after a refusal");
        let mut game = Fake {
            missing: vec![AUTOSAVE_BUSY],
            ..Fake::default()
        };
        assert!(run(&mut plan, &mut game, Some(Action::Save), 0)[0].contains("not started"));
    }
}
