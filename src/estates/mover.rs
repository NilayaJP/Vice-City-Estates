//! Moving the player for the mod, over several frames, the way run 4's teleport does it: the world
//! around the target is kept loaded (focus and collision requested every frame), the ground at the
//! target is probed until it is there (or 10 seconds pass, then nothing is moved), the player is
//! put there, and two seconds later the end position is checked against what the move was for.
//!
//! A move that ends somewhere it should not (the player fell, landed outside the box) puts the
//! player back where it started, through the same wait for the ground, and still counts as failed.
//! The player is looked up every frame: a different one (death, a vehicle) stops the move.
//!
//! Only one move runs at a time. Its outcome ([`MoveState`]) stays readable until the next move
//! starts, which is what [`crate::core::controller::Host::move_state`] wants.

use crate::core::controller::MoveState;
use crate::natives::{Args, Handle};
use crate::run2::Game;
use crate::run4::{
    self, call_clear_focus, coords, probe_ground, COLLISION_A, COLLISION_B, FOCUS_POS, GROUND_Z,
    SET_COORDS,
};

const PROBE_EVERY_MS: u64 = 100;
const SECOND_REQUEST_MS: u64 = 2_500;
const TIMEOUT_MS: u64 = 10_000;
const SETTLE_CHECK_MS: u64 = 300;
const SETTLE_END_MS: u64 = 2_000;
/// The game puts an entity a little higher than asked; offsets in this range are corrected once
/// per move (the correction starts at zero for every move).
const BIAS_MIN: f32 = 0.2;
const BIAS_MAX: f32 = 3.0;
/// "At the target": this close on the ground plane, and this close in height.
const NEAR_FLAT: f32 = 3.0;
const NEAR_HEIGHT: f32 = 4.0;

/// The commands a move needs (besides the player's position commands).
pub const COMMANDS: [&str; 7] = [
    run4::PLAYER_VEHICLE,
    SET_COORDS,
    FOCUS_POS,
    run4::FOCUS_CLEAR,
    COLLISION_A,
    GROUND_Z,
    crate::run2::PLAYER_PED,
];

/// Where the move must end to count as done.
#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    /// Near the target (an outdoor spot).
    Near,
    /// Inside one of these boxes (min, max): the interior.
    Inside(Vec<([f32; 3], [f32; 3])>),
}

impl Goal {
    fn reached(&self, target: [f32; 3], at: [f32; 3]) -> bool {
        match self {
            Goal::Near => {
                let flat = ((at[0] - target[0]).powi(2) + (at[1] - target[1]).powi(2)).sqrt();
                flat <= NEAR_FLAT && (at[2] - target[2]).abs() <= NEAR_HEIGHT
            }
            Goal::Inside(boxes) => boxes
                .iter()
                .any(|(min, max)| (0..3).all(|i| at[i] >= min[i] && at[i] <= max[i])),
        }
    }
}

struct Job {
    target: [f32; 3],
    goal: Goal,
    mover: Handle,
    started: u64,
    next_probe: u64,
    second_request: bool,
    moved_at: Option<u64>,
    checked: bool,
    z_bias: f32,
    /// Where the move started, to go back to when it fails (`None`: unknown, or this is the way
    /// back itself).
    origin: Option<[f32; 3]>,
    /// This move puts the player back after a failed one.
    back: bool,
}

impl Job {
    fn new(target: [f32; 3], goal: Goal, mover: Handle, now: u64, origin: Option<[f32; 3]>) -> Job {
        Job {
            target,
            goal,
            mover,
            started: now,
            next_probe: now,
            second_request: false,
            moved_at: None,
            checked: false,
            z_bias: 0.0,
            origin,
            back: false,
        }
    }
}

#[derive(Default)]
pub struct Mover {
    job: Option<Job>,
    last: Option<bool>,
}

impl Mover {
    pub fn new() -> Mover {
        Mover::default()
    }

