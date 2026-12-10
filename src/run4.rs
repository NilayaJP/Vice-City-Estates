//! Run 4 of the probe: teleport, notices and vehicles.
//!
//! Keys (NumPad), each a small supervised experiment, safest first:
//!
//! * **NumPad 5** remembers where the player (or the vehicle they sit in) is and which way it faces.
//! * **NumPad 6** brings the player back to that spot: it keeps the world around the target loaded,
//!   waits until the ground there is known, then moves the player. Press it again while it waits to
//!   cancel. Drive or walk far away (a kilometre or more, outdoors) before pressing it.
//! * **NumPad 7** sets ten heading values in turn (0.5, 1.0, 90, 180 ...) and logs the rotation the
//!   game reports after each (the unit of the heading command is not known yet).
//! * **NumPad 8** shows a five-second notice through the game's own message queue, **NumPad 9**
//!   clears hint messages.
//! * **NumPad 0** reads the player's current vehicle: handle, distance, model and type.
//! * **NumPad Decimal** marks that vehicle as owned by the player (then save the game by hand so
//!   the save files can be compared).
//!
//! The plan is plain logic over a [`Game`] and an [`Engine`], so it is tested without the game.

use crate::natives::{Args, Handle};
use crate::run2::{Game, ENTITY_COORDS, PLAYER_PED};

pub const PLAYER_VEHICLE: &str = "GET_PLAYER_VEHICLE";
/// (ped, vehicle, at get-in) -> whether the ped sits in that vehicle now (optional: without it
/// a teleport always moves the player).
pub const IN_VEHICLE: &str = "IS_PED_IN_VEHICLE";
pub const SET_COORDS: &str = "SET_ENTITY_COORDS";
pub const SET_ROTATION: &str = "SET_ENTITY_ROTATION";
pub const GET_ROTATION: &str = "GET_ENTITY_ROTATION";
pub const SET_HEADING: &str = "SET_ENTITY_HEADING";
pub const COLLISION_A: &str = "REQUEST_COLLISION_AT_COORD_A";
pub const COLLISION_B: &str = "REQUEST_COLLISION_AT_COORD_B";
pub const FOCUS_POS: &str = "SET_FOCUS_POS_AND_VEL";
pub const FOCUS_CLEAR: &str = "CLEAR_FOCUS";
pub const GROUND_Z: &str = "GET_GROUND_Z_FOR_3D_COORD";
pub const UI_CLEAR: &str = "UI_CLEAR_KIND";
pub const SET_OWNED: &str = "SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER";

pub const ALL_COMMANDS: [&str; 13] = [
    PLAYER_VEHICLE,
    IN_VEHICLE,
    SET_COORDS,
    SET_ROTATION,
    GET_ROTATION,
    SET_HEADING,
    COLLISION_A,
    COLLISION_B,
    FOCUS_POS,
    FOCUS_CLEAR,
    GROUND_Z,
    UI_CLEAR,
    SET_OWNED,
];

/// The game's own functions and memory, as far as run 4 touches them directly.
pub trait Engine {
    /// The entity behind a script handle (0 if none).
    fn entity(&mut self, h: Handle) -> usize;
    fn read_u64(&self, addr: usize) -> Option<u64>;
    fn read_u8(&self, addr: usize) -> Option<u8>;
    /// Shows plain text through the message queue for `ms`; false if that is not set up.
    fn show_text(&mut self, text: &str, ms: f32) -> bool;
    fn can_show_text(&self) -> bool;
    fn can_read_entities(&self) -> bool;
}

/// Where the model is found from an entity (private settings, hex).
#[derive(Clone, Copy, Debug, Default)]
pub struct EntityLayout {
    pub archetype: usize,
    pub model_hash: usize,
    pub model_type: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Mark,
    Back,
    Heading,
    Notice,
    NoticeClear,
    VehicleInfo,
    /// No key is bound to it any more (the flag alone neither persists nor lists a vehicle).
    #[allow(dead_code)]
    OwnVehicle,
}

/// The vehicle counts as "the one the player sits in" within this distance of the player.
const SEATED_RADIUS: f32 = 10.0;
/// The ground is probed from this far above the target (metres).
const PROBE_ABOVE: f32 = 1.5;
const PROBE_EVERY_MS: u64 = 100;
/// Collision request B is added after this long without a ground hit.
const SECOND_REQUEST_MS: u64 = 2_500;
const TIMEOUT_MS: u64 = 10_000;
/// After the move the world stays requested for this long.
const SETTLE_CHECK_MS: u64 = 300;
const SETTLE_END_MS: u64 = 2_000;
/// Values the heading test sets in turn (small ones and degree-like ones tell the unit apart).
const HEADINGS: [f32; 10] = [0.0, 0.5, 1.0, 1.5708, 3.1416, 45.0, 90.0, 180.0, 270.0, 0.0];
/// Time the player gets to turn before the rotation is read.
const HEADING_WAIT_MS: u64 = 700;
const NOTICE_MS: f32 = 5_000.0;
const NOTICE_TEXT: &str = "Vice City Estates: notice test";
/// Hint messages, as the trainer calls the kind.
const HINT_KIND: u32 = 4;

