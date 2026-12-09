//! A small software canvas for the menu: premultiplied BGRA pixels in memory, with the few
//! drawing operations the menu needs (filled and rounded rectangles, borders, scaled images,
//! text masks). Nothing here touches Windows or the game, so it is tested by looking at pixels.
//!
//! The pixel layout is what `UpdateLayeredWindow` wants: one `u32` per pixel, `0xAARRGGBB`, colour
//! channels already multiplied by alpha.

/// A colour with straight (not premultiplied) alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// `0xRRGGBB` and an alpha.
    pub const fn hex(rgb: u32, a: u8) -> Rgba {
        Rgba::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, a)
    }

    /// The same colour with its alpha scaled by `opacity / 255`.
    pub fn faded(self, opacity: u8) -> Rgba {
        Rgba {
            a: div255(self.a as u32 * opacity as u32) as u8,
            ..self
        }
    }

    fn premultiplied(self) -> u32 {
        let a = self.a as u32;
        let (r, g, b) = (
            div255(self.r as u32 * a),
            div255(self.g as u32 * a),
            div255(self.b as u32 * a),
        );
        a << 24 | r << 16 | g << 8 | b
    }
}

fn div255(v: u32) -> u32 {
    (v + 127) / 255
}

/// `src` over `dst`, both premultiplied.
fn over(src: u32, dst: u32) -> u32 {
    let sa = src >> 24;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let inv = 255 - sa;
    let ch = |shift: u32| {
        let s = (src >> shift) & 0xFF;
        let d = (dst >> shift) & 0xFF;
        (s + div255(d * inv)).min(255)
    };
    ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

/// Scales a premultiplied pixel by `k / 255`.
fn scale_px(p: u32, k: u32) -> u32 {
    let ch = |shift: u32| div255(((p >> shift) & 0xFF) * k);
    ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

/// A picture with premultiplied pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Image {
    pub fn new(w: usize, h: usize, px: Vec<u32>) -> Option<Image> {
        (w > 0 && h > 0 && px.len() == w * h).then_some(Image { w, h, px })
    }

    /// Bilinear sample at a position given in source pixels (pixel centres at +0.5).
    fn sample(&self, x: f32, y: f32) -> u32 {
        let fx = (x - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (y - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| self.px[y * self.w + x];
        let mix = |shift: u32| {
            let c = |p: u32| ((p >> shift) & 0xFF) as f32;
            let top = c(at(x0, y0)) * (1.0 - tx) + c(at(x1, y0)) * tx;
            let bottom = c(at(x0, y1)) * (1.0 - tx) + c(at(x1, y1)) * tx;
            ((top * (1.0 - ty) + bottom * ty) + 0.5) as u32
        };
        mix(24).min(255) << 24 | mix(16).min(255) << 16 | mix(8).min(255) << 8 | mix(0).min(255)
    }
}

/// How an image fits into its target rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Stretched to the rectangle.
    Stretch,
    /// Whole picture visible, aspect kept, centred.
    Contain,
    /// Rectangle filled, aspect kept, the overflow cut off equally on both sides.
    Cover,
}

/// A rectangle in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn inset(self, d: i32) -> Rect {
        Rect::new(
            self.x + d,
            self.y + d,
            (self.w - 2 * d).max(0),
            (self.h - 2 * d).max(0),
        )
    }
}

