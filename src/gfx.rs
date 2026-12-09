//! Text and picture loading through the Windows system libraries (GDI and GDI+), no other
//! dependency: system fonts for text (any language the font covers) and PNG decoding with alpha.
//!
//! Text is drawn white on black into a memory bitmap with grey-scale smoothing; the brightness
//! becomes the coverage mask that [`crate::canvas::Canvas::blend_mask`] paints in the wanted
//! colour. The word wrapping and the shortening with an ellipsis work on any [`Measure`], so they
//! are tested without a font.

use crate::canvas::Image;
use std::ffi::c_void;
use std::sync::OnceLock;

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

#[repr(C)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct GdiplusStartupInput {
    version: u32,
    debug_callback: *const c_void,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

#[repr(C)]
struct GpRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[repr(C)]
struct BitmapData {
    width: u32,
    height: u32,
    stride: i32,
    pixel_format: i32,
    scan0: *mut c_void,
    reserved: usize,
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
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        char_set: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, len: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, len: i32, size: *mut Size) -> i32;
    fn GdiFlush() -> i32;
}

#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(
        token: *mut usize,
        input: *const GdiplusStartupInput,
        output: *mut c_void,
    ) -> i32;
    fn GdipCreateBitmapFromFile(file: *const u16, bitmap: *mut *mut c_void) -> i32;
    fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> i32;
    fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> i32;
    fn GdipBitmapLockBits(
        bitmap: *mut c_void,
        rect: *const GpRect,
        flags: u32,
        format: i32,
        data: *mut BitmapData,
    ) -> i32;
    fn GdipBitmapUnlockBits(bitmap: *mut c_void, data: *mut BitmapData) -> i32;
    fn GdipDisposeImage(image: *mut c_void) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Largest picture the loader accepts (width or height), a guard against broken files.
const MAX_SIDE: u32 = 8192;

fn gdiplus_ready() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        let input = GdiplusStartupInput {
            version: 1,
            debug_callback: std::ptr::null(),
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        let mut token = 0usize;
        // SAFETY: valid pointers to a local input record and token; no output record is asked for.
        unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) == 0 }
    })
}

/// Loads a PNG (or any picture GDI+ reads) as premultiplied pixels.
pub fn load_image(path: &std::path::Path) -> Option<Image> {
    if !gdiplus_ready() {
        return None;
    }
    let file = wide_z(&path.to_string_lossy());
    let mut bitmap: *mut c_void = std::ptr::null_mut();
    // SAFETY: `file` is NUL-terminated; `bitmap` receives an object we dispose below.
    if unsafe { GdipCreateBitmapFromFile(file.as_ptr(), &mut bitmap) } != 0 || bitmap.is_null() {
        return None;
    }
    let result = (|| {
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: `bitmap` is a live GDI+ bitmap; the out pointers are valid.
        unsafe {
            if GdipGetImageWidth(bitmap, &mut w) != 0 || GdipGetImageHeight(bitmap, &mut h) != 0 {
                return None;
            }
        }
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let rect = GpRect {
            x: 0,
            y: 0,
            w: w as i32,
            h: h as i32,
        };
        let mut data = BitmapData {
            width: 0,
            height: 0,
            stride: 0,
            pixel_format: 0,
            scan0: std::ptr::null_mut(),
            reserved: 0,
        };
        const READ_ONLY: u32 = 1;
        const PARGB32: i32 = 0x000E_200B;
        // SAFETY: the rectangle lies inside the bitmap; the lock is released below.
        if unsafe { GdipBitmapLockBits(bitmap, &rect, READ_ONLY, PARGB32, &mut data) } != 0 {
            return None;
        }
        let mut px = Vec::with_capacity((w * h) as usize);
        if !data.scan0.is_null() && data.stride != 0 {
            for y in 0..h as isize {
                // SAFETY: GDI+ gives `h` rows of `w` 32-bit pixels, `stride` bytes apart.
                let row = unsafe {
                    std::slice::from_raw_parts(
                        (data.scan0 as *const u8).offset(y * data.stride as isize) as *const u32,
                        w as usize,
                    )
                };
                px.extend_from_slice(row);
            }
        }
        // SAFETY: undoes the lock above.
        unsafe { GdipBitmapUnlockBits(bitmap, &mut data) };
        Image::new(w as usize, h as usize, px)
    })();
    // SAFETY: the bitmap was created above and is not used afterwards.
    unsafe { GdipDisposeImage(bitmap) };
    result
}