#[derive(Clone, Copy, Debug)]
struct Mark {
    pos: [f32; 3],
    rot: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug)]
struct HeadingRun {
    handle: Handle,
    /// The value set last (None before the first), and when to read the rotation back.
    last: Option<f32>,
    next: usize,
    due: u64,
}

#[derive(Clone, Copy, Debug)]
struct Tele {
    target: Mark,
    mover: Handle,
    started: u64,
    next_probe: u64,
    second_request: bool,
    moved_at: Option<u64>,
    checked: bool,
}

/// The game puts an entity a little higher than asked (about 0.9 m for the player in run 4): the
/// first teleport measures it, corrects once, and later ones allow for it. Offsets beyond this
/// are not a height offset but a failure.
const BIAS_MIN: f32 = 0.2;
const BIAS_MAX: f32 = 3.0;

#[derive(Default)]
pub struct Plan {
    mark: Option<Mark>,
    /// Where the player stood before the first teleport the query channel asked for.
    home: Option<Mark>,
    tele: Option<Tele>,
    heading: Option<HeadingRun>,
    /// Added to the target height when moving (learned from the first teleport).
    z_bias: f32,
}

impl Plan {
    pub fn new() -> Plan {
        Plan::default()
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        self.tele.is_some()
    }

    pub fn step(
        &mut self,
        game: &mut dyn Game,
        engine: &mut dyn Engine,
        layout: &EntityLayout,
        action: Option<Action>,
        now: u64,
        out: &mut Vec<String>,
    ) {
        match action {
            Some(Action::Mark) => self.do_mark(game, out),
            Some(Action::Back) => self.do_back(game, now, out),
            Some(Action::Heading) => self.do_heading(game, now, out),
            Some(Action::Notice) => notice(engine, out),
            Some(Action::NoticeClear) => notice_clear(game, out),
            Some(Action::VehicleInfo) => vehicle_info(game, engine, layout, out),
            Some(Action::OwnVehicle) => own_vehicle(game, out),
            None => {}
        }
        self.drive_teleport(game, now, out);
        self.drive_heading(game, now, out);
    }

    /// A teleport asked for from outside: `Some(position)` goes there (the first time the spot the
    /// player stood on is kept), `None` goes back to that spot. Does nothing while one is running.
    pub fn go(
        &mut self,
        game: &mut dyn Game,
        to: Option<[f32; 3]>,
        now: u64,
        out: &mut Vec<String>,
    ) {
        if self.tele.is_some() {
            out.push("TELEPORT busy: the last one is still running, ask again".into());
            return;
        }
        match to {
            Some(pos) => {
                if self.home.is_none() {
                    self.do_mark(game, out);
                    self.home = self.mark;
                    if self.home.is_none() {
                        return;
                    }
                }
                self.mark = Some(Mark { pos, rot: None });
            }
            None => match self.home {
                Some(h) => self.mark = Some(h),
                None => {
                    out.push("TELEPORT back: no first spot was kept yet".into());
                    return;
                }
            },
        }
        self.do_back(game, now, out);
    }

    fn do_mark(&mut self, game: &mut dyn Game, out: &mut Vec<String>) {
        let Some((h, in_vehicle)) = mover(game) else {
            out.push("MARK not possible: the player is not available".into());
            return;
        };
        let (Some(pos), rot) = (coords(game, h), rotation(game, h)) else {
            out.push("MARK not possible: the position cannot be read".into());
            return;
        };
        self.mark = Some(Mark { pos, rot });
        out.push(format!(
            "MARK {} at {} rotation {}",
            if in_vehicle { "vehicle" } else { "player" },
            fmt3(Some(pos)),
            fmt3(rot)
        ));
    }

    fn do_back(&mut self, game: &mut dyn Game, now: u64, out: &mut Vec<String>) {
        if self.tele.take().is_some() {
            call_clear_focus(game);
            out.push("TELEPORT cancelled".into());
            return;
        }
        let Some(target) = self.mark else {
            out.push("TELEPORT not possible: nothing marked yet (NumPad 5)".into());
            return;
        };
        for needed in [PLAYER_VEHICLE, SET_COORDS, FOCUS_POS, COLLISION_A, GROUND_Z] {
            if !game.available(needed) {
                out.push(format!("TELEPORT not possible: {needed} is not available"));
                return;
            }
        }
        let Some((mover, in_vehicle)) = mover(game) else {
            out.push("TELEPORT not possible: the player is not available".into());
            return;
        };
        let from = coords(game, mover);
        out.push(format!(
            "TELEPORT start: moving the {} from {} to {}",
            if in_vehicle { "vehicle" } else { "player" },
            fmt3(from),
            fmt3(Some(target.pos))
        ));
        self.tele = Some(Tele {
            target,
            mover,
            started: now,
            next_probe: now,
            second_request: false,
            moved_at: None,
            checked: false,
        });
    }