    pub fn state(&self) -> MoveState {
        match (&self.job, self.last) {
            (Some(_), _) => MoveState::Busy,
            (None, Some(true)) => MoveState::Done,
            (None, Some(false)) => MoveState::Failed,
            (None, None) => MoveState::Idle,
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Whether every command a move needs was found.
    #[cfg(test)]
    pub fn can_move(game: &dyn Game) -> bool {
        COMMANDS.iter().all(|c| game.available(c))
    }

    /// Starts a move. `with_vehicle`: a vehicle the player sits in is moved with them; without
    /// it a seated player is refused (an interior is entered on foot).
    pub fn start(
        &mut self,
        game: &mut dyn Game,
        target: [f32; 3],
        goal: Goal,
        with_vehicle: bool,
        now: u64,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if self.job.is_some() {
            return Err("another move is still running".into());
        }
        if !target.iter().all(|v| v.is_finite()) {
            return Err("the target is not a real position".into());
        }
        if let Some(c) = COMMANDS.iter().find(|c| !game.available(c)) {
            return Err(format!("[natives] {c} is not available"));
        }
        let (mover, in_vehicle) =
            run4::mover(game).ok_or("the player is not available right now")?;
        if in_vehicle && !with_vehicle {
            return Err("the player sits in a vehicle".into());
        }
        let origin = coords(game, mover).filter(|o| o.iter().all(|v| v.is_finite()));
        out.push(format!(
            "ESTATES move start: the {} from {} to {}",
            if in_vehicle { "vehicle" } else { "player" },
            fmt3(origin),
            fmt3(Some(target))
        ));
        self.last = None;
        // without a known start there is nothing to go back to
        self.job = Some(Job::new(target, goal, mover, now, origin));
        Ok(())
    }

    /// Stops a running move now (the mod is shutting down after an error): the focus is given
    /// back and the move counts as failed. Nothing is moved back.
    pub fn abort(&mut self, game: &mut dyn Game, out: &mut Vec<String>) {
        if self.job.take().is_some() {
            call_clear_focus(game);
            self.last = Some(false);
            out.push("ESTATES move stopped before its end: it counts as failed".into());
        }
    }

    /// One frame of the running move (nothing when none runs).
    pub fn step(&mut self, game: &mut dyn Game, now: u64, out: &mut Vec<String>) {
        let Some(mut j) = self.job.take() else {
            return;
        };
        if run4::mover(game).map(|(h, _)| h) != Some(j.mover) {
            out.push(
                "ESTATES move stopped: the player changed on the way (death, a vehicle), nothing more is moved"
                    .into(),
            );
            call_clear_focus(game);
            self.last = Some(false);
            return;
        }
        let elapsed = now.saturating_sub(j.started);
        let mut args = Args::new();
        args.vec3(j.target).vec3([0.0; 3]);
        game.call(FOCUS_POS, &args, 0);
        let mut args = Args::new();
        args.vec3(j.target);
        game.call(COLLISION_A, &args, 0);
        if j.second_request || (j.moved_at.is_none() && elapsed >= SECOND_REQUEST_MS) {
            j.second_request = true;
            game.call(COLLISION_B, &args, 0);
        }
        match j.moved_at {
            None => {
                if now >= j.next_probe {
                    j.next_probe = now + PROBE_EVERY_MS;
                    if probe_ground(game, j.target).is_some() {
                        set_coords(game, &j);
                        out.push(format!("ESTATES move: ground found after {elapsed} ms"));
                        j.moved_at = Some(now);
                    } else if elapsed > TIMEOUT_MS {
                        out.push(if j.back {
                            format!("ESTATES move: the player could not be put back (no ground where the move started after {TIMEOUT_MS} ms)")
                        } else {
                            format!("ESTATES move gave up after {TIMEOUT_MS} ms: no ground at the target, nothing was moved")
                        });
                        call_clear_focus(game);
                        self.last = Some(false);
                        return;
                    }
                }
            }
            Some(at) => {
                let since = now.saturating_sub(at);
                if since >= SETTLE_CHECK_MS && !j.checked {
                    j.checked = true;
                    if let Some(a) = coords(game, j.mover) {
                        let dz = a[2] - j.target[2];
                        let flat =
                            ((a[0] - j.target[0]).powi(2) + (a[1] - j.target[1]).powi(2)).sqrt();
                        if flat < 1.0 && (BIAS_MIN..BIAS_MAX).contains(&dz.abs()) {
                            j.z_bias = (j.z_bias - dz).clamp(-BIAS_MAX, BIAS_MAX);
                            set_coords(game, &j);
                            out.push(format!(
                                "ESTATES move: height off by {dz:.1} m, set again with a bias of {:.1} m",
                                j.z_bias
                            ));
                        }
                    }
                }
                if since >= SETTLE_END_MS {
                    let end = coords(game, j.mover);
                    let ok = end.is_some_and(|e| j.goal.reached(j.target, e));
                    if j.back {
                        out.push(if ok {
                            format!("ESTATES move: put back where it started, at {}", fmt3(end))
                        } else {
                            format!(
                                "ESTATES move: the player could not be put back (now at {})",
                                fmt3(end)
                            )
                        });
                        call_clear_focus(game);
                        self.last = Some(false);
                        return;
                    }
                    out.push(format!(
                        "ESTATES move {}: now at {}",
                        if ok {
                            "done"
                        } else {
                            "FAILED (not where it should be)"
                        },
                        fmt3(end)
                    ));
                    if let Some(origin) = j.origin.filter(|_| !ok) {
                        // the same wait for the ground, back to where the move started
                        out.push(
                            "ESTATES move: putting the player back where the move started".into(),
                        );
                        let mut back = Job::new(origin, Goal::Near, j.mover, now, None);
                        back.back = true;
                        self.job = Some(back);
                        return;
                    }
                    call_clear_focus(game);
                    self.last = Some(ok);
                    return;
                }
            }
        }
        self.job = Some(j);
    }
}

fn set_coords(game: &mut dyn Game, j: &Job) {
    let mut at = j.target;
    at[2] += j.z_bias;
    let mut args = Args::new();
    args.handle(j.mover)
        .vec3(at)
        .bool(false)
        .bool(false)
        .bool(false)
        .bool(false)
        .f32(-1.0);
    game.call(SET_COORDS, &args, 0);
}

fn fmt3(v: Option<[f32; 3]>) -> String {
    match v {
        Some([x, y, z]) => format!("({x:.1}, {y:.1}, {z:.1})"),
        None => "unknown".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::natives::Results;
    use std::collections::BTreeSet;

    /// A game with a player who can be moved; commands answer from plain fields.
    pub struct FakeGame {
        pub have: BTreeSet<String>,
        pub pos: [f32; 3],
        /// Ground is found at the target from this time on (None: never).
        pub ground_from: Option<u64>,
        pub now: u64,
        /// The game puts the player this much higher than asked.
        pub lift: f32,
        /// A move lands somewhere else (no collision there).
        pub fall: bool,
        pub seated: bool,
        pub calls: Vec<String>,
        /// Result cells by command name, for the plain getters.
        pub answers: std::collections::BTreeMap<String, Results>,
    }

    pub const PED: Handle = Handle([0x11, 0]);
    pub const CAR: Handle = Handle([0x22, 0]);

    impl FakeGame {
        pub fn new() -> FakeGame {
            FakeGame {
                have: COMMANDS
                    .iter()
                    .chain([crate::run2::ENTITY_COORDS, COLLISION_B, run4::IN_VEHICLE].iter())
                    .map(|s| s.to_string())
                    .collect(),
                pos: [0.0; 3],
                ground_from: Some(0),
                now: 0,
                lift: 0.0,
                fall: false,
                seated: false,
                calls: Vec::new(),
                answers: Default::default(),
            }
        }

        pub fn with(mut self, names: &[&str]) -> FakeGame {
            self.have.extend(names.iter().map(|s| s.to_string()));
            self
        }

        pub fn answer(&mut self, name: &str, cells: &[u64]) {
            let mut r = Results::default();
            r.0[..cells.len()].copy_from_slice(cells);
            self.answers.insert(name.to_string(), r);
            self.have.insert(name.to_string());
        }
    }

    fn vec3_of(cells: &[u64]) -> [f32; 3] {
        [
            f32::from_bits(cells[0] as u32),
            f32::from_bits((cells[0] >> 32) as u32),
            f32::from_bits(cells[1] as u32),
        ]
    }

    fn vec3_cells(v: [f32; 3]) -> [u64; 2] {
        [
            u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32,
            u64::from(v[2].to_bits()),
        ]
    }

    impl Game for FakeGame {
        fn available(&self, name: &str) -> bool {
            self.have.contains(name)
        }
        fn call(&mut self, name: &str, args: &Args, _results: u32) -> Option<Results> {
            if !self.have.contains(name) {
                return None;
            }
            self.calls.push(name.to_string());
            let a = args.cells();
            let mut r = Results::default();
            match name {
                crate::run2::PLAYER_PED => r.0[..2].copy_from_slice(&PED.0),
                run4::PLAYER_VEHICLE if self.seated => r.0[..2].copy_from_slice(&CAR.0),
                run4::PLAYER_VEHICLE => {}
                // an explicit answer wins; otherwise the player sits in the car when seated
                run4::IN_VEHICLE if !self.answers.contains_key(name) => {
                    r.0[0] = u64::from(self.seated && a.get(2) == Some(&CAR.0[0]));
                }
                crate::run2::ENTITY_COORDS => r.0[..2].copy_from_slice(&vec3_cells(self.pos)),
                GROUND_Z => {
                    let found = self.ground_from.is_some_and(|t| self.now >= t);
                    r.0[0] = found as u64;
                    if found {
                        // the command writes the height through the pointer argument
                        let p = a[2] as usize as *mut f32;
                        // SAFETY: the pointer is the mover's local `z`, alive during the call.
                        unsafe { *p = vec3_of(&a[..2])[2] - 1.5 };
                    }
                }
                SET_COORDS => {
                    let to = vec3_of(&a[2..4]);
                    self.pos = if self.fall {
                        [to[0], to[1], to[2] - 50.0]
                    } else {
                        [to[0], to[1], to[2] + self.lift]
                    };
                }
                n => {
                    if let Some(x) = self.answers.get(n) {
                        r = *x;
                    }
                }
            }
            Some(r)
        }
    }

    fn run(m: &mut Mover, g: &mut FakeGame, from: u64, to: u64) -> Vec<String> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to {
            g.now = t;
            m.step(g, t, &mut out);
            t += 50;
        }
        out
    }

    #[test]
    fn a_move_waits_for_ground_then_moves_and_ends_done() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.ground_from = Some(1_000);
        let mut out = Vec::new();
        assert_eq!(m.state(), MoveState::Idle);
        m.start(&mut g, [10.0, 20.0, 5.0], Goal::Near, false, 0, &mut out)
            .unwrap();
        assert_eq!(m.state(), MoveState::Busy);
        assert!(m
            .start(&mut g, [0.0; 3], Goal::Near, false, 0, &mut out)
            .is_err());
        run(&mut m, &mut g, 0, 900);
        assert_eq!(g.pos, [0.0; 3], "nothing moved before the ground is there");
        assert!(g.calls.iter().any(|c| c == FOCUS_POS));
        run(&mut m, &mut g, 950, 4_000);
        assert_eq!(m.state(), MoveState::Done);
        assert_eq!(g.pos, [10.0, 20.0, 5.0]);
        assert_eq!(g.calls.last().unwrap(), run4::FOCUS_CLEAR);
    }

    #[test]
    fn no_ground_means_nothing_moves_and_the_move_failed() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.ground_from = None;
        m.start(
            &mut g,
            [10.0, 20.0, 5.0],
            Goal::Near,
            false,
            0,
            &mut Vec::new(),
        )
        .unwrap();
        let out = run(&mut m, &mut g, 0, 12_000);
        assert_eq!((m.state(), g.pos), (MoveState::Failed, [0.0; 3]));
        assert!(out.iter().any(|l| l.contains("gave up")));
        assert!(
            g.calls.iter().any(|c| c == COLLISION_B),
            "second request tried"
        );
    }