pub struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u32>,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas {
            w,
            h,
            px: vec![0; w * h],
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    pub fn pixels(&self) -> &[u32] {
        &self.px
    }

    pub fn pixel(&self, x: usize, y: usize) -> u32 {
        self.px[y * self.w + x]
    }

    pub fn clear(&mut self) {
        self.px.iter_mut().for_each(|p| *p = 0);
    }

    /// The part of `r` that lies on the canvas, as (x0, y0, x1, y1).
    fn clip(&self, r: Rect) -> Option<(usize, usize, usize, usize)> {
        let x0 = r.x.max(0) as i64;
        let y0 = r.y.max(0) as i64;
        let x1 = (r.x as i64 + r.w as i64).min(self.w as i64);
        let y1 = (r.y as i64 + r.h as i64).min(self.h as i64);
        (x1 > x0 && y1 > y0).then_some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
    }

    pub fn fill_rect(&mut self, r: Rect, c: Rgba) {
        let Some((x0, y0, x1, y1)) = self.clip(r) else {
            return;
        };
        let src = c.premultiplied();
        for y in y0..y1 {
            for x in x0..x1 {
                let p = &mut self.px[y * self.w + x];
                *p = over(src, *p);
            }
        }
    }

    /// A rectangle with rounded corners (radius in pixels, edges anti-aliased).
    pub fn fill_round_rect(&mut self, r: Rect, radius: i32, c: Rgba) {
        let Some((x0, y0, x1, y1)) = self.clip(r) else {
            return;
        };
        let radius = radius.clamp(0, r.w.min(r.h) / 2) as f32;
        let src = c.premultiplied();
        for y in y0..y1 {
            for x in x0..x1 {
                let k = corner_coverage(
                    x as f32 + 0.5 - r.x as f32,
                    y as f32 + 0.5 - r.y as f32,
                    r.w as f32,
                    r.h as f32,
                    radius,
                );
                if k > 0 {
                    let p = &mut self.px[y * self.w + x];
                    *p = over(scale_px(src, k), *p);
                }
            }
        }
    }

    /// The border of a (rounded) rectangle, `width` pixels wide, drawn inside `r`.
    pub fn stroke_round_rect(&mut self, r: Rect, radius: i32, width: i32, c: Rgba) {
        let Some((x0, y0, x1, y1)) = self.clip(r) else {
            return;
        };
        let rad = radius.clamp(0, r.w.min(r.h) / 2) as f32;
        let inner = r.inset(width);
        let rad_in = (rad - width as f32).max(0.0);
        let src = c.premultiplied();
        for y in y0..y1 {
            for x in x0..x1 {
                let outer_k = corner_coverage(
                    x as f32 + 0.5 - r.x as f32,
                    y as f32 + 0.5 - r.y as f32,
                    r.w as f32,
                    r.h as f32,
                    rad,
                );
                let inner_k = if inner.w > 0 && inner.h > 0 {
                    corner_coverage(
                        x as f32 + 0.5 - inner.x as f32,
                        y as f32 + 0.5 - inner.y as f32,
                        inner.w as f32,
                        inner.h as f32,
                        rad_in,
                    )
                } else {
                    0
                };
                let k = outer_k.saturating_sub(inner_k);
                if k > 0 {
                    let p = &mut self.px[y * self.w + x];
                    *p = over(scale_px(src, k), *p);
                }
            }
        }
    }

    /// Draws `img` into `to`, scaled by `fit`, with an overall opacity (255 = as is). Nothing is
    /// drawn outside `to` or the canvas.
    pub fn draw_image(&mut self, img: &Image, to: Rect, fit: Fit, opacity: u8) {
        if to.w <= 0 || to.h <= 0 {
            return;
        }
        let (iw, ih) = (img.w as f32, img.h as f32);
        let (tw, th) = (to.w as f32, to.h as f32);
        // The area of the target the picture covers, and the source window it shows.
        let (dest, src) = match fit {
            Fit::Stretch => (to, (0.0, 0.0, iw, ih)),
            Fit::Contain => {
                let s = (tw / iw).min(th / ih);
                let (w, h) = ((iw * s).round() as i32, (ih * s).round() as i32);
                (
                    Rect::new(
                        to.x + (to.w - w) / 2,
                        to.y + (to.h - h) / 2,
                        w.max(1),
                        h.max(1),
                    ),
                    (0.0, 0.0, iw, ih),
                )
            }
            Fit::Cover => {
                let s = (tw / iw).max(th / ih);
                let (vw, vh) = (tw / s, th / s);
                (to, ((iw - vw) / 2.0, (ih - vh) / 2.0, vw, vh))
            }
        };
        let Some((x0, y0, x1, y1)) = self.clip(dest) else {
            return;
        };
        let k = opacity as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let u = src.0 + (x as f32 + 0.5 - dest.x as f32) / dest.w as f32 * src.2;
                let v = src.1 + (y as f32 + 0.5 - dest.y as f32) / dest.h as f32 * src.3;
                let mut s = img.sample(u, v);
                if k != 255 {
                    s = scale_px(s, k);
                }
                let p = &mut self.px[y * self.w + x];
                *p = over(s, *p);
            }
        }
    }

    /// Paints `color` through a coverage mask (one byte per pixel, 255 = full), top left at (x, y).
    pub fn blend_mask(&mut self, x: i32, y: i32, mask: &[u8], mw: usize, color: Rgba) {
        if mw == 0 {
            return;
        }
        let mh = mask.len() / mw;
        let Some((x0, y0, x1, y1)) = self.clip(Rect::new(x, y, mw as i32, mh as i32)) else {
            return;
        };
        let src = color.premultiplied();
        for cy in y0..y1 {
            for cx in x0..x1 {
                let m = mask[(cy as i32 - y) as usize * mw + (cx as i32 - x) as usize] as u32;
                if m > 0 {
                    let p = &mut self.px[cy * self.w + cx];
                    *p = over(scale_px(src, m), *p);
                }
            }
        }
    }
}