    fn drive_teleport(&mut self, game: &mut dyn Game, now: u64, out: &mut Vec<String>) {
        let Some(mut t) = self.tele else { return };
        let elapsed = now.saturating_sub(t.started);
        // The world around the target is requested every frame (the request lasts one frame).
        let mut args = Args::new();
        args.vec3(t.target.pos).vec3([0.0; 3]);
        game.call(FOCUS_POS, &args, 0);
        let mut args = Args::new();
        args.vec3(t.target.pos);
        game.call(COLLISION_A, &args, 0);
        if t.second_request || (t.moved_at.is_none() && elapsed >= SECOND_REQUEST_MS) {
            if !t.second_request && game.available(COLLISION_B) {
                out.push("TELEPORT no ground yet: also requesting with the second handler".into());
            }
            t.second_request = true;
            game.call(COLLISION_B, &args, 0);
        }
        match t.moved_at {
            None => {
                if now >= t.next_probe {
                    t.next_probe = now + PROBE_EVERY_MS;
                    if let Some(z) = probe_ground(game, t.target.pos) {
                        out.push(format!(
                            "TELEPORT ground found after {elapsed} ms at height {z:.1} (target {:.1})",
                            t.target.pos[2]
                        ));
                        let mut args = Args::new();
                        let mut at = t.target.pos;
                        at[2] += self.z_bias;
                        args.handle(t.mover)
                            .vec3(at)
                            .bool(false)
                            .bool(false)
                            .bool(false)
                            .bool(false)
                            .f32(-1.0);
                        game.call(SET_COORDS, &args, 0);
                        t.moved_at = Some(now);
                    } else if elapsed > TIMEOUT_MS {
                        out.push(format!(
                            "TELEPORT gave up after {} ms: no ground at the target, nothing was moved",
                            TIMEOUT_MS
                        ));
                        call_clear_focus(game);
                        self.tele = None;
                        return;
                    }
                }
            }
            Some(at) => {
                let since = now.saturating_sub(at);
                if since >= SETTLE_CHECK_MS && !t.checked {
                    t.checked = true;
                    let after = coords(game, t.mover);
                    let off = after.map(|a| distance(a, t.target.pos));
                    out.push(format!(
                        "TELEPORT moved: now at {} ({} from the target)",
                        fmt3(after),
                        off.map_or("unknown".into(), |d| format!("{d:.1} m"))
                    ));
                    if let Some(a) = after {
                        let dz = a[2] - t.target.pos[2];
                        let flat =
                            distance([a[0], a[1], 0.0], [t.target.pos[0], t.target.pos[1], 0.0]);
                        if flat < 1.0 && (BIAS_MIN..BIAS_MAX).contains(&dz.abs()) {
                            self.z_bias -= dz;
                            let mut at = t.target.pos;
                            at[2] += self.z_bias;
                            let mut args = Args::new();
                            args.handle(t.mover)
                                .vec3(at)
                                .bool(false)
                                .bool(false)
                                .bool(false)
                                .bool(false)
                                .f32(-1.0);
                            game.call(SET_COORDS, &args, 0);
                            out.push(format!(
                                "TELEPORT height was off by {dz:.1} m: set again with a bias of {:.1} m, later teleports allow for it",
                                self.z_bias
                            ));
                        }
                    }
                    if let Some(rot) = t.target.rot {
                        let mut args = Args::new();
                        args.handle(t.mover).vec3(rot).u32(2).bool(true);
                        game.call(SET_ROTATION, &args, 0);
                        out.push(format!("TELEPORT rotation restored to {}", fmt3(Some(rot))));
                    }
                }
                if since >= SETTLE_END_MS {
                    let end = coords(game, t.mover);
                    out.push(format!(
                        "TELEPORT final position {} ({} from the target)",
                        fmt3(end),
                        end.map_or("unknown".into(), |e| format!(
                            "{:.1} m",
                            distance(e, t.target.pos)
                        ))
                    ));
                    call_clear_focus(game);
                    out.push("TELEPORT done: focus released".into());
                    self.tele = None;
                    return;
                }
            }
        }
        self.tele = Some(t);
    }

    fn do_heading(&mut self, game: &mut dyn Game, now: u64, out: &mut Vec<String>) {
        if self.heading.is_some() {
            out.push("HEADING ignored: the test is still running".into());
            return;
        }
        let Some((handle, _)) = mover(game) else {
            out.push("HEADING not possible: the player is not available".into());
            return;
        };
        if !game.available(SET_HEADING) {
            out.push(format!(
                "HEADING not possible: {SET_HEADING} is not available"
            ));
            return;
        }
        out.push(format!(
            "HEADING test started: {} values, {HEADING_WAIT_MS} ms each; do not move",
            HEADINGS.len()
        ));
        self.heading = Some(HeadingRun {
            handle,
            last: None,
            next: 0,
            due: now,
        });
    }

