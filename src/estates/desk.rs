//! The live-test desk: `lt enter`, `lt leave` and `lt furnish` from the query channel, carried
//! out by the real host on the mod's frame thread.
//!
//! The query channel only queues a request ([`super::ask`]); the frame that drives the mod serves
//! it here, inside the same panic guard as the rest of the mod, so a panic stops a running move
//! through `abort_move` like any other error. A move is watched: a line after 1 s, 3 s and 10 s
//! while it runs, and a final line with the outcome, the position before and after and the time
//! it took. Nothing is charged: these probes move the player for free and touch no fare, refund
//! or state file. A property id is a catalog id; the interior key and the door spot come from the
//! catalog.

use crate::core::catalog::{Catalog, Property};
use crate::core::controller::{Host, MoveState};

/// When a running move is reported (milliseconds after it was accepted).
pub const CHECKS_MS: [u64; 3] = [1_000, 3_000, 10_000];
/// A move still running after this long is no longer watched (the mover's own lines go on).
pub const WATCH_MAX_MS: u64 = 60_000;

/// A request of the live-test probes for the real host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAsk {
    /// Into the property's interior (catalog `interior`).
    Enter(String),
    /// Out to the property's tested outdoor spot (catalog `door`).
    Leave(String),
    /// A furnishing set of the property's interior (`None`: the catalog interior the player is
    /// in now).
    Furnish {
        id: Option<String>,
        set: String,
        on: bool,
    },
}

impl HostAsk {
    /// How the probe lines name the request.
    pub fn label(&self) -> String {
        match self {
            HostAsk::Enter(id) => format!("enter {id}"),
            HostAsk::Leave(id) => format!("leave {id}"),
            HostAsk::Furnish { id, set, on } => format!(
                "furnish {}{set} {}",
                id.as_ref().map_or(String::new(), |i| format!("{i} ")),
                if *on { "on" } else { "off" }
            ),
        }
    }
}

/// What the frame knows besides the host when it serves a request.
pub struct Scene<'a> {
    pub catalog: &'a Catalog,
    pub now: u64,
    /// The player exists (not a loading screen).
    pub ready: bool,
    /// A move of the controller's own is still running.
    pub mod_moving: bool,
    pub menu_open: bool,
}

struct Watch {
    n: usize,
    what: String,
    started: u64,
    before: Option<[f32; 3]>,
    /// The interior the final line checks the player against.
    interior: Option<String>,
    /// How many of [`CHECKS_MS`] were reported.
    said: usize,
}

/// The requests served and the move being watched.
#[derive(Default)]
pub struct Desk {
    watch: Option<Watch>,
}

pub fn fmt_pos(p: Option<[f32; 3]>) -> String {
    match p {
        Some([x, y, z]) => format!("({x:.1}, {y:.1}, {z:.1})"),
        None => "unknown".into(),
    }
}

pub fn state_name(s: MoveState) -> &'static str {
    match s {
        MoveState::Idle => "Idle",
        MoveState::Busy => "Busy",
        MoveState::Done => "Done",
        MoveState::Failed => "Failed",
    }
}

fn find<'a>(catalog: &'a Catalog, id: &str) -> Result<&'a Property, String> {
    catalog
        .properties
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("refused: no property {id:?} in the catalog; nothing done"))
}

impl Desk {
    /// Whether a move is being watched.
    #[cfg(test)]
    pub fn watching(&self) -> bool {
        self.watch.is_some()
    }

    /// Serves one request (line `n` of the command file).
    pub fn serve(
        &mut self,
        n: usize,
        ask: HostAsk,
        scene: &Scene,
        host: &mut dyn Host,
        out: &mut Vec<String>,
    ) {
        let what = ask.label();
        if let Err(e) = self.try_serve(n, &what, ask, scene, host, out) {
            out.push(format!("Q{n} LT {what} {e}"));
        }
    }

