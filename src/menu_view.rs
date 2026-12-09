//! Draws a menu [`Screen`] as a picture for the overlay window: a panel with the logo and title,
//! an optional picture of the property, the lines (the selected one highlighted, a window of them
//! when there are too many) and a hint line at the bottom.
//!
//! Everything is laid out from the size of the game window (`layout`), so the same menu is
//! readable at 1280x720 and at 4K. The pictures come from the `assets` folder of the mod; a
//! missing picture is simply left out.

use crate::canvas::{Canvas, Fit, Image, Rect, Rgba};
use crate::core::catalog::{Catalog, Kind};
use crate::core::menu::{Page, Screen};
use crate::gfx::{self, Font};
use crate::overlay_window::Frame;
use std::collections::HashMap;
use std::path::PathBuf;

pub mod palette {
    use crate::canvas::Rgba;
    pub const PANEL: Rgba = Rgba::hex(0x1E1236, 236);
    pub const BORDER: Rgba = Rgba::hex(0x2EC4B6, 255);
    pub const ACCENT: Rgba = Rgba::hex(0xFF2E93, 255);
    pub const TEXT: Rgba = Rgba::hex(0xFFF8EE, 255);
    pub const TEXT_DIM: Rgba = Rgba::hex(0xF6E7C8, 230);
    pub const HINT: Rgba = Rgba::hex(0x2EC4B6, 255);
    pub const ROW_SELECTED: Rgba = Rgba::hex(0xFF2E93, 255);
}

/// The pictures of the `assets` folder, loaded when first used.
pub struct Assets {
    dir: PathBuf,
    cache: HashMap<String, Option<Image>>,
}

impl Assets {
    pub fn new(dir: PathBuf) -> Assets {
        Assets {
            dir,
            cache: HashMap::new(),
        }
    }

    /// The picture called `name` (without extension; PNG first, then JPEG), if it exists.
    pub fn get(&mut self, name: &str) -> Option<&Image> {
        let dir = &self.dir;
        self.cache
            .entry(name.to_owned())
            .or_insert_with(|| {
                ["png", "jpg", "jpeg"]
                    .iter()
                    .find_map(|ext| gfx::load_image(&dir.join(format!("{name}.{ext}"))))
            })
            .as_ref()
    }
}

/// The name of the property picture for a page about one property.
pub fn hero_for(page: &Page, catalog: &Catalog) -> Option<&'static str> {
    let id = match page {
        Page::Listing(id) | Page::OwnedDetail(id) | Page::Upgrades(id) => id,
        _ => return None,
    };
    Some(match catalog.get(id)?.kind {
        Kind::Apartment => "prop-apartment",
        Kind::BeachHouse => "prop-beach-house",
        Kind::Villa => "prop-villa",
        Kind::Penthouse => "prop-penthouse",
        Kind::Houseboat => "prop-houseboat",
        Kind::Fixer => "prop-fixer",
    })
}

/// What to draw.
pub struct View<'a> {
    pub screen: &'a Screen,
    /// Name of a property picture shown under the title.
    pub hero: Option<&'a str>,
    /// One line of key hints at the bottom.
    pub hint: &'a str,
}

/// All sizes in pixels for one render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub scale_percent: i32,
    pub panel: Rect,
    pub header: Rect,
    pub hero: Option<Rect>,
    pub rows: Rect,
    pub row_h: i32,
    /// How many lines fit.
    pub capacity: usize,
    pub footer: Rect,
    pub pad: i32,
}