/// Coverage (0-255) of the pixel centre (px, py) inside a w x h rectangle with rounded corners.
fn corner_coverage(px: f32, py: f32, w: f32, h: f32, radius: f32) -> u32 {
    if px < 0.0 || py < 0.0 || px > w || py > h {
        return 0;
    }
    if radius <= 0.0 {
        return 255;
    }
    let cx = if px < radius {
        radius
    } else if px > w - radius {
        w - radius
    } else {
        return 255;
    };
    let cy = if py < radius {
        radius
    } else if py > h - radius {
        h - radius
    } else {
        return 255;
    };
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    ((radius - d + 0.5).clamp(0.0, 1.0) * 255.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(p: u32) -> u32 {
        p >> 24
    }

    #[test]
    fn colours_are_premultiplied_and_blend_over_what_is_there() {
        assert_eq!(Rgba::hex(0xFF8000, 255).premultiplied(), 0xFFFF8000);
        assert_eq!(Rgba::hex(0xFF8000, 0).premultiplied(), 0);
        let mut c = Canvas::new(2, 1);
        c.fill_rect(Rect::new(0, 0, 2, 1), Rgba::new(0, 0, 255, 255));
        c.fill_rect(Rect::new(1, 0, 1, 1), Rgba::new(255, 0, 0, 128));
        assert_eq!(c.pixel(0, 0), 0xFF0000FF);
        let p = c.pixel(1, 0);
        assert_eq!(a(p), 255);
        assert!(
            ((p >> 16) & 0xFF) >= 127 && ((p >> 16) & 0xFF) <= 129,
            "{p:08X}"
        );
        assert!((p & 0xFF) >= 126 && (p & 0xFF) <= 128, "{p:08X}");
    }

    #[test]
    fn drawing_outside_the_canvas_is_cut_off_and_never_panics() {
        let mut c = Canvas::new(4, 4);
        c.fill_rect(Rect::new(-10, -10, 12, 12), Rgba::new(1, 2, 3, 255));
        c.fill_rect(Rect::new(3, 3, 100, 100), Rgba::new(9, 9, 9, 255));
        c.fill_rect(Rect::new(50, 50, 5, 5), Rgba::new(9, 9, 9, 255));
        c.fill_rect(Rect::new(0, 0, -3, 2), Rgba::new(9, 9, 9, 255));
        assert_eq!(c.pixel(0, 0), 0xFF010203);
        assert_eq!(c.pixel(1, 1), 0xFF010203);
        assert_eq!(c.pixel(2, 2), 0);
        assert_eq!(c.pixel(3, 3), 0xFF090909);
    }

    #[test]
    fn a_round_rectangle_has_see_through_corners_and_a_solid_middle() {
        let mut c = Canvas::new(40, 40);
        c.fill_round_rect(Rect::new(0, 0, 40, 40), 12, Rgba::new(255, 255, 255, 255));
        assert_eq!(a(c.pixel(0, 0)), 0, "corner pixel");
        assert_eq!(a(c.pixel(20, 20)), 255);
        assert_eq!(a(c.pixel(20, 0)), 255, "straight edge");
        let edge = a(c.pixel(3, 3));
        assert!(edge > 0 && edge < 255, "anti-aliased edge: {edge}");
    }

    #[test]
    fn a_border_leaves_the_inside_alone() {
        let mut c = Canvas::new(20, 20);
        c.stroke_round_rect(Rect::new(0, 0, 20, 20), 4, 2, Rgba::new(255, 0, 0, 255));
        assert_eq!(a(c.pixel(10, 0)), 255);
        assert_eq!(a(c.pixel(10, 1)), 255);
        assert_eq!(a(c.pixel(10, 2)), 0, "inside the border");
        assert_eq!(a(c.pixel(10, 10)), 0);
        assert_eq!(a(c.pixel(0, 10)), 255);
    }

    fn two_colour_image() -> Image {
        // left half opaque red, right half fully transparent
        Image::new(2, 1, vec![0xFFFF0000, 0x00000000]).unwrap()
    }

    #[test]
    fn images_keep_their_transparency_when_scaled() {
        let mut c = Canvas::new(8, 4);
        c.draw_image(
            &two_colour_image(),
            Rect::new(0, 0, 8, 4),
            Fit::Stretch,
            255,
        );
        assert_eq!(c.pixel(0, 2), 0xFFFF0000);
        assert_eq!(c.pixel(7, 2), 0);
        // somewhere in the middle there is a soft edge
        assert!((0..8).any(|x| a(c.pixel(x, 2)) > 0 && a(c.pixel(x, 2)) < 255));
    }

    #[test]
    fn contain_keeps_the_aspect_and_cover_fills_the_rectangle() {
        let img = Image::new(2, 2, vec![0xFF00FF00; 4]).unwrap();
        let mut c = Canvas::new(10, 4);
        c.draw_image(&img, Rect::new(0, 0, 10, 4), Fit::Contain, 255);
        assert_eq!(a(c.pixel(0, 2)), 0, "bars left and right");
        assert_eq!(a(c.pixel(5, 2)), 255);
        let mut c = Canvas::new(10, 4);
        c.draw_image(&img, Rect::new(0, 0, 10, 4), Fit::Cover, 255);
        assert!((0..10).all(|x| a(c.pixel(x, 2)) == 255));
    }

    #[test]
    fn opacity_fades_an_image() {
        let img = Image::new(1, 1, vec![0xFFFFFFFF]).unwrap();
        let mut c = Canvas::new(1, 1);
        c.draw_image(&img, Rect::new(0, 0, 1, 1), Fit::Stretch, 128);
        let p = c.pixel(0, 0);
        assert!((127..=129).contains(&a(p)), "{p:08X}");
    }

    #[test]
    fn a_text_mask_paints_in_the_colour_where_it_covers() {
        let mut c = Canvas::new(3, 2);
        c.blend_mask(1, 0, &[255, 0, 128, 255], 2, Rgba::new(0, 255, 0, 255));
        assert_eq!(c.pixel(1, 0), 0xFF00FF00);
        assert_eq!(c.pixel(2, 0), 0);
        assert!((127..=129).contains(&a(c.pixel(1, 1))));
        assert_eq!(c.pixel(2, 1), 0xFF00FF00);
        c.blend_mask(-5, -5, &[255; 4], 2, Rgba::new(1, 1, 1, 255));
        c.blend_mask(0, 0, &[], 0, Rgba::new(1, 1, 1, 255));
    }

    #[test]
    fn an_image_needs_matching_pixel_data() {
        assert!(Image::new(2, 2, vec![0; 3]).is_none());
        assert!(Image::new(0, 2, vec![]).is_none());
    }
}