/// Anything that can tell how wide a text is.
pub trait Measure {
    fn width(&mut self, text: &str) -> i32;
}

/// Cuts `text` so that it fits `max_w`, ending with "…" when something was removed.
pub fn shorten(m: &mut dyn Measure, text: &str, max_w: i32) -> String {
    if m.width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if m.width(&candidate) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
}

/// Breaks `text` into lines no wider than `max_w` at spaces (a single word wider than a line is
/// cut by [`shorten`]). Explicit newlines start a new line. At most `max_lines` are returned; the
/// last one ends with "…" if text was left over.
pub fn wrap(m: &mut dyn Measure, text: &str, max_w: i32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let trial = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if m.width(&trial) <= max_w {
                line = trial;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line = shorten(m, word, max_w);
        }
        lines.push(line);
    }
    if lines.len() > max_lines.max(1) {
        lines.truncate(max_lines.max(1));
        if let Some(last) = lines.last_mut() {
            *last = shorten(m, &(last.clone() + "…"), max_w);
        }
    }
    lines
}

/// Coverage mask of one rendered text.
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// A system font at a pixel height.
pub struct Font {
    dc: *mut c_void,
    font: *mut c_void,
    old_font: *mut c_void,
}

// SAFETY: the handles are only used by the thread that owns the `Font` (it is moved, not shared).
unsafe impl Send for Font {}

impl Font {
    /// `face` is a font family name (for example "Segoe UI"); Windows substitutes if it is missing.
    pub fn new(face: &str, pixel_height: i32, bold: bool) -> Option<Font> {
        let face = wide_z(face);
        // SAFETY: plain GDI object creation; the results are checked and freed in `Drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            const ANTIALIASED_QUALITY: u32 = 4;
            const DEFAULT_CHARSET: u32 = 1;
            let font = CreateFontW(
                -pixel_height,
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                ANTIALIASED_QUALITY,
                0,
                face.as_ptr(),
            );
            if font.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old_font = SelectObject(dc, font);
            Some(Font { dc, font, old_font })
        }
    }

    /// The text drawn as a coverage mask; empty text gives `None`.
    pub fn render(&mut self, text: &str) -> Option<Mask> {
        let units = wide(text);
        if units.is_empty() {
            return None;
        }
        let (w, h) = self.extent(&units);
        if w <= 0 || h <= 0 || w > 4096 || h > 1024 {
            return None;
        }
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
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: a 32-bit top-down DIB section of w x h pixels; the bitmap is selected into the
        // DC only for the drawing and deleted afterwards.
        unsafe {
            let bitmap = CreateDIBSection(self.dc, &header, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                return None;
            }
            let old = SelectObject(self.dc, bitmap);
            SetBkMode(self.dc, 1); // TRANSPARENT
            SetTextColor(self.dc, 0x00FF_FFFF);
            TextOutW(self.dc, 0, 0, units.as_ptr(), units.len() as i32);
            GdiFlush();
            let pixels = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
            let data = pixels.iter().map(|p| ((p >> 8) & 0xFF) as u8).collect();
            SelectObject(self.dc, old);
            DeleteObject(bitmap);
            Some(Mask {
                w: w as usize,
                h: h as usize,
                data,
            })
        }
    }

    fn extent(&mut self, units: &[u16]) -> (i32, i32) {
        let mut size = Size { cx: 0, cy: 0 };
        // SAFETY: `units` is a valid UTF-16 slice; `size` is a valid out pointer.
        unsafe { GetTextExtentPoint32W(self.dc, units.as_ptr(), units.len() as i32, &mut size) };
        (size.cx, size.cy)
    }

    /// Height of one line of text.
    pub fn line_height(&mut self) -> i32 {
        self.extent(&wide("Ag")).1
    }
}

