//! Runs the controller inside the game's frame: the menu every frame, the rules a few times a
//! second, nothing while the game is loading, the rules not while it is paused (when that can be
//! told), and the start-up work (notices, ending an interrupted viewing) once the game has been
//! playable for a moment. Plain logic over a [`Host`] and the menu's parts, so it is tested with
//! fakes; [`Guard`] keeps a panic in the mod from reaching the game.

use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::core::controller::{Controller, Host};
use crate::gate::{Gate, GateMem, Resolver};
use crate::overlay_menu::{Display, Inputs, KeyReader, OverlayMenu};

/// The rules run at most this often (milliseconds).
pub const LOGIC_EVERY_MS: u64 = 250;
/// The game must be playable this long before an interrupted viewing is ended.
pub const SETTLE_MS: u64 = 3_000;
/// A failed end of an interrupted viewing is tried again this often.
pub const RESTORE_RETRY_MS: u64 = 10_000;
/// Not playable for this long counts as a new load (the start-up work runs again).
pub const RELOAD_MS: u64 = 3_000;

/// What the frame knows about the game.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    /// Milliseconds since the mod started.
    pub now: u64,
    /// The player exists (not a loading screen).
    pub ready: bool,
    /// The game clock is paused (a pause menu).
    pub paused: bool,
    /// The menu keys down now: toggle, up, down, select, back. Read system-wide, so they count
    /// only while `focused`.
    pub keys: [bool; 5],
    /// A window of the game's process is in front.
    pub focused: bool,
}

/// The pieces the menu draws with and locks the input through.
pub struct MenuParts<'a> {
    pub gate: &'a mut Gate,
    pub mem: &'a mut dyn GateMem,
    pub res: &'a dyn Resolver,
    pub display: &'a dyn Display,
}

pub struct Driver {
    controller: Controller,
    menu: OverlayMenu,
    keys: KeyReader,
    last_logic: Option<u64>,
    ready_since: Option<u64>,
    not_ready_since: Option<u64>,
    flushed: bool,
    /// The interrupted viewing is dealt with (or there was none) since the last load.
    restored: bool,
    /// `restore_after_load` was asked since the last load.
    restore_tried: bool,
    next_restore: u64,
}

impl Driver {
    pub fn new(controller: Controller, menu: OverlayMenu, keys: KeyReader) -> Driver {
        Driver {
            controller,
            menu,
            keys,
            last_logic: None,
            ready_since: None,
            not_ready_since: None,
            flushed: false,
            restored: false,
            restore_tried: false,
            next_restore: 0,
        }
    }

    /// The controller (read only: the live-test desk looks up catalog ids and the mod's moves).
    pub fn controller(&self) -> &Controller {
        &self.controller
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_open()
    }

    /// One frame. Never waits for anything.
    pub fn step(
        &mut self,
        f: Frame,
        host: &mut dyn Host,
        parts: MenuParts<'_>,
        out: &mut Vec<String>,
    ) {
        // the reader still sees the keys, so a key held while the game comes back is no press
        let mut input = self.keys.edges(f.keys);
        if !f.focused || !parts.display.working() {
            input = Inputs::default();
            self.menu.close();
        }
        if !f.ready {
            self.ready_since = None;
            let since = *self.not_ready_since.get_or_insert(f.now);
            if f.now.saturating_sub(since) >= RELOAD_MS && self.restore_tried {
                self.restored = false;
                self.restore_tried = false;
                out.push(
                    "ESTATES the game is loading: the start-up checks run again after it".into(),
                );
            }
            // a menu left open is closed; the step hides it and gives the input back
            self.menu.close();
            self.menu.step(
                Inputs::default(),
                &mut self.controller,
                host,
                parts.gate,
                parts.mem,
                parts.res,
                parts.display,
                out,
            );
            return;
        }
        self.not_ready_since = None;
        let ready_since = *self.ready_since.get_or_insert(f.now);
        self.menu.step(
            input,
            &mut self.controller,
            host,
            parts.gate,
            parts.mem,
            parts.res,
            parts.display,
            out,
        );
        if f.paused {
            return;
        }
        if self
            .last_logic
            .is_some_and(|t| f.now.saturating_sub(t) < LOGIC_EVERY_MS)
        {
            return;
        }
        self.last_logic = Some(f.now);
        if !self.flushed {
            self.flushed = true;
            self.controller.flush_startup_notices(host);
        }
        if !self.restored
            && f.now.saturating_sub(ready_since) >= SETTLE_MS
            && f.now >= self.next_restore
            && !self.controller.moving()
        {
            self.controller.restore_after_load(host);
            self.restore_tried = true;
            self.next_restore = f.now + RESTORE_RETRY_MS;
        }
        self.controller.tick(host);
        // a slow move out ends in the tick: done once no viewing is left
        if self.restore_tried && self.controller.state.viewing.is_none() {
            self.restored = true;
        }
    }

