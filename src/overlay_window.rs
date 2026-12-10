//! The window the menu is shown in: a transparent, click-through window that lies over the game
//! window while the menu is open and is hidden otherwise.
//!
//! It does not touch the game's graphics, so it works with every larp setup. The window never
//! takes the focus (`WS_EX_NOACTIVATE`) and lets the mouse through (`WS_EX_TRANSPARENT`); the
//! game keeps running as usual. A small thread of its own owns the window and its messages, so
//! the game's frame thread only hands over a finished picture ([`Frame`]) and never waits.
//!
//! The thread follows the game window every 50 ms: the picture is centred on the game's client
//! area, and the overlay is hidden while the game window is minimised, not in the foreground, or
//! missing. Where the game window is comes from a [`Desktop`], so the placement rules and the
//! window life cycle are tested with a fake one.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// A finished picture: premultiplied `0xAARRGGBB` pixels, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Frame {
    pub fn new(w: i32, h: i32, px: Vec<u32>) -> Option<Frame> {
        (w > 0 && h > 0 && px.len() == w as usize * h as usize).then_some(Frame { w, h, px })
    }
}

/// Where the game window is and what it is doing, in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameView {
    /// The client area (without borders and title bar).
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// A window of the game's process has the keyboard focus.
    pub foreground: bool,
    pub minimized: bool,
}

pub trait Desktop: Send {
    fn game(&mut self) -> Option<GameView>;
}

/// Where the top left of a picture of `frame` size goes, or `None` when the overlay must be
/// hidden. The picture is centred on the client area; if it is larger it starts at the corner.
pub fn place(frame: (i32, i32), view: Option<GameView>) -> Option<(i32, i32)> {
    let v = view?;
    if v.minimized || !v.foreground || v.w <= 0 || v.h <= 0 {
        return None;
    }
    Some((
        v.x + ((v.w - frame.0) / 2).max(0),
        v.y + ((v.h - frame.1) / 2).max(0),
    ))
}