/// Lays the panel out for a game window of `size`, `lines` menu lines and a picture or not.
pub fn layout(size: (i32, i32), lines: usize, has_hero: bool) -> Layout {
    let (w, h) = size;
    let scale = (w as f32 / 1920.0).min(h as f32 / 1080.0).clamp(0.5, 2.5);
    let px = |v: f32| (v * scale).round() as i32;
    let pad = px(24.0);
    let header_h = px(84.0);
    let hero_h = if has_hero { px(250.0) } else { 0 };
    let footer_h = px(44.0);
    let row_h = px(46.0);
    let width = px(760.0).min(w - 2 * pad).max(px(320.0));
    let fixed = pad + header_h + if has_hero { hero_h + pad / 2 } else { 0 } + footer_h + pad;
    let room = (h as f32 * 0.92) as i32 - fixed;
    let capacity = ((room / row_h.max(1)).max(3) as usize).min(lines.max(1));
    let panel_h = fixed + capacity as i32 * row_h;
    let panel = Rect::new((w - width) / 2, ((h - panel_h) / 2).max(0), width, panel_h);
    let inner_x = panel.x + pad;
    let inner_w = panel.w - 2 * pad;
    let header = Rect::new(inner_x, panel.y + pad, inner_w, header_h);
    let mut y = header.y + header_h;
    let hero = has_hero.then(|| {
        let r = Rect::new(inner_x, y, inner_w, hero_h);
        y += hero_h + pad / 2;
        r
    });
    let rows = Rect::new(inner_x, y, inner_w, capacity as i32 * row_h);
    let footer = Rect::new(inner_x, rows.y + rows.h, inner_w, footer_h);
    Layout {
        scale_percent: (scale * 100.0).round() as i32,
        panel,
        header,
        hero,
        rows,
        row_h,
        capacity,
        footer,
        pad,
    }
}

/// The part of `total` lines that is shown: `capacity` lines, the selected one inside.
pub fn visible_range(total: usize, selected: usize, capacity: usize) -> std::ops::Range<usize> {
    if total <= capacity {
        return 0..total;
    }
    let start = selected.saturating_sub(capacity / 2).min(total - capacity);
    start..start + capacity
}

fn draw_text(canvas: &mut Canvas, font: &mut Font, text: &str, x: i32, y: i32, color: Rgba) {
    if let Some(mask) = font.render(text) {
        canvas.blend_mask(x, y, &mask.data, mask.w, color);
    }
}

