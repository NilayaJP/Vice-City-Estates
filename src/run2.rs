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

pub const ALL_COMMANDS: [&str; 7] = [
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    SkipHour,
    Save,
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
    }

    impl Game for Fake {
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