impl Measure for Font {
    fn width(&mut self, text: &str) -> i32 {
        self.extent(&wide(text)).0
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: the handles were created in `new` and are released once.
        unsafe {
            SelectObject(self.dc, self.old_font);
            DeleteObject(self.font);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 wide.
    struct Fixed;
    impl Measure for Fixed {
        fn width(&mut self, text: &str) -> i32 {
            text.chars().count() as i32 * 10
        }
    }

    #[test]
    fn text_that_fits_is_left_alone_and_long_text_ends_with_an_ellipsis() {
        assert_eq!(shorten(&mut Fixed, "Villa", 100), "Villa");
        let s = shorten(&mut Fixed, "Penthouse with a pool", 100);
        assert_eq!(s, "Penthouse…");
        assert!(Fixed.width(&s) <= 100);
        assert_eq!(shorten(&mut Fixed, "abc", 0), "…");
    }

    #[test]
    fn words_wrap_at_spaces() {
        let lines = wrap(&mut Fixed, "one two three four", 100, 10);
        assert_eq!(lines, vec!["one two", "three four"]);
        let lines = wrap(&mut Fixed, "first\nsecond line", 200, 10);
        assert_eq!(lines, vec!["first", "second line"]);
    }

    #[test]
    fn a_word_wider_than_the_line_is_cut() {
        let lines = wrap(&mut Fixed, "Supercalifragilistic is", 80, 10);
        assert!(lines[0].ends_with('…'));
        assert!(Fixed.width(&lines[0]) <= 80);
        assert_eq!(lines[1], "is");
    }

    #[test]
    fn too_many_lines_end_with_an_ellipsis() {
        let lines = wrap(&mut Fixed, "aa bb cc dd ee ff", 30, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'), "{lines:?}");
        assert!(lines.iter().all(|l| Fixed.width(l) <= 30));
    }

    #[test]
    fn empty_text_gives_no_lines_with_content() {
        assert_eq!(wrap(&mut Fixed, "", 100, 5), vec![String::new()]);
    }

    #[test]
    fn a_real_font_renders_a_mask_with_coverage_and_measures_wider_for_more_text() {
        let Some(mut font) = Font::new("Segoe UI", 20, false) else {
            return;
        };
        let m = font.render("Hello").expect("mask");
        assert!(m.w > 20 && m.h >= 20);
        assert!(
            m.data.iter().any(|v| *v > 200),
            "some pixel is fully covered"
        );
        assert!(m.data.iter().any(|v| *v == 0), "background stays empty");
        assert!(font.width("Hello world") > font.width("Hello"));
        assert!(font.render("").is_none());
        let umlauts = font.render("Größe äöü ß").expect("mask");
        assert!(umlauts.data.iter().any(|v| *v > 200));
    }

    #[test]
    fn the_repository_pictures_load_with_their_transparency() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let Some(img) = load_image(&dir.join("ui-back.png")) else {
            panic!("ui-back.png did not load");
        };
        assert_eq!((img.w, img.h), (256, 256));
        assert!(img.px[0] >> 24 <= 4, "corner is (nearly) transparent");
        assert!(
            img.px.iter().any(|p| p >> 24 == 255),
            "some pixel is opaque"
        );
        // premultiplied: no colour channel is brighter than the alpha
        assert!(img.px.iter().all(|p| {
            let a = p >> 24;
            (p >> 16) & 0xFF <= a && (p >> 8) & 0xFF <= a && p & 0xFF <= a
        }));
        assert!(load_image(&dir.join("does-not-exist.png")).is_none());
        let jpg = load_image(&dir.join("bg-menu.jpg")).expect("jpeg loads too");
        assert_eq!((jpg.w, jpg.h), (1920, 1080));
    }
}