    /// After a failure: hide the menu and give the input back (best effort).
    pub fn release(&mut self, host: &mut dyn Host, parts: MenuParts<'_>, out: &mut Vec<String>) {
        self.menu.close();
        self.menu.step(
            Inputs::default(),
            &mut self.controller,
            host,
            parts.gate,
            parts.mem,
            parts.res,
            parts.display,
            out,
        );
    }
}

/// Runs a step so that a panic in it cannot reach the game: after the first panic the step is
/// never run again and the cleanup runs once.
#[derive(Default)]
pub struct Guard {
    disabled: bool,
}

impl Guard {
    #[cfg(test)]
    pub fn disabled(&self) -> bool {
        self.disabled
    }

    /// Runs `step` on `ctx` unless disabled; returns whether it ran and finished.
    pub fn run<C>(
        &mut self,
        ctx: &mut C,
        step: impl FnOnce(&mut C),
        cleanup: impl FnOnce(&mut C),
        out: &mut Vec<String>,
    ) -> bool {
        if self.disabled {
            return false;
        }
        if catch_unwind(AssertUnwindSafe(|| step(ctx))).is_ok() {
            return true;
        }
        self.disabled = true;
        out.push("ESTATES stopped after an error in the mod: the game goes on without it (see the lines before)".into());
        if catch_unwind(AssertUnwindSafe(|| cleanup(ctx))).is_err() {
            out.push("ESTATES the clean-up after the error failed too".into());
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::controller::tests::{controller, FakeHost, FakeMove};
    use crate::core::state::Viewing;
    use crate::gate::tests::{layout, resolver, world};
    use crate::menu_view::Assets;
    use crate::overlay_menu::Keys;
    use crate::overlay_window::Frame as Picture;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeDisplay {
        shown: RefCell<usize>,
        hides: RefCell<usize>,
        /// The window's thread died.
        broken: bool,
    }

    impl Display for FakeDisplay {
        fn show(&self, _: Picture) {
            *self.shown.borrow_mut() += 1;
        }
        fn hide(&self) {
            *self.hides.borrow_mut() += 1;
        }
        fn client_size(&self) -> (i32, i32) {
            (1920, 1080)
        }
        fn working(&self) -> bool {
            !self.broken
        }
    }

    struct Rig {
        d: Driver,
        h: FakeHost,
        gate: Gate,
        mem: crate::gate::tests::Fake,
        display: FakeDisplay,
        out: Vec<String>,
        /// Whether the game's window is in front (keys typed elsewhere must not count).
        focused: bool,
    }

    impl Rig {
        fn new() -> Rig {
            let menu = OverlayMenu::new(Assets::new(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets"),
            ));
            Rig {
                d: Driver::new(controller(None), menu, KeyReader::new(Keys::default())),
                h: FakeHost::new(),
                gate: Gate::new(layout(2)),
                mem: world(&[0x03, 0x02]),
                display: FakeDisplay::default(),
                out: Vec::new(),
                focused: true,
            }
        }

        fn step(&mut self, now: u64, ready: bool, paused: bool, keys: [bool; 5]) {
            let parts = MenuParts {
                gate: &mut self.gate,
                mem: &mut self.mem,
                res: &resolver,
                display: &self.display,
            };
            self.d.step(
                Frame {
                    now,
                    ready,
                    paused,
                    keys,
                    focused: self.focused,
                },
                &mut self.h,
                parts,
                &mut self.out,
            );
        }

        /// One press of the menu key (down, then up).
        fn press_toggle(&mut self, now: u64) {
            self.step(now, true, false, [true, false, false, false, false]);
            self.step(now + 16, true, false, [false; 5]);
        }
    }

    #[test]
    fn the_rules_run_a_few_times_a_second_not_every_frame() {
        let mut r = Rig::new();
        r.d.controller.state.viewing = None;
        let mut ticks = 0;
        let mut last = r.d.last_logic;
        for i in 0..120u64 {
            r.step(i * 16, true, false, [false; 5]);
            if r.d.last_logic != last {
                ticks += 1;
                last = r.d.last_logic;
            }
        }
        // 1.9 s of frames: one run at once, then one per 250 ms
        assert!((7..=9).contains(&ticks), "{ticks}");
    }

    #[test]
    fn nothing_runs_while_loading_and_the_rules_wait_while_paused() {
        let mut r = Rig::new();
        for i in 0..50 {
            r.step(i * 16, false, false, [false; 5]);
        }
        assert!(r.d.last_logic.is_none(), "loading: no rules");
        r.step(1_000, true, true, [false; 5]);
        assert!(r.d.last_logic.is_none(), "paused: no rules");
        r.step(1_100, true, true, [true, false, false, false, false]);
        assert!(r.d.menu_open(), "the menu works while paused");
        assert!(r.d.last_logic.is_none());
        r.step(1_200, true, false, [false; 5]);
        assert_eq!(r.d.last_logic, Some(1_200));
    }

    #[test]
    fn the_menu_key_opens_and_locks_and_loading_closes_and_unlocks() {
        let mut r = Rig::new();
        r.press_toggle(0);
        assert!(r.d.menu_open() && r.gate.locked());
        assert_eq!(*r.display.shown.borrow(), 1);
        // a held key toggles once: closed, and it stays closed while held
        for t in [100, 116, 132] {
            r.step(t, true, false, [true, false, false, false, false]);
        }
        assert!(!r.d.menu_open() && !r.gate.locked());
        r.step(150, true, false, [false; 5]);
        r.press_toggle(170);
        assert!(r.d.menu_open());
        r.step(200, false, false, [false; 5]);
        assert!(!r.d.menu_open() && !r.gate.locked());
        assert!(*r.display.hides.borrow() >= 1);
    }

    #[test]
    fn keys_typed_into_another_window_do_nothing_and_the_menu_closes() {
        let mut r = Rig::new();
        r.focused = false;
        r.press_toggle(0);
        assert!(
            !r.d.menu_open(),
            "a key typed elsewhere does not open the menu"
        );
        r.focused = true;
        r.press_toggle(100);
        assert!(r.d.menu_open() && r.gate.locked());
        // the player switches away with the menu open: closed, input given back
        r.focused = false;
        r.step(200, true, false, [false, false, false, true, false]);
        assert!(!r.d.menu_open() && !r.gate.locked());
        assert!(*r.display.hides.borrow() >= 1);
        // a key still held when the game comes back to the front is not a fresh press
        r.step(216, true, false, [true, false, false, false, false]);
        r.focused = true;
        r.step(232, true, false, [true, false, false, false, false]);
        assert!(!r.d.menu_open());
        // the rules go on in the background
        assert!(r.d.last_logic.is_some());
    }

    #[test]
    fn a_display_that_stopped_working_keeps_the_menu_closed_and_the_input_free() {
        let mut r = Rig::new();
        r.press_toggle(0);
        assert!(r.d.menu_open() && r.gate.locked());
        // an input lock behind a picture nobody can see would trap the player
        r.display.broken = true;
        r.step(100, true, false, [false; 5]);
        assert!(!r.d.menu_open() && !r.gate.locked());
        r.press_toggle(200);
        assert!(!r.d.menu_open());
    }

    #[test]
    fn an_interrupted_viewing_is_ended_once_the_game_settled_and_after_a_reload() {
        let mut r = Rig::new();
        r.h.async_moves = true;
        r.h.interior = Some("sample_villa_room".into());
        r.d.controller.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [1.0, 2.0, 3.0],
        });
        r.step(0, true, false, [false; 5]);
        assert!(r.h.queued.is_none(), "not before the game settled");
        r.step(SETTLE_MS, true, false, [false; 5]);
        assert_eq!(r.h.queued, Some(FakeMove::Leave([1.0, 2.0, 3.0])));
        r.h.finish_move(true);
        r.step(SETTLE_MS + 300, true, false, [false; 5]);
        assert!(r.d.controller.state.viewing.is_none());
        // a reload: the start-up checks run again (nothing to do now)
        r.step(10_000, false, false, [false; 5]);
        r.step(10_000 + RELOAD_MS, false, false, [false; 5]);
        assert!(r.out.iter().any(|l| l.contains("loading")));
        assert!(!r.d.restored);
        r.step(20_000, true, false, [false; 5]);
        r.step(20_000 + SETTLE_MS, true, false, [false; 5]);
        assert!(r.d.restored);
    }

