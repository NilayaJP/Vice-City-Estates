//! The menu as the player meets it: a key opens it, the overlay window shows it, the game's input
//! actions are locked while it is open, four keys move through it, and closing it (by the key or
//! by backing out of the top page) shows the game again and unlocks the input.
//!
//! This ties the pieces together without knowing the game: the menu model (`core::menu`), the
//! drawing (`menu_view`), the window (anything that is a [`Display`]) and the input lock
//! (`gate`). The key states come in as [`Inputs`] (already one press per key press), so the whole
//! flow is tested with fakes.

use crate::core::controller::{Controller, Host};
use crate::core::menu::{Key, Menu};
use crate::gate::{Gate, GateMem, Resolver, Status};
use crate::menu_view::{self, Assets, View};
use crate::overlay_window::{Frame, OverlayWindow};

/// Where a finished picture is shown.
pub trait Display {
    fn show(&self, frame: Frame);
    fn hide(&self);
    /// The game window's client size, (0, 0) when there is none.
    fn client_size(&self) -> (i32, i32);
    /// Whether pictures can still be shown (the window's thread is alive). A menu that cannot be
    /// seen must not lock the input.
    fn working(&self) -> bool {
        true
    }
    /// Lines the display wrote since the last call.
    fn take_log(&self) -> Vec<String> {
        Vec::new()
    }
}

impl Display for OverlayWindow {
    fn show(&self, frame: Frame) {
        OverlayWindow::show(self, frame)
    }
    fn working(&self) -> bool {
        OverlayWindow::working(self)
    }
    fn take_log(&self) -> Vec<String> {
        OverlayWindow::take_log(self)
    }
    fn hide(&self) {
        OverlayWindow::hide(self)
    }
    fn client_size(&self) -> (i32, i32) {
        OverlayWindow::client_size(self)
    }
}

/// One press per key press (not per frame the key is held).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    pub toggle: bool,
    pub up: bool,
    pub down: bool,
    pub select: bool,
    pub back: bool,
}

/// Windows virtual-key codes of the menu keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub toggle: i32,
    pub up: i32,
    pub down: i32,
    pub select: i32,
    pub back: i32,
}

impl Default for Keys {
    /// NumPad 0 opens and closes, 8 and 2 move, 5 selects, 4 goes back.
    fn default() -> Keys {
        Keys {
            toggle: 0x60,
            up: 0x68,
            down: 0x62,
            select: 0x65,
            back: 0x64,
        }
    }
}

/// The text of the hint line.
pub const HINT: &str = "NumPad 8 / 2 move   5 select   4 back   0 close";
/// Shown instead when the input lock could not be taken.
pub const HINT_UNLOCKED: &str = "Game input is NOT locked: the keys also act in the game";

/// Redraw at least this often (in steps) so changed numbers show up.
const REFRESH_STEPS: u32 = 120;

pub struct OverlayMenu {
    menu: Menu,
    open: bool,
    dirty: bool,
    since_draw: u32,
    last_size: (i32, i32),
    assets: Assets,
    complained: bool,
    /// The hint line shown while the input is locked (the default names the NumPad keys).
    hint: String,
}

impl OverlayMenu {
    pub fn new(assets: Assets) -> OverlayMenu {
        OverlayMenu {
            menu: Menu::default(),
            open: false,
            dirty: false,
            since_draw: 0,
            last_size: (0, 0),
            assets,
            complained: false,
            hint: HINT.to_string(),
        }
    }