    /// One frame of the heading test: reads back what the last value did, then sets the next.
    fn drive_heading(&mut self, game: &mut dyn Game, now: u64, out: &mut Vec<String>) {
        let Some(mut run) = self.heading else { return };
        if now < run.due {
            return;
        }
        if let Some(value) = run.last {
            let z = rotation(game, run.handle).map(|r| r[2]);
            out.push(format!(
                "HEADING set {value}: rotation z {} (about {} degrees if radians)",
                z.map_or("unavailable".into(), |z| format!("{z:.3}")),
                z.map_or("?".into(), |z| format!("{:.0}", z.to_degrees()))
            ));
        }
        match HEADINGS.get(run.next) {
            Some(&value) => {
                let mut args = Args::new();
                args.handle(run.handle).f32(value);
                game.call(SET_HEADING, &args, 0);
                run.last = Some(value);
                run.next += 1;
                run.due = now + HEADING_WAIT_MS;
                self.heading = Some(run);
            }
            None => {
                out.push("HEADING test done".into());
                self.heading = None;
            }
        }
    }
}

pub(crate) fn call_clear_focus(game: &mut dyn Game) {
    game.call(FOCUS_CLEAR, &Args::new(), 0);
}

fn fmt3(v: Option<[f32; 3]>) -> String {
    match v {
        Some([x, y, z]) => format!("({x:.1}, {y:.1}, {z:.1})"),
        None => "unavailable".into(),
    }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub(crate) fn player(game: &mut dyn Game) -> Option<Handle> {
    game.call(PLAYER_PED, &Args::new(), 2)
        .map(|r| r.handle())
        .filter(|h| *h != Handle::default())
}

pub(crate) fn coords(game: &mut dyn Game, h: Handle) -> Option<[f32; 3]> {
    let mut args = Args::new();
    args.handle(h).bool(false);
    game.call(ENTITY_COORDS, &args, 2).map(|r| r.vec3())
}

fn rotation(game: &mut dyn Game, h: Handle) -> Option<[f32; 3]> {
    let mut args = Args::new();
    args.handle(h).u32(2);
    game.call(GET_ROTATION, &args, 2).map(|r| r.vec3())
}

/// The player's vehicle only if the game says the player sits in it ([`IN_VEHICLE`]) and it is
/// near. The command also returns the last vehicle, so nearness alone is not enough: a player on
/// foot beside the parked car had the car teleported away (live). Without [`IN_VEHICLE`] the
/// answer is `None`: the player is moved, never a vehicle.
fn seated_vehicle(game: &mut dyn Game, ped: Handle) -> Option<Handle> {
    if !game.available(IN_VEHICLE) {
        return None;
    }
    let vehicle = game
        .call(PLAYER_VEHICLE, &Args::new(), 2)
        .map(|r| r.handle())
        .filter(|h| *h != Handle::default())?;
    let mut a = Args::new();
    a.handle(ped).handle(vehicle).bool(false);
    if !game.call(IN_VEHICLE, &a, 1).is_some_and(|r| r.bool()) {
        return None;
    }
    let (a, b) = (coords(game, ped)?, coords(game, vehicle)?);
    (distance(a, b) <= SEATED_RADIUS).then_some(vehicle)
}

/// What a teleport moves: the vehicle when seated in one, else the player.
pub(crate) fn mover(game: &mut dyn Game) -> Option<(Handle, bool)> {
    let ped = player(game)?;
    Some(match seated_vehicle(game, ped) {
        Some(v) => (v, true),
        None => (ped, false),
    })
}

pub(crate) fn probe_ground(game: &mut dyn Game, target: [f32; 3]) -> Option<f32> {
    let mut z = 0f32;
    let mut normal = [0f32; 4];
    let mut args = Args::new();
    args.vec3([target[0], target[1], target[2] + PROBE_ABOVE])
        .ptr(&mut z as *mut f32)
        .ptr(normal.as_mut_ptr());
    let hit = game.call(GROUND_Z, &args, 1)?.bool();
    (hit && z.is_finite()).then_some(z)
}

fn notice(engine: &mut dyn Engine, out: &mut Vec<String>) {
    if !engine.can_show_text() {
        out.push("NOTICE not possible: the message queue is not set up".into());
        return;
    }
    if engine.show_text(NOTICE_TEXT, NOTICE_MS) {
        out.push("NOTICE shown: should appear for about five seconds".into());
    } else {
        out.push("NOTICE refused".into());
    }
}

fn notice_clear(game: &mut dyn Game, out: &mut Vec<String>) {
    let mut args = Args::new();
    args.u32(HINT_KIND);
    match game.call(UI_CLEAR, &args, 0) {
        Some(_) => out.push(format!("NOTICE clear sent for message kind {HINT_KIND}")),
        None => out.push(format!(
            "NOTICE clear not possible: {UI_CLEAR} is not available"
        )),
    }
}

fn vehicle_info(
    game: &mut dyn Game,
    engine: &mut dyn Engine,
    layout: &EntityLayout,
    out: &mut Vec<String>,
) {
    let Some(ped) = player(game) else {
        out.push("VEHICLE not possible: the player is not available".into());
        return;
    };
    let Some(r) = game.call(PLAYER_VEHICLE, &Args::new(), 2) else {
        out.push(format!(
            "VEHICLE not possible: {PLAYER_VEHICLE} is not available"
        ));
        return;
    };
    let vehicle = r.handle();
    if vehicle == Handle::default() {
        out.push("VEHICLE the player has no vehicle".into());
        return;
    }
    let near = match (coords(game, ped), coords(game, vehicle)) {
        (Some(a), Some(b)) => Some(distance(a, b)),
        _ => None,
    };
    let mut line = format!(
        "VEHICLE handle {:X}/{:X}, {} from the player",
        vehicle.0[0],
        vehicle.0[1],
        near.map_or("distance unknown".into(), |d| format!("{d:.1} m"))
    );
    if engine.can_read_entities() {
        let ent = engine.entity(vehicle);
        let arch = if ent == 0 {
            None
        } else {
            engine
                .read_u64(ent + layout.archetype)
                .map(|a| a as usize)
                .filter(|a| *a != 0)
        };
        match arch {
            Some(a) => {
                let hash = engine.read_u64(a + layout.model_hash);
                let kind = engine.read_u8(a + layout.model_type).map(|k| k & 7);
                line += &format!(
                    ", model {}, type {}",
                    hash.map_or("unreadable".into(), |h| format!("{h:016X}")),
                    kind.map_or("unreadable".into(), |k| k.to_string())
                );
            }
            None => line += ", no entity or archetype behind the handle",
        }
    } else {
        line += ", entity reading not set up";
    }
    out.push(line);
}

fn own_vehicle(game: &mut dyn Game, out: &mut Vec<String>) {
    let Some(ped) = player(game) else {
        out.push("OWN not possible: the player is not available".into());
        return;
    };
    let Some(vehicle) = seated_vehicle(game, ped) else {
        out.push("OWN not possible: the player does not sit in a vehicle".into());
        return;
    };
    let mut args = Args::new();
    args.handle(vehicle).bool(true);
    match game.call(SET_OWNED, &args, 0) {
        Some(_) => out.push(
            "OWN the current vehicle is marked as owned by the player; save the game by hand now"
                .into(),
        ),
        None => out.push(format!("OWN not possible: {SET_OWNED} is not available")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::natives::Results;
    use std::collections::HashMap;

    const CAR: Handle = Handle([22, 0]);

    /// A world with a ped, maybe a car, and ground that appears after some probes.
    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        positions: HashMap<u64, [f32; 3]>,
        rotation: [f32; 3],
        ground_after: u32,
        probes: u32,
        missing: Vec<&'static str>,
        no_car: bool,
        /// The player stands beside the last vehicle instead of sitting in it.
        on_foot: bool,
        in_vehicle_args: Vec<u64>,
        set_to: Option<[f32; 3]>,
        coords_args: Vec<u64>,
        /// The game places things this much higher than asked.
        z_offset: f32,
        sets: u32,
    }

    impl Fake {
        fn new() -> Fake {
            let mut f = Fake {
                ground_after: 3,
                ..Fake::default()
            };
            f.positions.insert(11, [10.0, 20.0, 30.0]);
            f.positions.insert(22, [12.0, 20.0, 30.0]);
            f.rotation = [0.0, 0.0, 1.5];
            f
        }
    }

    fn vec3_of(cells: &[u64]) -> [f32; 3] {
        [
            f32::from_bits(cells[0] as u32),
            f32::from_bits((cells[0] >> 32) as u32),
            f32::from_bits(cells[1] as u32),
        ]
    }

    fn pack(v: [f32; 3]) -> Results {
        let mut r = Results::default();
        r.0[0] = u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32;
        r.0[1] = u64::from(v[2].to_bits());
        r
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
            let c = args.cells();
            let mut r = Results::default();
            match name {
                PLAYER_PED => r.0[0] = 11,
                PLAYER_VEHICLE => {
                    if !self.no_car {
                        r.0[0] = 22;
                    }
                }
                IN_VEHICLE => {
                    self.in_vehicle_args = c.to_vec();
                    r.0[0] = u64::from(!self.on_foot && c[2] == 22);
                }
                ENTITY_COORDS => return Some(pack(self.positions[&c[0]])),
                GET_ROTATION => return Some(pack(self.rotation)),
                SET_COORDS => {
                    self.coords_args = c.to_vec();
                    let to = vec3_of(&c[2..4]);
                    self.set_to = Some(to);
                    self.sets += 1;
                    self.positions
                        .insert(c[0], [to[0], to[1], to[2] + self.z_offset]);
                }
                SET_ROTATION => self.rotation = vec3_of(&c[2..4]),
                SET_HEADING => self.rotation[2] = f32::from_bits(c[2] as u32).to_radians(),
                GROUND_Z => {
                    self.probes += 1;
                    if self.probes > self.ground_after {
                        // SAFETY: the plan passes a pointer to its own float.
                        unsafe { *(c[2] as *mut f32) = 31.0 };
                        r.0[0] = 1;
                    }
                }
                _ => {}
            }
            Some(r)
        }
    }

    #[derive(Default)]
    struct FakeEngine {
        shown: Vec<(String, f32)>,
        refuse: bool,
        off: bool,
        memory: HashMap<usize, u64>,
    }

    impl Engine for FakeEngine {
        fn entity(&mut self, h: Handle) -> usize {
            if h == CAR {
                0x1000
            } else {
                0
            }
        }
        fn read_u64(&self, addr: usize) -> Option<u64> {
            self.memory.get(&addr).copied()
        }
        fn read_u8(&self, addr: usize) -> Option<u8> {
            self.memory.get(&addr).map(|v| *v as u8)
        }
        fn show_text(&mut self, text: &str, ms: f32) -> bool {
            if self.refuse {
                return false;
            }
            self.shown.push((text.to_string(), ms));
            true
        }
        fn can_show_text(&self) -> bool {
            !self.off
        }
        fn can_read_entities(&self) -> bool {
            !self.off
        }
    }

    const LAYOUT: EntityLayout = EntityLayout {
        archetype: 0x20,
        model_hash: 0x60,
        model_type: 0x99,
    };

    fn run(plan: &mut Plan, game: &mut Fake, action: Option<Action>, now: u64) -> Vec<String> {
        let mut out = Vec::new();
        plan.step(
            game,
            &mut FakeEngine::default(),
            &LAYOUT,
            action,
            now,
            &mut out,
        );
        out
    }

    #[test]
    fn mark_remembers_the_vehicle_when_seated_and_the_player_otherwise() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let out = run(&mut plan, &mut game, Some(Action::Mark), 0);
        assert!(
            out[0].starts_with("MARK vehicle at (12.0, 20.0, 30.0)"),
            "{out:?}"
        );
        // the last vehicle is far away: the player is on foot
        game.positions.insert(22, [500.0, 0.0, 0.0]);
        let out = run(&mut plan, &mut game, Some(Action::Mark), 0);
        assert!(
            out[0].starts_with("MARK player at (10.0, 20.0, 30.0)"),
            "{out:?}"
        );
        game.no_car = true;
        assert!(run(&mut plan, &mut game, Some(Action::Mark), 0)[0].starts_with("MARK player"));
    }

    #[test]
    fn on_foot_beside_the_last_vehicle_the_player_is_moved_not_the_vehicle() {
        // the live bug: standing next to the parked car (2 m) had the car teleported away
        let mut game = Fake::new();
        game.on_foot = true;
        assert_eq!(mover(&mut game), Some((Handle([11, 0]), false)));
        let mut plan = Plan::new();
        run(&mut plan, &mut game, Some(Action::Mark), 0);
        game.positions.insert(11, [5000.0, 5000.0, 40.0]);
        let out = run(&mut plan, &mut game, Some(Action::Back), 1000);
        assert!(
            out[0].starts_with("TELEPORT start: moving the player"),
            "{out:?}"
        );
        // seated: the vehicle; the question carries the ped, the vehicle and a false flag
        let mut game = Fake::new();
        assert_eq!(mover(&mut game), Some((CAR, true)));
        assert_eq!(game.in_vehicle_args, vec![11, 0, 22, 0, 0]);
        // without the command the player is moved, never a vehicle
        let mut game = Fake::new();
        game.missing = vec![IN_VEHICLE];
        assert_eq!(mover(&mut game), Some((Handle([11, 0]), false)));
        let out = run(&mut Plan::new(), &mut game, Some(Action::OwnVehicle), 0);
        assert!(out[0].contains("does not sit in a vehicle"), "{out:?}");
    }

    #[test]
    fn teleport_waits_for_the_ground_then_moves_and_restores_the_rotation() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        run(&mut plan, &mut game, Some(Action::Mark), 0);
        // the player drives away
        game.positions.insert(22, [5000.0, 5000.0, 40.0]);
        game.positions.insert(11, [5000.0, 5000.0, 40.0]);
        game.rotation = [0.0, 0.0, 3.0];
        let out = run(&mut plan, &mut game, Some(Action::Back), 1000);
        assert!(out[0].starts_with("TELEPORT start: moving the vehicle from (5000.0, 5000.0, 40.0) to (12.0, 20.0, 30.0)"), "{out:?}");
        assert!(plan.is_busy());
        let mut lines = out;
        let mut now = 1000;
        while game.set_to.is_none() {
            now += 100;
            lines.extend(run(&mut plan, &mut game, None, now));
            assert!(now < 5000);
        }
        assert!(
            lines
                .iter()
                .any(|l| l.contains("ground found after 300 ms at height 31.0")),
            "{lines:?}"
        );
        assert!(
            game.calls.iter().filter(|c| *c == FOCUS_POS).count() >= 4,
            "focus asked every frame"
        );
        assert!(game.calls.iter().filter(|c| *c == COLLISION_A).count() >= 4);
        assert!(
            !game.calls.contains(&COLLISION_B.to_string()),
            "the second handler is only a fallback"
        );
        assert_eq!(game.set_to, Some([12.0, 20.0, 30.0]));
        assert_eq!(game.coords_args[0], 22, "the vehicle handle was moved");
        assert_eq!(f32::from_bits(game.coords_args[8] as u32), -1.0);
        while plan.is_busy() {
            now += 100;
            lines.extend(run(&mut plan, &mut game, None, now));
            assert!(now < 9000);
        }
        assert!(
            lines
                .iter()
                .any(|l| l.contains("moved: now at (12.0, 20.0, 30.0) (0.0 m from the target)")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("rotation restored to (0.0, 0.0, 1.5)")),
            "{lines:?}"
        );
        assert_eq!(game.rotation, [0.0, 0.0, 1.5]);
        assert_eq!(game.calls.last().unwrap(), FOCUS_CLEAR);
        assert!(lines.last().unwrap().contains("focus released"));
    }

    #[test]
    fn a_height_offset_of_the_game_is_corrected_once_and_remembered() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                z_offset: 0.9,
                ..Fake::new()
            },
        );
        let mut lines = Vec::new();
        for round in 0..2 {
            run(&mut plan, &mut game, Some(Action::Mark), 0);
            game.positions.insert(22, [5000.0, 5000.0, 40.0]);
            game.positions.insert(11, [5000.0, 5000.0, 40.0]);
            game.sets = 0;
            let mut now = 10_000 * (round + 1);
            lines.extend(run(&mut plan, &mut game, Some(Action::Back), now));
            let end = now + 6_000;
            while plan.is_busy() {
                now += 100;
                lines.extend(run(&mut plan, &mut game, None, now));
                assert!(now < end);
            }
            if round == 0 {
                assert_eq!(game.sets, 2, "moved, then corrected");
            } else {
                assert_eq!(game.sets, 1, "the bias is applied at once");
            }
            let at = game.positions[&22];
            assert!(
                (at[2] - 30.9).abs() < 0.01 || (at[2] - 30.0).abs() < 0.01,
                "{at:?}"
            );
            // the player sits in the car: the next round marks where both now are
            game.positions.insert(11, at);
        }
        assert!(
            lines
                .iter()
                .any(|l| l.contains("height was off by 0.9 m: set again with a bias of -0.9 m")),
            "{lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.contains("height was off"))
                .count(),
            1,
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("TELEPORT final position")),
            "{lines:?}"
        );
    }

    #[test]
    fn go_keeps_the_first_spot_and_goes_back_to_it() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        game.positions.insert(22, [100.0, 200.0, 5.0]);
        game.positions.insert(11, [100.0, 200.0, 5.0]);
        let mut now = 1000;
        let mut lines = Vec::new();
        plan.go(&mut game, Some([-784.0, 1134.0, 2.0]), now, &mut lines);
        assert!(lines.iter().any(|l| l.starts_with("MARK ")), "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("TELEPORT start") && l.contains("(-784.0, 1134.0, 2.0)")),
            "{lines:?}"
        );
        // a second ask while the first runs is refused
        let mut again = Vec::new();
        plan.go(&mut game, Some([1.0, 2.0, 3.0]), now, &mut again);
        assert!(again[0].contains("busy"), "{again:?}");
        while plan.is_busy() {
            now += 100;
            lines.extend(run(&mut plan, &mut game, None, now));
            assert!(now < 20_000);
        }
        assert_eq!(game.set_to, Some([-784.0, 1134.0, 2.0]));
        // back: the first spot, not the last target
        let mut back = Vec::new();
        plan.go(&mut game, None, now, &mut back);
        assert!(
            back.iter()
                .any(|l| l.contains("TELEPORT start") && l.contains("(100.0, 200.0, 5.0)")),
            "{back:?}"
        );
        // a second tp keeps the first spot
        while plan.is_busy() {
            now += 100;
            run(&mut plan, &mut game, None, now);
            assert!(now < 40_000);
        }
        let mut more = Vec::new();
        plan.go(&mut game, Some([7.0, 8.0, 9.0]), now, &mut more);
        assert!(!more.iter().any(|l| l.starts_with("MARK ")), "{more:?}");
    }

    #[test]
    fn going_back_without_a_first_spot_says_so() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let mut out = Vec::new();
        plan.go(&mut game, None, 0, &mut out);
        assert!(out[0].contains("no first spot"), "{out:?}");
    }

    #[test]
    fn teleport_gives_up_without_moving_when_there_is_no_ground() {
        let (mut plan, mut game) = (
            Plan::new(),
            Fake {
                ground_after: u32::MAX,
                ..Fake::new()
            },
        );
        run(&mut plan, &mut game, Some(Action::Mark), 0);
        run(&mut plan, &mut game, Some(Action::Back), 0);
        let mut lines = Vec::new();
        let mut now = 0;
        while plan.is_busy() {
            now += 100;
            lines.extend(run(&mut plan, &mut game, None, now));
            assert!(now < 20_000);
        }
        assert!(game.set_to.is_none(), "nothing was moved");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("also requesting with the second handler")),
            "{lines:?}"
        );
        assert!(game.calls.contains(&COLLISION_B.to_string()));
        assert!(
            lines.last().unwrap().contains("gave up after 10000 ms"),
            "{lines:?}"
        );
        assert_eq!(game.calls.last().unwrap(), FOCUS_CLEAR);
    }

    #[test]
    fn a_second_press_cancels_and_missing_pieces_are_reported() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        assert!(run(&mut plan, &mut game, Some(Action::Back), 0)[0].contains("nothing marked yet"));
        run(&mut plan, &mut game, Some(Action::Mark), 0);
        game.ground_after = u32::MAX;
        run(&mut plan, &mut game, Some(Action::Back), 0);
        assert_eq!(
            run(&mut plan, &mut game, Some(Action::Back), 100)[0],
            "TELEPORT cancelled"
        );
        assert!(!plan.is_busy());
        assert_eq!(game.calls.last().unwrap(), FOCUS_CLEAR);
        let mut game = Fake {
            missing: vec![GROUND_Z],
            ..Fake::new()
        };
        let mut plan = Plan::new();
        run(&mut plan, &mut game, Some(Action::Mark), 0);
        let out = run(&mut plan, &mut game, Some(Action::Back), 0);
        assert!(
            out[0].contains("GET_GROUND_Z_FOR_3D_COORD is not available"),
            "{out:?}"
        );
        assert!(!plan.is_busy());
    }

    #[test]
    fn the_heading_test_sets_each_value_and_reads_the_rotation_back() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let out = run(&mut plan, &mut game, Some(Action::Heading), 0);
        assert!(
            out[0].starts_with("HEADING test started: 10 values"),
            "{out:?}"
        );
        // a second press while it runs is ignored
        assert!(run(&mut plan, &mut game, Some(Action::Heading), 100)[0].contains("still running"));
        let mut lines = out;
        let mut now = 0;
        while plan.heading.is_some() {
            now += 100;
            lines.extend(run(&mut plan, &mut game, None, now));
            assert!(now < 20_000);
        }
        assert!(
            lines.contains(
                &"HEADING set 0: rotation z 0.000 (about 0 degrees if radians)".to_string()
            ),
            "{lines:?}"
        );
        // the fake treats the value as degrees: 90 -> 1.571 rad
        assert!(
            lines.contains(
                &"HEADING set 90: rotation z 1.571 (about 90 degrees if radians)".to_string()
            ),
            "{lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.starts_with("HEADING set"))
                .count(),
            10
        );
        assert_eq!(lines.last().unwrap(), "HEADING test done");
        // it can run again
        assert!(
            run(&mut plan, &mut game, Some(Action::Heading), now + 5000)[0]
                .starts_with("HEADING test started")
        );
    }

    #[test]
    fn notices_and_clearing() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let mut engine = FakeEngine::default();
        let mut out = Vec::new();
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::Notice),
            0,
            &mut out,
        );
        assert_eq!(
            engine.shown,
            vec![("Vice City Estates: notice test".to_string(), 5000.0)]
        );
        assert!(out[0].starts_with("NOTICE shown"));
        engine.refuse = true;
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::Notice),
            0,
            &mut out,
        );
        assert_eq!(out[1], "NOTICE refused");
        engine.off = true;
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::Notice),
            0,
            &mut out,
        );
        assert!(out[2].contains("not set up"));
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::NoticeClear),
            0,
            &mut out,
        );
        assert_eq!(out[3], "NOTICE clear sent for message kind 4");
        assert_eq!(game.calls.last().unwrap(), UI_CLEAR);
    }

    #[test]
    fn vehicle_info_reads_the_model_through_checked_reads() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let mut engine = FakeEngine::default();
        engine.memory.insert(0x1000 + 0x20, 0x5000);
        engine.memory.insert(0x5000 + 0x60, 0xABCD);
        engine.memory.insert(0x5000 + 0x99, 0x0D); // low three bits: 5
        let mut out = Vec::new();
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::VehicleInfo),
            0,
            &mut out,
        );
        assert_eq!(
            out[0],
            "VEHICLE handle 16/0, 2.0 m from the player, model 000000000000ABCD, type 5"
        );
        engine.memory.clear();
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::VehicleInfo),
            0,
            &mut out,
        );
        assert!(
            out[1].ends_with("no entity or archetype behind the handle"),
            "{out:?}"
        );
        game.no_car = true;
        plan.step(
            &mut game,
            &mut engine,
            &LAYOUT,
            Some(Action::VehicleInfo),
            0,
            &mut out,
        );
        assert_eq!(out[2], "VEHICLE the player has no vehicle");
    }

    #[test]
    fn owning_needs_a_seated_vehicle() {
        let (mut plan, mut game) = (Plan::new(), Fake::new());
        let out = run(&mut plan, &mut game, Some(Action::OwnVehicle), 0);
        assert!(out[0].contains("marked as owned"), "{out:?}");
        assert_eq!(game.calls.last().unwrap(), SET_OWNED);
        game.positions.insert(22, [900.0, 0.0, 0.0]);
        let out = run(&mut plan, &mut game, Some(Action::OwnVehicle), 0);
        assert!(out[0].contains("does not sit in a vehicle"), "{out:?}");
    }
}