/// Draws the menu for a game window of `size`. `None` if no font could be created.
pub fn render(view: &View, size: (i32, i32), assets: &mut Assets) -> Option<Frame> {
    if size.0 < 320 || size.1 < 240 {
        return None;
    }
    let hero_image = view.hero.filter(|n| assets.get(n).is_some());
    let lay = layout(size, view.screen.lines.len(), hero_image.is_some());
    let px = |v: f32| (v * lay.scale_percent as f32 / 100.0).round() as i32;
    let mut title_font = Font::new("Segoe UI", px(34.0), true)?;
    let mut row_font = Font::new("Segoe UI", px(24.0), false)?;
    let mut hint_font = Font::new("Segoe UI", px(17.0), false)?;

    // The picture is as large as the panel and drawn at the panel's place: the panel's own
    // position inside is what the window centres on the game, so the frame is only the panel.
    let panel = lay.panel;
    let mut canvas = Canvas::new(panel.w as usize, panel.h as usize);
    let local = |r: Rect| Rect::new(r.x - panel.x, r.y - panel.y, r.w, r.h);
    let radius = px(18.0);
    canvas.fill_round_rect(Rect::new(0, 0, panel.w, panel.h), radius, palette::PANEL);
    canvas.stroke_round_rect(
        Rect::new(0, 0, panel.w, panel.h),
        radius,
        px(3.0).max(2),
        palette::BORDER,
    );

    // Header: logo and title.
    let header = local(lay.header);
    let logo = Rect::new(header.x, header.y + px(6.0), px(72.0), px(72.0));
    if let Some(img) = assets.get("logo-mark") {
        canvas.draw_image(img, logo, Fit::Contain, 255);
    }
    let title_x = if assets.get("logo-mark").is_some() {
        logo.x + logo.w + px(16.0)
    } else {
        header.x
    };
    let title = gfx::shorten(
        &mut title_font,
        &view.screen.title,
        header.x + header.w - title_x,
    );
    let lh = title_font.line_height();
    draw_text(
        &mut canvas,
        &mut title_font,
        &title,
        title_x,
        header.y + (header.h - lh) / 2,
        palette::TEXT,
    );
    canvas.fill_rect(
        Rect::new(header.x, header.y + header.h - px(3.0), header.w, px(3.0)),
        palette::ACCENT,
    );

    // Picture of the property.
    if let (Some(name), Some(r)) = (hero_image, lay.hero) {
        let r = local(r);
        if let Some(img) = assets.get(name) {
            canvas.draw_image(img, r, Fit::Cover, 255);
        }
        canvas.stroke_round_rect(r, px(8.0), px(2.0).max(1), palette::BORDER);
    }

    // Lines.
    let rows = local(lay.rows);
    let total = view.screen.lines.len();
    let selected = view
        .screen
        .lines
        .iter()
        .position(|l| l.selected)
        .unwrap_or(0);
    let range = visible_range(total, selected, lay.capacity);
    let more_above = range.start > 0;
    let more_below = range.end < total;
    let row_lh = row_font.line_height();
    let text_pad = px(16.0);
    for (slot, i) in range.clone().enumerate() {
        let line = &view.screen.lines[i];
        let row = Rect::new(rows.x, rows.y + slot as i32 * lay.row_h, rows.w, lay.row_h);
        let color = if line.selected {
            canvas.fill_round_rect(row.inset(px(2.0)), px(10.0), palette::ROW_SELECTED);
            palette::TEXT
        } else {
            palette::TEXT_DIM
        };
        let marker_w = px(28.0);
        let text = gfx::shorten(&mut row_font, &line.text, row.w - 2 * text_pad - marker_w);
        draw_text(
            &mut canvas,
            &mut row_font,
            &text,
            row.x + text_pad,
            row.y + (row.h - row_lh) / 2,
            color,
        );
        if (slot == 0 && more_above) || (slot + 1 == range.len() && more_below) {
            let arrow = if slot == 0 && more_above {
                "▲"
            } else {
                "▼"
            };
            draw_text(
                &mut canvas,
                &mut row_font,
                arrow,
                row.x + row.w - text_pad - marker_w / 2 - px(6.0),
                row.y + (row.h - row_lh) / 2,
                color,
            );
        }
    }

    // Hint line.
    let footer = local(lay.footer);
    let hint = gfx::shorten(&mut hint_font, view.hint, footer.w);
    let hlh = hint_font.line_height();
    draw_text(
        &mut canvas,
        &mut hint_font,
        &hint,
        footer.x,
        footer.y + (footer.h - hlh) / 2,
        palette::HINT,
    );

    Frame::new(panel.w, panel.h, canvas.pixels().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::menu::Line;

    fn screen(n: usize, selected: usize) -> Screen {
        Screen {
            title: "Vice City Estates".into(),
            lines: (0..n)
                .map(|i| Line {
                    text: format!("Line number {i}"),
                    selected: i == selected,
                })
                .collect(),
        }
    }

    fn assets() -> Assets {
        Assets::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets"))
    }

    #[test]
    fn the_layout_scales_with_the_window_and_stays_inside_it() {
        for size in [
            (1280, 720),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (800, 600),
        ] {
            for (lines, hero) in [(1, false), (7, true), (40, true), (40, false)] {
                let l = layout(size, lines, hero);
                assert!(l.panel.x >= 0 && l.panel.y >= 0, "{size:?} {lines} {l:?}");
                assert!(
                    l.panel.x + l.panel.w <= size.0 && l.panel.y + l.panel.h <= size.1,
                    "{size:?} {lines} {l:?}"
                );
                assert!(l.capacity >= 1 && l.capacity <= lines.max(1));
                assert!(l.rows.y + l.rows.h <= l.footer.y + 1);
                assert!(l.footer.y + l.footer.h <= l.panel.y + l.panel.h);
            }
        }
        assert!(layout((3840, 2160), 5, false).panel.w > layout((1280, 720), 5, false).panel.w);
    }

    #[test]
    fn many_lines_scroll_and_keep_the_selected_one_visible() {
        assert_eq!(visible_range(5, 3, 8), 0..5);
        assert_eq!(visible_range(20, 0, 6), 0..6);
        assert_eq!(visible_range(20, 10, 6), 7..13);
        assert_eq!(visible_range(20, 19, 6), 14..20);
        for sel in 0..20 {
            let r = visible_range(20, sel, 6);
            assert!(r.contains(&sel) && r.len() == 6);
        }
    }

    #[test]
    fn a_page_about_a_property_gets_the_picture_of_its_kind() {
        let (c, notes) = crate::core::catalog::parse(crate::core::catalog::SAMPLE);
        assert!(notes.is_empty());
        let id = c.properties.first().expect("a property").id.clone();
        let name = hero_for(&Page::Listing(id.clone()), &c).expect("a picture");
        assert!(name.starts_with("prop-"));
        assert_eq!(hero_for(&Page::Main, &c), None);
        assert_eq!(hero_for(&Page::Listing("unknown".into()), &c), None);
    }

    #[test]
    fn the_menu_renders_inside_its_panel_with_a_highlighted_line() {
        let s = screen(5, 2);
        let view = View {
            screen: &s,
            hero: None,
            hint: "NumPad 8/2 move, 5 select, 4 back",
        };
        let frame = render(&view, (1920, 1080), &mut assets()).expect("frame");
        let lay = layout((1920, 1080), 5, false);
        assert_eq!((frame.w, frame.h), (lay.panel.w, lay.panel.h));
        let at = |x: i32, y: i32| frame.px[(y * frame.w + x) as usize];
        assert_eq!(at(0, 0) >> 24, 0, "rounded corner is see-through");
        assert!(
            at(frame.w / 2, frame.h / 2) >> 24 > 200,
            "the panel is (nearly) opaque"
        );
        // The selected row is pink somewhere along its left part.
        let row = lay.rows.y - lay.panel.y + 2 * lay.row_h + lay.row_h / 2;
        let pink = (lay.pad..lay.pad + 200).any(|x| {
            let p = at(x, row);
            (p >> 16) & 0xFF > 200 && (p >> 8) & 0xFF < 120
        });
        assert!(pink, "the selected line is highlighted");
        let other = lay.rows.y - lay.panel.y + lay.row_h / 2;
        assert!(!(lay.pad..lay.pad + 200).any(|x| {
            let p = at(x, other);
            (p >> 16) & 0xFF > 200 && (p >> 8) & 0xFF < 120 && p >> 24 == 255
        }));
    }

    #[test]
    fn long_text_and_many_lines_still_render_without_leaving_the_panel() {
        let mut s = screen(60, 45);
        s.lines[45].text = "A very long line of text that cannot possibly fit into the panel width at any size, not even a big one"
            .into();
        s.title =
            "A title that is far too long to fit into the header of the panel next to the logo"
                .into();
        let view = View {
            screen: &s,
            hero: Some("prop-villa"),
            hint: "a hint that is also much too long to fit into one line of the footer area of this panel",
        };
        for size in [(1280, 720), (3840, 2160)] {
            let frame = render(&view, size, &mut assets()).expect("frame");
            assert!(frame.w <= size.0 && frame.h <= size.1);
        }
    }

    #[test]
    fn a_tiny_window_gives_no_picture() {
        let s = screen(2, 0);
        let view = View {
            screen: &s,
            hero: None,
            hint: "",
        };
        assert!(render(&view, (200, 100), &mut assets()).is_none());
    }

    #[test]
    fn dump_for_the_eyes() {
        // Writes PPM files when ESTATES_DUMP_DIR is set (composited over a dark background).
        let Ok(dir) = std::env::var("ESTATES_DUMP_DIR") else {
            return;
        };
        let cases: [(&str, Screen, Option<&str>, (i32, i32)); 3] = [
            ("main", screen(6, 1), None, (1920, 1080)),
            ("hero", screen(5, 0), Some("prop-villa"), (1920, 1080)),
            (
                "scroll",
                screen(30, 22),
                Some("prop-penthouse"),
                (1280, 720),
            ),
        ];
        for (name, s, hero, size) in cases {
            let view = View {
                screen: &s,
                hero,
                hint: "NumPad 8 / 2 move   5 select   4 back   0 close",
            };
            let f = render(&view, size, &mut assets()).expect("frame");
            let mut out = format!("P6\n{} {}\n255\n", f.w, f.h).into_bytes();
            for p in &f.px {
                let a = p >> 24;
                let ch = |sh: u32, bg: u32| ((p >> sh) & 0xFF) + bg * (255 - a) / 255;
                out.extend([ch(16, 70) as u8, ch(8, 70) as u8, ch(0, 90) as u8]);
            }
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.ppm")), out).unwrap();
        }
    }
}