    /// The hint line for other keys than the default ones.
    pub fn with_hint(mut self, hint: String) -> OverlayMenu {
        self.hint = hint;
        self
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Closes the menu from outside (the game is loading); the next step hides it and unlocks.
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.dirty = true;
        }
    }

    /// One step per frame on the game thread. Draws nothing unless something changed.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        input: Inputs,
        c: &mut Controller,
        host: &mut dyn Host,
        gate: &mut Gate,
        mem: &mut dyn GateMem,
        res: &dyn Resolver,
        display: &dyn Display,
        out: &mut Vec<String>,
    ) {
        let was_open = self.open;
        if input.toggle {
            self.open = !self.open;
            if self.open {
                self.menu = Menu::default();
            }
            self.dirty = true;
        }
        if self.open {
            for (pressed, key) in [
                (input.up, Key::Up),
                (input.down, Key::Down),
                (input.select, Key::Select),
                (input.back, Key::Back),
            ] {
                if pressed {
                    if self.menu.press(key, c, host) {
                        self.open = false;
                    }
                    self.dirty = true;
                    if !self.open {
                        break;
                    }
                }
            }
        }

        let status = gate.step(mem, res, self.open, out);

        if !self.open {
            if was_open || self.dirty {
                display.hide();
            }
            self.dirty = false;
            return;
        }
        self.since_draw += 1;
        let size = display.client_size();
        if size != self.last_size || self.since_draw >= REFRESH_STEPS {
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        self.last_size = size;
        self.since_draw = 0;
        self.dirty = false;
        let screen = self.menu.screen(c, host);
        let hero = menu_view::hero_for(self.menu.page(), &c.catalog);
        let view = View {
            screen: &screen,
            hero,
            hint: if status == Status::Locked {
                &self.hint
            } else {
                HINT_UNLOCKED
            },
        };
        match menu_view::render(&view, size, &mut self.assets) {
            Some(frame) => {
                self.complained = false;
                display.show(frame);
            }
            None => {
                if !self.complained {
                    out.push(format!(
                        "MENU not drawn: no font or the game window is too small ({}x{})",
                        size.0, size.1
                    ));
                    self.complained = true;
                }
            }
        }
    }
}

/// Reads the menu keys from the keyboard and turns them into one press per key press.
pub struct KeyReader {
    keys: Keys,
    down: [bool; 5],
}

impl KeyReader {
    pub fn new(keys: Keys) -> KeyReader {
        KeyReader {
            keys,
            down: [false; 5],
        }
    }

    /// Given whether each of the keys is down now, in the order toggle, up, down, select, back.
    pub fn edges(&mut self, now: [bool; 5]) -> Inputs {
        let mut fresh = [false; 5];
        for i in 0..5 {
            fresh[i] = now[i] && !self.down[i];
        }
        self.down = now;
        Inputs {
            toggle: fresh[0],
            up: fresh[1],
            down: fresh[2],
            select: fresh[3],
            back: fresh[4],
        }
    }