// --- Windows ---------------------------------------------------------------------------------

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct SizeRec {
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct RectRec {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct BlendFunction {
    op: u8,
    flags: u8,
    alpha: u8,
    format: u8,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
}

#[repr(C)]
struct WndClassEx {
    size: u32,
    style: u32,
    wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: *mut c_void,
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels: i32,
    y_pels: i32,
    clr_used: u32,
    clr_important: u32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(class: *const WndClassEx) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn SetTimer(hwnd: *mut c_void, id: usize, ms: u32, f: *const c_void) -> usize;
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        after: isize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        flags: u32,
    ) -> i32;
    fn UpdateLayeredWindow(
        hwnd: *mut c_void,
        dst_dc: *mut c_void,
        dst_pos: *const Point,
        size: *const SizeRec,
        src_dc: *mut c_void,
        src_pos: *const Point,
        key: u32,
        blend: *const BlendFunction,
        flags: u32,
    ) -> i32;
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn IsIconic(hwnd: *mut c_void) -> i32;
    fn GetClientRect(hwnd: *mut c_void, rect: *mut RectRec) -> i32;
    fn ClientToScreen(hwnd: *mut c_void, p: *mut Point) -> i32;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
    fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
    fn EnumWindows(f: unsafe extern "system" fn(*mut c_void, isize) -> i32, param: isize) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfoHeader,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetCurrentProcessId() -> u32;
}

const WS_EX_TOPMOST: u32 = 0x8;
const WS_EX_TRANSPARENT: u32 = 0x20;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const WS_EX_LAYERED: u32 = 0x8_0000;
const WS_EX_NOACTIVATE: u32 = 0x800_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_DESTROY: u32 = 0x2;
const WM_NCHITTEST: u32 = 0x84;
const WM_TIMER: u32 = 0x113;
const WM_APP: u32 = 0x8000;
const HTTRANSPARENT: isize = -1;
const SW_HIDE: i32 = 0;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_SHOWWINDOW: u32 = 0x40;
const HWND_TOPMOST: isize = -1;
const ULW_ALPHA: u32 = 0x2;
const GW_OWNER: u32 = 4;
const TIMER_MS: u32 = 50;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The class name of the overlay window (also how the game-window search skips it).
const CLASS: &str = "EstatesOverlayWindow";

/// The picture in a memory bitmap, ready for `UpdateLayeredWindow`.
struct Bitmap {
    dc: *mut c_void,
    bmp: *mut c_void,
    old: *mut c_void,
    w: i32,
    h: i32,
    bits: *mut u32,
}

impl Bitmap {
    fn new(w: i32, h: i32) -> Option<Bitmap> {
        let header = BitmapInfoHeader {
            size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            width: w,
            height: -h,
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_pels: 0,
            y_pels: 0,
            clr_used: 0,
            clr_important: 0,
        };
        // SAFETY: plain GDI object creation; every handle is checked and released in `Drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &header, 0, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            Some(Bitmap {
                dc,
                bmp,
                old,
                w,
                h,
                bits: bits as *mut u32,
            })
        }
    }

    fn set(&mut self, frame: &Frame) {
        // SAFETY: the section holds w x h pixels and the frame has exactly that many.
        unsafe {
            std::ptr::copy_nonoverlapping(frame.px.as_ptr(), self.bits, (self.w * self.h) as usize);
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: created in `new`, released once.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// The real desktop: the game window is the biggest visible top-level window of this process.
pub struct RealDesktop;

struct Found {
    pid: u32,
    best: Option<(i64, GameView)>,
}

unsafe extern "system" fn collect(hwnd: *mut c_void, param: isize) -> i32 {
    // SAFETY: `param` is the `Found` that `game` passed to `EnumWindows` and outlives the call.
    let found = unsafe { &mut *(param as *mut Found) };
    let mut pid = 0u32;
    // SAFETY: plain window queries on a handle the system just gave us.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != found.pid || IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
        if String::from_utf16_lossy(&name[..n]) == CLASS {
            return 1;
        }
        let mut r = RectRec {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut origin = Point { x: 0, y: 0 };
        if GetClientRect(hwnd, &mut r) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return 1;
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let area = w as i64 * h as i64;
        if w > 0 && h > 0 && found.best.as_ref().map_or(true, |(a, _)| area > *a) {
            found.best = Some((
                area,
                GameView {
                    x: origin.x,
                    y: origin.y,
                    w,
                    h,
                    foreground: crate::win::own_window_in_front(),
                    minimized: IsIconic(hwnd) != 0,
                },
            ));
        }
    }
    1
}

impl Desktop for RealDesktop {
    fn game(&mut self) -> Option<GameView> {
        // SAFETY: the callback only runs during the call and gets a pointer to this local.
        let mut found = Found {
            pid: unsafe { GetCurrentProcessId() },
            best: None,
        };
        unsafe { EnumWindows(collect, &mut found as *mut Found as isize) };
        found.best.map(|(_, v)| v)
    }
}

/// What the owner of the overlay and its thread share.
struct Shared {
    /// The newest wish: `Some(frame)` shows it, `None` hides. Taken by the thread.
    wish: Mutex<Option<Option<Arc<Frame>>>>,
    hwnd: AtomicIsize,
    visible: AtomicBool,
    quit: AtomicBool,
    /// Client size of the game window as seen last (width << 32 | height), for the renderer.
    client: AtomicI64,
    log: Mutex<Vec<String>>,
}

impl Shared {
    fn say(&self, text: String) {
        if let Ok(mut log) = self.log.lock() {
            log.push(text);
        }
    }
}

struct State {
    shared: Arc<Shared>,
    desktop: Box<dyn Desktop>,
    /// The frame to show (if any) and whether the window shows it now.
    frame: Option<Arc<Frame>>,
    shown_frame: Option<Arc<Frame>>,
    shown_at: Option<(i32, i32)>,
    bitmap: Option<Bitmap>,
    complained: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl State {
    fn hwnd(&self) -> *mut c_void {
        self.shared.hwnd.load(Ordering::Relaxed) as *mut c_void
    }

    fn tick(&mut self) {
        if let Ok(mut wish) = self.shared.wish.lock() {
            if let Some(w) = wish.take() {
                self.frame = w;
            }
        }
        let view = self.desktop.game();
        let size = view.map_or(0, |v| (v.w as i64) << 32 | v.h as i64);
        self.shared.client.store(size, Ordering::Relaxed);
        let target = self
            .frame
            .as_ref()
            .and_then(|f| place((f.w, f.h), view).map(|p| (f.clone(), p)));
        match target {
            None => {
                if self.shown_at.take().is_some() {
                    // SAFETY: our own window handle.
                    unsafe { ShowWindow(self.hwnd(), SW_HIDE) };
                    self.shared.visible.store(false, Ordering::Relaxed);
                    self.shown_frame = None;
                }
            }
            Some((frame, at)) => {
                let same = self.shown_at == Some(at)
                    && self
                        .shown_frame
                        .as_ref()
                        .is_some_and(|s| Arc::ptr_eq(s, &frame));
                if !same {
                    self.show(frame, at);
                }
            }
        }
    }

    fn show(&mut self, frame: Arc<Frame>, at: (i32, i32)) {
        let hwnd = self.hwnd();
        if self.bitmap.as_ref().map(|b| (b.w, b.h)) != Some((frame.w, frame.h)) {
            self.bitmap = Bitmap::new(frame.w, frame.h);
        }
        let Some(bitmap) = self.bitmap.as_mut() else {
            if !self.complained {
                self.shared
                    .say("overlay: cannot create the picture buffer".into());
                self.complained = true;
            }
            return;
        };
        if self
            .shown_frame
            .as_ref()
            .map_or(true, |s| !Arc::ptr_eq(s, &frame))
        {
            bitmap.set(&frame);
        }
        let pos = Point { x: at.0, y: at.1 };
        let size = SizeRec {
            cx: frame.w,
            cy: frame.h,
        };
        let origin = Point { x: 0, y: 0 };
        let blend = BlendFunction {
            op: 0,
            flags: 0,
            alpha: 255,
            format: 1,
        };
        // SAFETY: our own window and bitmap; all pointers are to locals alive for the call.
        let ok = unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let ok = UpdateLayeredWindow(
                hwnd, screen, &pos, &size, bitmap.dc, &origin, 0, &blend, ULW_ALPHA,
            );
            ReleaseDC(std::ptr::null_mut(), screen);
            if ok != 0 && !self.shared.visible.load(Ordering::Relaxed) {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            ok
        };
        if ok == 0 {
            if !self.complained {
                self.shared
                    .say("overlay: UpdateLayeredWindow failed".into());
                self.complained = true;
            }
            return;
        }
        self.complained = false;
        self.shared.visible.store(true, Ordering::Relaxed);
        self.shown_at = Some(at);
        self.shown_frame = Some(frame);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT,
        WM_TIMER | WM_APP => {
            STATE.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    if state.shared.quit.load(Ordering::Relaxed) {
                        // SAFETY: our own window.
                        unsafe { DestroyWindow(hwnd) };
                    } else {
                        state.tick();
                    }
                }
            });
            0
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: the default handling of a message we did not take.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The overlay window with its thread. Dropping it closes the window.
pub struct OverlayWindow {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl OverlayWindow {
    /// Starts the window thread; `None` if the window could not be created.
    pub fn start(desktop: Box<dyn Desktop>) -> Option<OverlayWindow> {
        let shared = Arc::new(Shared {
            wish: Mutex::new(None),
            hwnd: AtomicIsize::new(0),
            visible: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            client: AtomicI64::new(0),
            log: Mutex::new(Vec::new()),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let inner = shared.clone();
        let thread = std::thread::Builder::new()
            .name("estates-overlay".into())
            .spawn(move || {
                let said = inner.clone();
                let run =
                    std::panic::AssertUnwindSafe(move || run_window(inner, desktop, ready_tx));
                if std::panic::catch_unwind(run).is_err() {
                    // nothing restarts it: the menu stays closed from now on (see `working`)
                    said.say(
                        "overlay: the window thread stopped after an error, the menu stays closed"
                            .into(),
                    );
                }
            })
            .ok()?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(true) => Some(OverlayWindow {
                shared,
                thread: Some(thread),
            }),
            _ => {
                shared.quit.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    fn wake(&self) {
        let hwnd = self.shared.hwnd.load(Ordering::Relaxed) as *mut c_void;
        // SAFETY: posting to our own window handle; a stale handle only makes the call fail.
        unsafe { PostMessageW(hwnd, WM_APP, 0, 0) };
    }

    /// Shows this picture (replacing the one shown) as long as the game window allows.
    pub fn show(&self, frame: Frame) {
        if let Ok(mut wish) = self.shared.wish.lock() {
            *wish = Some(Some(Arc::new(frame)));
        }
        self.wake();
    }

    pub fn hide(&self) {
        if let Ok(mut wish) = self.shared.wish.lock() {
            *wish = Some(None);
        }
        self.wake();
    }

    /// Whether the window is on screen right now.
    pub fn visible(&self) -> bool {
        self.shared.visible.load(Ordering::Relaxed)
    }

    /// The game window's client size as seen last (0, 0 when there is none): the size a picture
    /// should be rendered for.
    pub fn client_size(&self) -> (i32, i32) {
        let v = self.shared.client.load(Ordering::Relaxed);
        ((v >> 32) as i32, v as i32)
    }

    /// Whether the window's thread still runs (it ends only on an error or on drop).
    pub fn working(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn take_log(&self) -> Vec<String> {
        self.shared
            .log
            .lock()
            .map(|mut l| std::mem::take(&mut *l))
            .unwrap_or_default()
    }

    #[cfg(test)]
    fn window_visible(&self) -> bool {
        // SAFETY: our own window handle.
        unsafe { IsWindowVisible(self.shared.hwnd.load(Ordering::Relaxed) as *mut c_void) != 0 }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run_window(
    shared: Arc<Shared>,
    desktop: Box<dyn Desktop>,
    ready: std::sync::mpsc::Sender<bool>,
) {
    let class = wide_z(CLASS);
    // SAFETY: standard window-class registration and window creation on this thread; the window
    // procedure and class name outlive the window.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WndClassEx {
            size: std::mem::size_of::<WndClassEx>() as u32,
            style: 0,
            wnd_proc: window_proc,
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: std::ptr::null_mut(),
            cursor: std::ptr::null_mut(),
            background: std::ptr::null_mut(),
            menu_name: std::ptr::null(),
            class_name: class.as_ptr(),
            icon_small: std::ptr::null_mut(),
        };
        // A second start in the same process finds the class registered already: fine.
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            shared.say("overlay: the window could not be created".into());
            let _ = ready.send(false);
            return;
        }
        shared.hwnd.store(hwnd as isize, Ordering::Relaxed);
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                shared: shared.clone(),
                desktop,
                frame: None,
                shown_frame: None,
                shown_at: None,
                bitmap: None,
                complained: false,
            })
        });
        SetTimer(hwnd, 1, TIMER_MS, std::ptr::null());
        let _ = ready.send(true);
        let mut msg = Msg {
            hwnd: std::ptr::null_mut(),
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            pt: Point { x: 0, y: 0 },
        };
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE.with(|s| *s.borrow_mut() = None);
        // The class stays registered: a second window thread (or a test) may need it, and the
        // process ends with the game anyway.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(foreground: bool, minimized: bool) -> Option<GameView> {
        Some(GameView {
            x: 100,
            y: 50,
            w: 1920,
            h: 1080,
            foreground,
            minimized,
        })
    }

    #[test]
    fn the_picture_is_centred_on_the_game_client_area() {
        assert_eq!(
            place((800, 600), view(true, false)),
            Some((100 + 560, 50 + 240))
        );
        assert_eq!(place((1920, 1080), view(true, false)), Some((100, 50)));
    }

    #[test]
    fn a_picture_larger_than_the_game_starts_at_its_corner() {
        assert_eq!(place((3000, 2000), view(true, false)), Some((100, 50)));
    }

    #[test]
    fn it_is_hidden_without_a_game_window_in_the_background_or_minimised() {
        assert_eq!(place((10, 10), None), None);
        assert_eq!(place((10, 10), view(false, false)), None);
        assert_eq!(place((10, 10), view(true, true)), None);
        let empty = Some(GameView {
            w: 0,
            ..view(true, false).unwrap()
        });
        assert_eq!(place((10, 10), empty), None);
    }

    #[test]
    fn a_frame_needs_matching_pixel_data() {
        assert!(Frame::new(2, 2, vec![0; 4]).is_some());
        assert!(Frame::new(2, 2, vec![0; 3]).is_none());
        assert!(Frame::new(0, 2, vec![]).is_none());
    }

    struct Fake(Arc<Mutex<Option<GameView>>>);

    impl Desktop for Fake {
        fn game(&mut self) -> Option<GameView> {
            *self.0.lock().unwrap()
        }
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..100 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for: {what}");
    }

    #[test]
    fn the_window_appears_over_the_game_follows_it_and_hides() {
        // A fake game window far off screen, so nothing flashes on the real desktop.
        let at = GameView {
            x: -20000,
            y: -20000,
            w: 800,
            h: 600,
            foreground: true,
            minimized: false,
        };
        let game = Arc::new(Mutex::new(Some(at)));
        let overlay = OverlayWindow::start(Box::new(Fake(game.clone()))).expect("window starts");
        assert!(
            !overlay.visible() && !overlay.window_visible(),
            "hidden until a picture comes"
        );
        wait_for("the client size is known", || {
            overlay.client_size() == (800, 600)
        });

        overlay.show(Frame::new(100, 50, vec![0x80_40_40_40; 5000]).unwrap());
        wait_for("the window shows", || {
            overlay.visible() && overlay.window_visible()
        });

        *game.lock().unwrap() = Some(GameView {
            foreground: false,
            ..at
        });
        wait_for("it hides when the game loses the focus", || {
            !overlay.visible() && !overlay.window_visible()
        });
        *game.lock().unwrap() = Some(at);
        wait_for("it returns with the focus", || overlay.visible());

        overlay.hide();
        wait_for("it hides on request", || !overlay.visible());
        assert!(overlay.take_log().is_empty(), "no complaints");
        drop(overlay);
    }

    #[test]
    fn without_a_game_window_nothing_is_shown() {
        let game = Arc::new(Mutex::new(None));
        let overlay = OverlayWindow::start(Box::new(Fake(game))).expect("window starts");
        overlay.show(Frame::new(10, 10, vec![0xFF_00_00_00; 100]).unwrap());
        std::thread::sleep(Duration::from_millis(300));
        assert!(!overlay.visible() && !overlay.window_visible());
        assert_eq!(overlay.client_size(), (0, 0));
    }
}