    #[test]
    fn a_move_that_lands_elsewhere_failed_and_inside_needs_the_box() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.fall = true;
        m.start(
            &mut g,
            [10.0, 20.0, 5.0],
            Goal::Near,
            false,
            0,
            &mut Vec::new(),
        )
        .unwrap();
        g.pos = [1.0, 2.0, 3.0];
        let out = run(&mut m, &mut g, 0, 8_000);
        assert_eq!(m.state(), MoveState::Failed);
        // the way back fell too: told, and nothing more is tried
        assert!(
            out.iter().any(|l| l.contains("could not be put back")),
            "{out:?}"
        );
        g.fall = false;
        let room = Goal::Inside(vec![([5.0, 15.0, 3.0], [15.0, 25.0, 8.0])]);
        m.start(
            &mut g,
            [10.0, 20.0, 5.0],
            room,
            false,
            3_000,
            &mut Vec::new(),
        )
        .unwrap();
        run(&mut m, &mut g, 3_000, 6_000);
        assert_eq!(m.state(), MoveState::Done);
        let elsewhere = Goal::Inside(vec![([50.0; 3], [60.0; 3])]);
        m.start(
            &mut g,
            [10.0, 20.0, 5.0],
            elsewhere,
            false,
            6_000,
            &mut Vec::new(),
        )
        .unwrap();
        let out = run(&mut m, &mut g, 6_000, 12_000);
        assert_eq!(m.state(), MoveState::Failed, "moved, but not into the room");
        // ... and put back where the move started
        assert_eq!(g.pos, [10.0, 20.0, 5.0]);
        assert!(out.iter().any(|l| l.contains("put back")), "{out:?}");
    }

    #[test]
    fn a_player_who_fell_is_put_back_where_the_move_started_and_the_move_failed() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.pos = [1.0, 2.0, 3.0];
        g.fall = true;
        let mut out = Vec::new();
        m.start(&mut g, [10.0, 20.0, 5.0], Goal::Near, false, 0, &mut out)
            .unwrap();
        out.extend(run(&mut m, &mut g, 0, 1_000));
        assert_eq!(g.pos[2], -45.0, "fell");
        g.fall = false;
        out.extend(run(&mut m, &mut g, 1_050, 2_400));
        assert_eq!(m.state(), MoveState::Busy, "busy while it goes back");
        out.extend(run(&mut m, &mut g, 2_450, 8_000));
        assert_eq!((m.state(), g.pos), (MoveState::Failed, [1.0, 2.0, 3.0]));
        assert!(out.iter().any(|l| l.contains("put back")), "{out:?}");
        assert_eq!(g.calls.last().unwrap(), run4::FOCUS_CLEAR);
    }

    #[test]
    fn an_aborted_move_clears_the_focus_and_counts_as_failed() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.ground_from = None;
        let mut out = Vec::new();
        m.abort(&mut g, &mut out);
        assert!(g.calls.is_empty(), "no move, nothing to do");
        assert_eq!(m.state(), MoveState::Idle);
        m.start(&mut g, [10.0, 20.0, 5.0], Goal::Near, false, 0, &mut out)
            .unwrap();
        run(&mut m, &mut g, 0, 500);
        m.abort(&mut g, &mut out);
        assert_eq!(m.state(), MoveState::Failed);
        assert!(!m.busy());
        assert_eq!(g.calls.last().unwrap(), run4::FOCUS_CLEAR);
        assert!(out.iter().any(|l| l.contains("stopped")), "{out:?}");
    }

    #[test]
    fn a_move_stops_when_the_player_changes_on_the_way() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.ground_from = Some(1_000);
        m.start(
            &mut g,
            [10.0, 20.0, 5.0],
            Goal::Near,
            false,
            0,
            &mut Vec::new(),
        )
        .unwrap();
        run(&mut m, &mut g, 0, 300);
        // the player got into a vehicle (or died and came back as a new one)
        g.seated = true;
        let out = run(&mut m, &mut g, 350, 3_000);
        assert_eq!((m.state(), g.pos), (MoveState::Failed, [0.0; 3]));
        assert!(out.iter().any(|l| l.contains("changed")), "{out:?}");
        assert_eq!(g.calls.last().unwrap(), run4::FOCUS_CLEAR);
    }

    #[test]
    fn the_height_bias_starts_at_zero_for_every_move() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.lift = 0.9;
        m.start(
            &mut g,
            [0.0, 0.0, 10.0],
            Goal::Near,
            false,
            0,
            &mut Vec::new(),
        )
        .unwrap();
        run(&mut m, &mut g, 0, 3_000);
        g.lift = 0.0;
        m.start(
            &mut g,
            [5.0, 0.0, 10.0],
            Goal::Near,
            false,
            3_000,
            &mut Vec::new(),
        )
        .unwrap();
        run(&mut m, &mut g, 3_000, 3_100);
        assert_eq!(g.pos, [5.0, 0.0, 10.0], "no bias from the move before");
    }

    #[test]
    fn the_height_offset_is_corrected_once() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.lift = 0.9;
        m.start(
            &mut g,
            [0.0, 0.0, 10.0],
            Goal::Near,
            false,
            0,
            &mut Vec::new(),
        )
        .unwrap();
        let out = run(&mut m, &mut g, 0, 3_000);
        assert!(out.iter().any(|l| l.contains("bias")));
        assert!((g.pos[2] - 10.0).abs() < 0.01, "{:?}", g.pos);
        assert_eq!(m.state(), MoveState::Done);
    }

    #[test]
    fn a_seated_player_is_refused_unless_the_vehicle_may_come() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.seated = true;
        let mut out = Vec::new();
        assert!(m
            .start(&mut g, [0.0; 3], Goal::Near, false, 0, &mut out)
            .unwrap_err()
            .contains("vehicle"));
        assert_eq!(m.state(), MoveState::Idle);
        assert!(m
            .start(&mut g, [0.0; 3], Goal::Near, true, 0, &mut out)
            .is_ok());
        assert!(out[0].contains("vehicle"));
    }

    #[test]
    fn on_foot_beside_the_last_vehicle_the_player_moves_alone() {
        // the last vehicle stands at the player's spot, but the game says the player is not in it
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.seated = true;
        g.answer(run4::IN_VEHICLE, &[0]);
        let mut out = Vec::new();
        assert!(m
            .start(&mut g, [0.0; 3], Goal::Near, false, 0, &mut out)
            .is_ok());
        assert!(
            out[0].contains("player") && !out[0].contains("vehicle"),
            "{out:?}"
        );
        // without the command the player moves alone too
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.seated = true;
        g.have.remove(run4::IN_VEHICLE);
        let mut out = Vec::new();
        assert!(m
            .start(&mut g, [0.0; 3], Goal::Near, true, 0, &mut out)
            .is_ok());
        assert!(out[0].contains("player"), "{out:?}");
    }

    #[test]
    fn a_missing_command_or_a_bad_target_refuses_before_anything_happens() {
        let (mut m, mut g) = (Mover::new(), FakeGame::new());
        g.have.remove(GROUND_Z);
        assert!(!Mover::can_move(&g));
        let e = m
            .start(&mut g, [0.0; 3], Goal::Near, false, 0, &mut Vec::new())
            .unwrap_err();
        assert!(e.contains(GROUND_Z), "{e}");
        let mut g = FakeGame::new();
        assert!(m
            .start(
                &mut g,
                [f32::NAN, 0.0, 0.0],
                Goal::Near,
                false,
                0,
                &mut Vec::new()
            )
            .is_err());
        assert!(g.calls.is_empty());
    }
}