    fn try_serve(
        &mut self,
        n: usize,
        what: &str,
        ask: HostAsk,
        scene: &Scene,
        host: &mut dyn Host,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if !scene.ready {
            return Err("refused: the game is not playable now (loading); nothing done".into());
        }
        let (interior, door) = match &ask {
            HostAsk::Furnish { id, set, on } => {
                return self.furnish(n, what, id.as_deref(), set, *on, scene, host, out)
            }
            HostAsk::Enter(id) => {
                let p = find(scene.catalog, id)?;
                let i = p.interior.clone().ok_or_else(|| {
                    format!("refused: property {id:?} has no `interior` line; nothing done")
                })?;
                (Some(i), None)
            }
            HostAsk::Leave(id) => {
                let p = find(scene.catalog, id)?;
                let d = p.door.ok_or_else(|| {
                    format!(
                        "refused: property {id:?} has no `door` line (a tested outdoor spot); nothing done"
                    )
                })?;
                (p.interior.clone(), Some(d))
            }
        };
        if let Some(w) = &self.watch {
            return Err(format!(
                "refused: the move of Q{} is still running; nothing done",
                w.n
            ));
        }
        if scene.mod_moving {
            return Err("refused: a move of the mod itself is running; nothing done".into());
        }
        if scene.menu_open {
            return Err("refused: close the estates menu first; nothing done".into());
        }
        if host.move_state() == MoveState::Busy {
            return Err("refused: a move is still running; nothing done".into());
        }
        let before = host.player_position();
        let accepted = match (door, &interior) {
            (Some(d), _) => host.leave_interior(d),
            (None, Some(i)) => host.enter_interior(i),
            (None, None) => false,
        };
        let target = match door {
            Some(d) => format!("door {}", fmt_pos(Some(d))),
            None => format!("interior {}", interior.as_deref().unwrap_or("?")),
        };
        if !accepted {
            return Err(format!(
                "to {target}: the host refused (see the ESTATES lines); nothing moved, the player is at {}",
                fmt_pos(before)
            ));
        }
        let state = host.move_state();
        out.push(format!(
            "Q{n} LT {what} to {target}: accepted, state {}, from {}",
            state_name(state),
            fmt_pos(before)
        ));
        let w = Watch {
            n,
            what: what.to_string(),
            started: scene.now,
            before,
            interior,
            said: 0,
        };
        if state == MoveState::Busy {
            self.watch = Some(w);
        } else {
            out.push(final_line(&w, state, scene.now, host));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn furnish(
        &mut self,
        n: usize,
        what: &str,
        id: Option<&str>,
        set: &str,
        on: bool,
        scene: &Scene,
        host: &mut dyn Host,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        let p = match id {
            Some(id) => {
                let p = find(scene.catalog, id)?;
                if p.interior.is_none() {
                    return Err(format!(
                        "refused: property {id:?} has no `interior` line; nothing done"
                    ));
                }
                p
            }
            None => scene
                .catalog
                .properties
                .iter()
                .find(|p| {
                    p.interior
                        .as_deref()
                        .is_some_and(|i| host.player_in_interior(i))
                })
                .ok_or("refused: the player is in no catalog interior; name it: `lt furnish ID SET on|off go`")?,
        };
        let listed = p.furnish.iter().any(|f| f.name.eq_ignore_ascii_case(set));
        let done = host.set_furnishing(&p.id, set, on);
        out.push(format!(
            "Q{n} LT {what} in {}: {}{}",
            p.id,
            if done {
                "switched (the game took the command); tell what changed in the room"
            } else {
                "not switched (8-digit hex set key, the interior loaded and near, [natives] ACTIVATE/DEACTIVATE_INTERIOR_ENTITY_SET; see the ESTATES lines)"
            },
            if listed {
                ""
            } else {
                "; the set is not in the property's `furnish` lines"
            }
        ));
        Ok(())
    }

    /// Per frame, after the host moved: the follow-up lines of the watched move.
    pub fn step(&mut self, host: &mut dyn Host, now: u64, out: &mut Vec<String>) {
        let Some(w) = self.watch.as_mut() else {
            return;
        };
        let elapsed = now.saturating_sub(w.started);
        let state = host.move_state();
        if state != MoveState::Busy {
            let w = self.watch.take().expect("watched");
            out.push(final_line(&w, state, now, host));
            return;
        }
        while w.said < CHECKS_MS.len() && elapsed >= CHECKS_MS[w.said] {
            out.push(format!(
                "Q{} LT {} after {} s: Busy, the player is at {}",
                w.n,
                w.what,
                CHECKS_MS[w.said] / 1000,
                fmt_pos(host.player_position())
            ));
            w.said += 1;
        }
        if elapsed >= WATCH_MAX_MS {
            out.push(format!(
                "Q{} LT {} final: still Busy after {} s, no longer watched (the ESTATES move lines go on)",
                w.n,
                w.what,
                WATCH_MAX_MS / 1000
            ));
            self.watch = None;
        }
    }

    /// The mod stopped after an error (the host stopped the move): the watch ends with a line.
    pub fn abort(&mut self, out: &mut Vec<String>) {
        if let Some(w) = self.watch.take() {
            out.push(format!(
                "Q{} LT {} final: the mod stopped after an error, the move was stopped (counts as failed)",
                w.n, w.what
            ));
        }
    }
}

fn final_line(w: &Watch, state: MoveState, now: u64, host: &mut dyn Host) -> String {
    let after = host.player_position();
    let inside = match &w.interior {
        Some(i) => format!(
            "; inside the interior: {}",
            if host.player_in_interior(i) {
                "yes"
            } else {
                "no"
            }
        ),
        None => String::new(),
    };
    format!(
        "Q{} LT {} final: {} after {:.1} s; before {} after {}{inside}",
        w.n,
        w.what,
        state_name(state),
        now.saturating_sub(w.started) as f64 / 1000.0,
        fmt_pos(w.before),
        fmt_pos(after)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::catalog;
    use crate::core::controller::tests::FakeHost;

    const CATALOG: &str = "\
property house_a
name House A
type villa
district hills
price 500000
entrance 10.0 20.0 3.0
interior 00000000000000aa
door 12.0 22.0 3.0
access teleport
usable yes
furnish 0000beef 1000
end

property no_door
name No Door
type villa
district hills
price 500000
entrance 30.0 40.0 3.0
interior 00000000000000bb
usable yes
end
";

    fn cat() -> Catalog {
        let (c, notes) = catalog::parse(CATALOG);
        assert!(notes.is_empty(), "{notes:?}");
        c
    }

    fn scene(c: &Catalog, now: u64) -> Scene<'_> {
        Scene {
            catalog: c,
            now,
            ready: true,
            mod_moving: false,
            menu_open: false,
        }
    }

    fn slow_host() -> FakeHost {
        let mut h = FakeHost::new();
        h.async_moves = true;
        h.position = [1.0, 2.0, 3.0];
        h
    }

    #[test]
    fn an_enter_is_watched_until_it_ends_with_positions_and_time() {
        let c = cat();
        let (mut d, mut h, mut out) = (Desk::default(), slow_host(), Vec::new());
        d.serve(
            4,
            HostAsk::Enter("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(out[0].starts_with("Q4 LT enter house_a to interior 00000000000000aa: accepted, state Busy, from (1.0, 2.0, 3.0)"), "{out:?}");
        assert!(d.watching());
        d.step(&mut h, 500, &mut out);
        assert_eq!(out.len(), 1, "nothing before 1 s");
        d.step(&mut h, 1_000, &mut out);
        assert!(
            out[1].contains("Q4 LT enter house_a after 1 s: Busy"),
            "{out:?}"
        );
        d.step(&mut h, 3_100, &mut out);
        assert!(out[2].contains("after 3 s"), "{out:?}");
        h.finish_move(true);
        h.position = [5.0, 6.0, 7.0];
        d.step(&mut h, 4_200, &mut out);
        assert_eq!(
            out[3],
            "Q4 LT enter house_a final: Done after 4.2 s; before (1.0, 2.0, 3.0) after (5.0, 6.0, 7.0); inside the interior: yes"
        );
        assert!(!d.watching());
        d.step(&mut h, 20_000, &mut out);
        assert_eq!(out.len(), 4, "no lines after the final one");
    }

    #[test]
    fn a_failed_leave_and_a_second_move_while_one_runs() {
        let c = cat();
        let (mut d, mut h, mut out) = (Desk::default(), slow_host(), Vec::new());
        d.serve(
            2,
            HostAsk::Leave("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(
            out[0].contains("to door (12.0, 22.0, 3.0): accepted"),
            "{out:?}"
        );
        d.serve(
            3,
            HostAsk::Leave("house_a".into()),
            &scene(&c, 100),
            &mut h,
            &mut out,
        );
        assert_eq!(
            out[1],
            "Q3 LT leave house_a refused: the move of Q2 is still running; nothing done"
        );
        for t in [1_000, 3_000, 10_000] {
            d.step(&mut h, t, &mut out);
        }
        assert_eq!(out.len(), 5, "{out:?}");
        assert!(out[4].contains("after 10 s"));
        h.finish_move(false);
        d.step(&mut h, 14_000, &mut out);
        assert!(
            out[5].starts_with("Q2 LT leave house_a final: Failed after 14.0 s"),
            "{out:?}"
        );
        // a leave the host refuses at once: nothing is watched
        let mut h = FakeHost::new();
        h.refuse_enter = true;
        let mut out = Vec::new();
        d.serve(
            5,
            HostAsk::Leave("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(out[0].contains("the host refused"), "{out:?}");
        assert!(!d.watching());
    }

    #[test]
    fn a_host_that_moves_at_once_gets_its_final_line_at_once() {
        let c = cat();
        let (mut d, mut h, mut out) = (Desk::default(), FakeHost::new(), Vec::new());
        h.move_now = MoveState::Done;
        d.serve(
            1,
            HostAsk::Leave("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[1].contains("final: Done after 0.0 s"), "{out:?}");
        assert!(out[1].contains("inside the interior: no"), "{out:?}");
        assert!(!d.watching());
    }

    #[test]
    fn refusals_name_the_reason_and_touch_nothing() {
        let c = cat();
        let mut h = slow_host();
        let mut d = Desk::default();
        let cases: Vec<(HostAsk, Scene, &str)> = vec![
            (
                HostAsk::Enter("nope".into()),
                scene(&c, 0),
                "no property \"nope\"",
            ),
            (
                HostAsk::Leave("no_door".into()),
                scene(&c, 0),
                "no `door` line",
            ),
            (
                HostAsk::Enter("house_a".into()),
                Scene {
                    ready: false,
                    ..scene(&c, 0)
                },
                "not playable",
            ),
            (
                HostAsk::Enter("house_a".into()),
                Scene {
                    mod_moving: true,
                    ..scene(&c, 0)
                },
                "move of the mod itself",
            ),
            (
                HostAsk::Enter("house_a".into()),
                Scene {
                    menu_open: true,
                    ..scene(&c, 0)
                },
                "close the estates menu",
            ),
            (
                HostAsk::Furnish {
                    id: None,
                    set: "0000beef".into(),
                    on: true,
                },
                scene(&c, 0),
                "in no catalog interior",
            ),
        ];
        for (ask, sc, why) in cases {
            let mut out = Vec::new();
            d.serve(9, ask, &sc, &mut h, &mut out);
            assert_eq!(out.len(), 1, "{out:?}");
            assert!(
                out[0].contains(why) && out[0].contains("refused"),
                "{why}: {out:?}"
            );
        }
        assert!(
            h.queued.is_none() && h.furnishing.is_empty(),
            "the host was not asked"
        );
        // a move of someone else running in the host
        h.move_now = MoveState::Busy;
        let mut out = Vec::new();
        d.serve(
            9,
            HostAsk::Enter("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(out[0].contains("a move is still running"), "{out:?}");
    }

    #[test]
    fn furnishing_uses_the_named_property_or_the_one_the_player_is_in() {
        let c = cat();
        let (mut d, mut h, mut out) = (Desk::default(), FakeHost::new(), Vec::new());
        let ask = |id: Option<&str>, set: &str, on| HostAsk::Furnish {
            id: id.map(String::from),
            set: set.into(),
            on,
        };
        d.serve(
            1,
            ask(Some("house_a"), "0000beef", true),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert_eq!(out[0], "Q1 LT furnish house_a 0000beef on in house_a: switched (the game took the command); tell what changed in the room");
        h.interior = Some("00000000000000bb".into());
        d.serve(
            2,
            ask(None, "12345678", false),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(
            out[1].starts_with("Q2 LT furnish 12345678 off in no_door: switched"),
            "{out:?}"
        );
        assert!(
            out[1].ends_with("not in the property's `furnish` lines"),
            "{out:?}"
        );
        h.refuse_furnish = true;
        d.serve(
            3,
            ask(Some("house_a"), "0000beef", false),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        assert!(out[2].contains("not switched"), "{out:?}");
        assert_eq!(h.furnishing.len(), 3);
        assert_eq!(
            h.furnishing[1],
            ("no_door".into(), "12345678".into(), false, true)
        );
    }

    #[test]
    fn a_stopped_mod_ends_the_watch_and_a_long_move_is_dropped() {
        let c = cat();
        let (mut d, mut h, mut out) = (Desk::default(), slow_host(), Vec::new());
        d.serve(
            7,
            HostAsk::Enter("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        d.abort(&mut out);
        assert!(
            out[1].contains("Q7 LT enter house_a final: the mod stopped"),
            "{out:?}"
        );
        d.abort(&mut out);
        assert_eq!(out.len(), 2, "told once");
        // the host's abort_move ends the move as failed
        h.finish_move(false);
        let mut out = Vec::new();
        d.serve(
            8,
            HostAsk::Enter("house_a".into()),
            &scene(&c, 0),
            &mut h,
            &mut out,
        );
        d.step(&mut h, WATCH_MAX_MS, &mut out);
        assert!(
            out.last().unwrap().contains("still Busy after 60 s"),
            "{out:?}"
        );
        assert!(!d.watching());
    }

    #[test]
    fn labels_and_state_names() {
        assert_eq!(HostAsk::Enter("a".into()).label(), "enter a");
        assert_eq!(
            HostAsk::Furnish {
                id: None,
                set: "0000beef".into(),
                on: false
            }
            .label(),
            "furnish 0000beef off"
        );
        assert_eq!(state_name(MoveState::Failed), "Failed");
        assert_eq!(fmt_pos(None), "unknown");
    }
}