    /// Reads the real keyboard.
    pub fn read(&mut self) -> Inputs {
        let k = self.keys;
        let down = |vk: i32| crate::win::key_down(vk);
        self.edges([
            down(k.toggle),
            down(k.up),
            down(k.down),
            down(k.select),
            down(k.back),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::controller::tests::{controller, FakeHost};
    use crate::gate::tests::{flag, layout, resolver, world};
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeDisplay {
        shown: RefCell<Vec<Frame>>,
        hides: RefCell<usize>,
        size: RefCell<(i32, i32)>,
    }

    impl Display for FakeDisplay {
        fn show(&self, frame: Frame) {
            self.shown.borrow_mut().push(frame);
        }
        fn hide(&self) {
            *self.hides.borrow_mut() += 1;
        }
        fn client_size(&self) -> (i32, i32) {
            *self.size.borrow()
        }
    }

    struct Rig {
        menu: OverlayMenu,
        c: Controller,
        host: FakeHost,
        gate: Gate,
        mem: crate::gate::tests::Fake,
        display: FakeDisplay,
        out: Vec<String>,
    }

    impl Rig {
        fn new() -> Rig {
            let display = FakeDisplay::default();
            *display.size.borrow_mut() = (1920, 1080);
            Rig {
                menu: OverlayMenu::new(Assets::new(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets"),
                )),
                c: controller(None),
                host: FakeHost::new(),
                gate: Gate::new(layout(2)),
                mem: world(&[0x03, 0x02]),
                display,
                out: Vec::new(),
            }
        }

        fn step(&mut self, input: Inputs) {
            self.menu.step(
                input,
                &mut self.c,
                &mut self.host,
                &mut self.gate,
                &mut self.mem,
                &resolver,
                &self.display,
                &mut self.out,
            );
        }

        fn toggle(&mut self) {
            self.step(Inputs {
                toggle: true,
                ..Inputs::default()
            });
        }
    }

    #[test]
    fn opening_shows_the_menu_and_locks_the_input_and_closing_undoes_both() {
        let mut r = Rig::new();
        r.step(Inputs::default());
        assert!(
            r.display.shown.borrow().is_empty() && !r.gate.locked(),
            "closed menu does nothing"
        );

        r.toggle();
        assert!(r.menu.is_open() && r.gate.locked());
        assert_eq!(r.display.shown.borrow().len(), 1);
        assert_eq!(
            r.mem.byte(flag(0)),
            0x01,
            "the game's action is switched off"
        );

        r.toggle();
        assert!(!r.menu.is_open() && !r.gate.locked());
        assert_eq!(*r.display.hides.borrow(), 1);
        assert_eq!(r.mem.byte(flag(0)), 0x03, "and on again");
        assert_eq!(
            r.mem.byte(flag(1)),
            0x02,
            "an action that was off stays off"
        );
    }

    #[test]
    fn keys_move_the_selection_and_redraw() {
        let mut r = Rig::new();
        r.toggle();
        let before = r.display.shown.borrow().last().unwrap().clone();
        r.step(Inputs {
            down: true,
            ..Inputs::default()
        });
        let after = r.display.shown.borrow().last().unwrap().clone();
        assert_eq!(r.display.shown.borrow().len(), 2);
        assert_ne!(before, after, "the highlight moved");
        r.step(Inputs::default());
        assert_eq!(r.display.shown.borrow().len(), 2, "no key, no redraw");
    }

    #[test]
    fn backing_out_of_the_top_page_closes_the_menu_and_unlocks() {
        let mut r = Rig::new();
        r.toggle();
        r.step(Inputs {
            back: true,
            ..Inputs::default()
        });
        assert!(!r.menu.is_open() && !r.gate.locked());
        assert_eq!(r.mem.byte(flag(0)), 0x03);
    }

    #[test]
    fn selecting_a_line_opens_its_page() {
        let mut r = Rig::new();
        r.toggle();
        r.step(Inputs {
            select: true,
            ..Inputs::default()
        });
        assert_eq!(r.display.shown.borrow().len(), 2);
        assert!(r.menu.is_open());
        assert!(!r.menu.menu.is_at_top());
    }

    #[test]
    fn a_resized_game_window_redraws_at_the_new_size() {
        let mut r = Rig::new();
        r.toggle();
        let first = r.display.shown.borrow().last().unwrap().clone();
        *r.display.size.borrow_mut() = (3840, 2160);
        r.step(Inputs::default());
        let second = r.display.shown.borrow().last().unwrap().clone();
        assert!(second.w > first.w);
    }

    #[test]
    fn the_menu_redraws_now_and_then_to_show_changed_numbers() {
        let mut r = Rig::new();
        r.toggle();
        for _ in 0..REFRESH_STEPS {
            r.step(Inputs::default());
        }
        assert_eq!(r.display.shown.borrow().len(), 2);
    }

    #[test]
    fn without_a_lock_the_menu_still_opens_but_warns() {
        let mut r = Rig::new();
        r.mem = crate::gate::tests::Fake::default(); // no control object
        r.toggle();
        assert!(r.menu.is_open() && !r.gate.locked());
        assert!(
            r.out.iter().any(|l| l.contains("not locked")),
            "{:?}",
            r.out
        );
        let frame = r.display.shown.borrow().last().unwrap().clone();
        assert!(frame.w > 0);
        // the warning replaces the key hints: the frames differ from a locked one
        let mut locked = Rig::new();
        locked.toggle();
        assert_ne!(frame, locked.display.shown.borrow().last().unwrap().clone());
    }

    #[test]
    fn a_window_that_is_too_small_is_reported_once() {
        let mut r = Rig::new();
        *r.display.size.borrow_mut() = (0, 0);
        r.toggle();
        r.step(Inputs {
            down: true,
            ..Inputs::default()
        });
        assert_eq!(
            r.out
                .iter()
                .filter(|l| l.contains("MENU not drawn"))
                .count(),
            1
        );
        assert!(r.display.shown.borrow().is_empty());
        assert!(r.gate.locked(), "the lock does not depend on the drawing");
    }

    #[test]
    fn a_key_counts_once_per_press() {
        let mut k = KeyReader::new(Keys::default());
        assert_eq!(k.edges([false; 5]), Inputs::default());
        let first = k.edges([true, false, false, false, false]);
        assert!(first.toggle);
        assert!(!k.edges([true, false, false, false, false]).toggle, "held");
        assert_eq!(k.edges([false; 5]), Inputs::default());
        assert!(
            k.edges([true, false, false, false, false]).toggle,
            "pressed again"
        );
        let two = k.edges([false, true, true, false, false]);
        assert!(two.up && two.down && !two.toggle);
    }
}
