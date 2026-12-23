// SPDX-License-Identifier: GPL-3.0-or-later

//! A pixel buffer that Warpine's own chrome (title bars, borders, menus)
//! is drawn on in pels, at a scale (HiDPI step 4, ADR-0159 addendum).
//!
//! Every coordinate given to a [`Canvas`] is a pel; the canvas maps pel
//! `i` to host pixel `round(i·dp)` from its top-left, as the surfaces'
//! host-pixel copies and the desktop server's pixmaps do, so a one-pel
//! line is a cell thick, text is drawn in its face at `px × dp`, and icons
//! and anti-aliased shapes are sampled at the scale. At dp 1 it draws
//! exactly what drawing into the pel buffer did.

use super::damage::{fill_clipped, Rect};
use super::font::{self, FontSpec};
use super::surface::{smooth_into, SmoothShape};

/// A buffer `w` host pixels wide drawn on in pels at `dp`.
pub struct Canvas<'a> {
    buf: &'a mut [u32],
    w: usize,
    h: usize,
    dp: f64,
    /// The host pixel of the buffer's top-left on the grid: pel `i` is
    /// at `round(i·dp) − origin`, so a part drawn on a buffer of its own
    /// lands on the cells of the picture it is part of.
    origin: (i32, i32),
}

impl<'a> Canvas<'a> {
    /// A buffer of rows `w` pixels long, drawn on at `dp` host pixels a pel.
    pub fn new(buf: &'a mut [u32], w: usize, dp: f64) -> Canvas<'a> {
        let h = buf.len() / w.max(1);
        Canvas { buf, w, h, dp: if dp.is_finite() && dp > 0.0 { dp } else { 1.0 }, origin: (0, 0) }
    }

    /// [`Canvas::new`] for the part of a picture whose top-left is at pel
    /// `(x, y)`: coordinates stay the picture's.
    pub fn at(buf: &'a mut [u32], w: usize, dp: f64, (x, y): (i32, i32)) -> Canvas<'a> {
        let mut cv = Canvas::new(buf, w, dp);
        cv.origin = (cv.g(x), cv.g(y));
        cv
    }

    /// A buffer of pels (dp 1).
    pub fn pels(buf: &'a mut [u32], w: usize) -> Canvas<'a> {
        Canvas::new(buf, w, 1.0)
    }

    pub fn dp(&self) -> f64 { self.dp }

    /// Pel coordinate `i` as a host-pixel coordinate.
    pub fn g(&self, i: i32) -> i32 {
        if self.dp == 1.0 { return i; }
        (f64::from(i) * self.dp).round().clamp(-1e7, 1e7) as i32
    }

    /// Pel rectangle `r` as the buffer's pixels: the cells it covers.
    pub fn host_rect(&self, r: Rect) -> Rect {
        let (ox, oy) = self.origin;
        Rect::new(self.g(r.x0) - ox, self.g(r.y0) - oy, self.g(r.x1) - ox, self.g(r.y1) - oy)
    }

    /// Fill `[x0,x1) × [y0,y1)` (pels) with `color`.
    pub fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let r = Rect::new(x0, y0, x1, y1);
        self.fill(r, r, color);
    }

    /// Fill pel rectangle `r` with `color`, only inside the pel rectangle `clip`.
    pub fn fill(&mut self, r: Rect, clip: Rect, color: u32) {
        let (r, clip) = (self.host_rect(r), self.host_rect(clip));
        fill_clipped(self.buf, self.w, r, clip, color);
    }

    /// Pel `(x, y)` in `color`: its whole cell.
    pub fn pel(&mut self, x: i32, y: i32, color: u32) {
        self.fill_rect(x, y, x + 1, y + 1, color);
    }

    /// `text` in `face` with its top-left at pel `(x, y)`: the face at
    /// `px × dp` from the cell's corner.
    pub fn text(&mut self, x: i32, y: i32, text: &str, color: u32, face: FontSpec) {
        let face = FontSpec { px: scaled_px(face.px, self.dp), ..face };
        let (sx, sy) = (self.g(x) - self.origin.0, self.g(y) - self.origin.1);
        let baseline = sy + font::metrics(face).ascent;
        font::draw_text(self.buf, self.w, self.h, sx, baseline, text, color, face);
    }

    /// An anti-aliased `shape` given in pels, drawn at the scale.
    pub fn smooth(&mut self, shape: &SmoothShape, color: u32) {
        if self.dp == 1.0 && self.origin == (0, 0) {
            smooth_into(self.buf, self.w, shape, color);
        } else {
            let (ox, oy) = (self.origin.0 as f32, self.origin.1 as f32);
            smooth_into(self.buf, self.w, &scaled_shape(shape, self.dp as f32, (ox, oy)), color);
        }
    }

    /// `icon` scaled (nearest pixel) into the `size` × `size` pel square at
    /// `(x, y)`, keeping its aspect ratio; pixels at least half opaque are
    /// drawn. At a scale it is sampled into the square's host pixels.
    pub fn icon(&mut self, x: i32, y: i32, size: i32, icon: &super::pointer::PointerImage) {
        // A larger render, at a scale (HiDPI step 5).
        if self.dp != 1.0 && let Some(hi) = &icon.hi {
            return self.picture(x, y, size, hi);
        }
        let (iw, ih) = (icon.width as i32, icon.height as i32);
        let size = self.g(x + size.max(0)) - self.g(x);
        let (hx, hy) = (self.g(x) - self.origin.0, self.g(y) - self.origin.1);
        if size <= 0 || iw <= 0 || ih <= 0 || icon.rgba.len() < (iw * ih * 4) as usize { return; }
        let side = iw.max(ih);
        for dy in 0..size {
            for dx in 0..size {
                // The icon centred in a square of its longer side.
                let sx = dx * side / size - (side - iw) / 2;
                let sy = dy * side / size - (side - ih) / 2;
                if sx < 0 || sy < 0 || sx >= iw || sy >= ih { continue; }
                let i = ((sy * iw + sx) * 4) as usize;
                let [r, g, b, a] = [icon.rgba[i], icon.rgba[i + 1], icon.rgba[i + 2], icon.rgba[i + 3]];
                let (px, py) = (hx + dx, hy + dy);
                if a < 0x80 || px < 0 || py < 0 || px >= self.w as i32 || py >= self.h as i32 { continue; }
                self.buf[py as usize * self.w + px as usize] =
                    0xFF00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
            }
        }
    }
}

impl Canvas<'_> {
    /// `pels` (rows `dst.width()` long) of pel rectangle `dst`, each
    /// filling its cell, only inside pel rectangle `clip`.
    pub fn image(&mut self, dst: Rect, pels: &[u32], clip: Rect) {
        let w = dst.width();
        if w <= 0 { return; }
        let hclip = self.host_rect(clip.intersect(&dst)).intersect(&Rect::at(0, 0, self.w as i32, self.h as i32));
        if hclip.is_empty() { return; }
        for (i, row) in pels.chunks(w as usize).take(dst.height().max(0) as usize).enumerate() {
            let y = dst.y0 + i as i32;
            let (y0, y1) = (self.g(y) - self.origin.1, self.g(y + 1) - self.origin.1);
            let (y0, y1) = (y0.max(hclip.y0), y1.min(hclip.y1));
            if y0 >= y1 { continue; }
            for (j, &p) in row.iter().enumerate() {
                let x = dst.x0 + j as i32;
                let (x0, x1) = ((self.g(x) - self.origin.0).max(hclip.x0), (self.g(x + 1) - self.origin.0).min(hclip.x1));
                if x0 >= x1 { continue; }
                for hy in y0..y1 {
                    let at = hy as usize * self.w;
                    self.buf[at + x0 as usize..at + x1 as usize].fill(p);
                }
            }
        }
    }

    /// Host pixels `src` (rows `src_w` long) from its pixel `(sx, sy)` on,
    /// with that pixel at pel `(x, y)`'s corner, as many as both hold, only
    /// inside pel rectangle `clip`.
    #[allow(clippy::too_many_arguments)]
    pub fn host_pixels(&mut self, (x, y): (i32, i32), src: &[u32], src_w: usize, (sx, sy): (i32, i32), clip: Rect) {
        let src_h = (src.len() / src_w.max(1)) as i32;
        let (dx, dy) = (self.g(x) - self.origin.0 - sx, self.g(y) - self.origin.1 - sy);
        // The source's pixels from (sx, sy), where they land, cut to the clip and the buffer.
        let from = Rect::new(sx.max(0), sy.max(0), src_w as i32, src_h).offset(dx, dy);
        let r = from.intersect(&self.host_rect(clip)).intersect(&Rect::at(0, 0, self.w as i32, self.h as i32));
        if r.is_empty() { return; }
        let n = r.width() as usize;
        for hy in r.y0..r.y1 {
            let s = (hy - dy) as usize * src_w + (r.x0 - dx) as usize;
            let d = hy as usize * self.w + r.x0 as usize;
            self.buf[d..d + n].copy_from_slice(&src[s..s + n]);
        }
    }

    /// The host pixels `src` (rows `src_w` long) blended with `opacity`
    /// over what is there, their corner at pel `(x, y)`'s, only inside pel
    /// rectangle `clip` (a menu fading in, ADR-0216).
    pub fn faded_pixels(&mut self, (x, y): (i32, i32), src: &[u32], src_w: usize, clip: Rect, opacity: u32) {
        let at = (self.g(x) - self.origin.0, self.g(y) - self.origin.1);
        let clip = self.host_rect(clip);
        super::effects::fade(self.buf, self.w, src, src_w, at, clip, opacity);
    }
}

impl Canvas<'_> {
    /// `img` resampled into the `size` × `size` pel square at `(x, y)`'s
    /// host pixels and blended over them (a larger render of an icon,
    /// HiDPI step 5).
    pub fn picture(&mut self, x: i32, y: i32, size: i32, img: &super::surface::HostImage) {
        let r = self.host_rect(Rect::at(x, y, size, size));
        if r.is_empty() { return; }
        let (w, h) = (r.width() as usize, r.height() as usize);
        // Only the part inside the buffer is resampled.
        let v = r.intersect(&Rect::at(0, 0, self.w as i32, self.h as i32));
        if v.is_empty() { return; }
        let part = ((v.x0 - r.x0) as usize..(v.x1 - r.x0) as usize, (v.y0 - r.y0) as usize..(v.y1 - r.y0) as usize);
        let px = super::surface::resample_argb_part(&img.argb, (img.w as usize, img.h as usize), (w, h), part);
        for (dy, row) in px.chunks(v.width() as usize).enumerate() {
            let hy = v.y0 + dy as i32;
            for (dx, &p) in row.iter().enumerate() {
                let hx = v.x0 + dx as i32;
                let at = hy as usize * self.w + hx as usize;
                self.buf[at] = 0xFF00_0000 | super::surface::blend_over(p, self.buf[at] & 0x00FF_FFFF);
            }
        }
    }
}