    #[test]
    fn startup_notices_are_shown_once_when_the_game_is_playable() {
        let mut r = Rig::new();
        let dir = std::env::temp_dir().join(format!("estates-driver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        std::fs::write(&path, "not a state file").unwrap();
        r.d.controller = controller(Some(path));
        r.step(0, false, false, [false; 5]);
        assert!(r.h.notes.is_empty(), "not while loading");
        r.step(16, true, false, [false; 5]);
        r.step(1_000, true, false, [false; 5]);
        assert_eq!(r.h.notes.len(), 1, "{:?}", r.h.notes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_guard_stops_after_a_panic_and_cleans_up_once() {
        let mut g = Guard::default();
        let mut out = Vec::new();
        // (steps run, clean-ups run)
        let mut n = (0, 0);
        assert!(g.run(&mut n, |n| n.0 += 1, |_| panic!("no"), &mut out));
        assert!(!g.run(&mut n, |_| panic!("the mod failed"), |n| n.1 += 1, &mut out));
        assert!(g.disabled());
        assert!(!g.run(&mut n, |n| n.0 += 1, |n| n.1 += 1, &mut out));
        assert_eq!(n, (1, 1), "never again, cleaned up once");
        assert_eq!(out.len(), 1);
        let mut g = Guard::default();
        g.run(&mut n, |_| panic!("a"), |_| panic!("b"), &mut out);
        assert!(out.last().unwrap().contains("clean-up"));
    }
}