/// A font's pixel size at `dp`, at least 1.
pub fn scaled_px(px: u16, dp: f64) -> u16 {
    if dp == 1.0 { return px; }
    (f64::from(px) * dp).round().clamp(1.0, f64::from(u16::MAX)) as u16
}

/// `shape` with its coordinates and widths multiplied by `dp`, less the
/// buffer's origin `(ox, oy)` (host pixels).
fn scaled_shape(shape: &SmoothShape, dp: f32, (ox, oy): (f32, f32)) -> SmoothShape {
    shape.mapped(|x, y| (x * dp - ox, y * dp - oy), dp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At dp 1 a canvas fills pels; at 2 each pel's cell, and at 1.5 the
    /// cells of the `round(i·dp)` grid.
    #[test]
    fn rectangles_fill_their_cells() {
        let mut buf = vec![0u32; 4 * 4];
        Canvas::pels(&mut buf, 4).fill_rect(1, 1, 2, 2, 7);
        assert_eq!(buf.iter().filter(|&&p| p == 7).count(), 1);
        let mut buf = vec![0u32; 4 * 4];
        Canvas::new(&mut buf, 4, 2.0).fill_rect(1, 1, 2, 2, 7);
        assert_eq!(buf, [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 7, 0, 0, 7, 7]);
        let mut buf = vec![0u32; 5];
        Canvas::new(&mut buf, 5, 1.5).fill_rect(1, 0, 2, 1, 7);
        assert_eq!(buf, [0, 0, 7, 0, 0], "pel 1 is host pixel 2 at 1.5");
    }

    /// A part drawn on a buffer of its own lands on the picture's cells:
    /// at 1.5, pel 3 starts at host pixel 5 (`round(4.5)`), so a part at
    /// pel 1 (host 2) has pel 3 at its pixel 3.
    #[test]
    fn a_part_keeps_the_pictures_grid() {
        let mut buf = vec![0u32; 6];
        Canvas::at(&mut buf, 6, 1.5, (1, 0)).fill_rect(3, 0, 4, 1, 7);
        assert_eq!(buf, [0, 0, 0, 7, 0, 0]);
    }

    /// Pel images fill their cells; host pixels land at their pel's
    /// corner; both stay inside the clip.
    #[test]
    fn images_and_host_pixels_are_clipped_in_pels() {
        let mut buf = vec![0u32; 8 * 2];
        Canvas::new(&mut buf, 8, 2.0).image(Rect::at(0, 0, 4, 1), &[1, 2, 3, 4], Rect::at(1, 0, 2, 1));
        assert_eq!(&buf[..8], &[0, 0, 2, 2, 3, 3, 0, 0]);
        assert_eq!(&buf[8..], &[0, 0, 2, 2, 3, 3, 0, 0]);
        let mut buf = vec![0u32; 8];
        let src = [10, 11, 12, 13, 14, 15];
        Canvas::new(&mut buf, 8, 2.0).host_pixels((1, 0), &src, 6, (1, 0), Rect::at(0, 0, 3, 1));
        assert_eq!(buf, [0, 0, 11, 12, 13, 14, 0, 0], "from pel 1 (pixel 2) to the clip's end (pixel 6)");
    }

    /// A larger render fills its square's host pixels, blended over them.
    #[test]
    fn pictures_fill_their_square_blended() {
        let img = super::super::surface::HostImage { w: 2, h: 2, argb: vec![0xFFFF_0000, 0x0000_0000, 0xFFFF_0000, 0xFFFF_0000] };
        let mut buf = vec![0xFF00_00FFu32; 4 * 4];
        Canvas::new(&mut buf, 4, 2.0).picture(0, 0, 1, &img);
        assert_eq!(&buf[..2], &[0xFFFF_0000, 0xFF00_00FF], "opaque red; the transparent pixel keeps blue");
        assert_eq!(buf[2], 0xFF00_00FF, "outside the square");
    }

    /// The clip is in pels too.
    #[test]
    fn the_clip_is_mapped_like_the_rectangle() {
        let mut buf = vec![0u32; 8];
        Canvas::new(&mut buf, 8, 2.0).fill(Rect::new(0, 0, 4, 1), Rect::new(1, 0, 3, 1), 5);
        assert_eq!(&buf[..], &[0, 0, 5, 5, 5, 5, 0, 0]);
    }

    /// Text at a scale is drawn in the face at its size times the scale:
    /// its ink is about twice as tall at 2.
    #[test]
    fn text_is_drawn_at_its_size_times_the_scale() {
        let ink_rows = |dp: f64| {
            let (w, h) = (200usize, 80usize);
            let mut buf = vec![0u32; w * h];
            Canvas::new(&mut buf, w, dp).text(1, 1, "Hg", 0xFFFFFF, FontSpec::system());
            (0..h).filter(|y| buf[y * w..(y + 1) * w].iter().any(|&p| p != 0)).count() as f64
        };
        let ratio = ink_rows(2.0) / ink_rows(1.0);
        assert!((1.7..=2.3).contains(&ratio), "ink height ratio {ratio}");
    }

    /// An icon fills its square's host pixels at a scale.
    #[test]
    fn icons_fill_their_square_at_the_scale() {
        let icon = super::super::pointer::PointerImage { width: 2, height: 2, hot_x: 0, hot_y: 0,
            rgba: [[255, 0, 0, 255]; 4].concat(), hi: None };
        let mut buf = vec![0u32; 8 * 8];
        Canvas::new(&mut buf, 8, 2.0).icon(1, 1, 2, &icon);
        assert_eq!(buf.iter().filter(|&&p| p == 0xFFFF_0000).count(), 16, "a 2-pel square is 4×4 at 2");
        assert_eq!(buf[2 * 8 + 2], 0xFFFF_0000);
    }
}
