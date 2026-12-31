// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The drag image: the pictures `DrgDrag` and `DrgSetDragImage` are given
//! (`DRAGIMAGE` array, `<pmstddlg.h>`), drawn as the host pointer while
//! the drag runs (ADR-0045 addendum).
//!
//! - Each `DRAGIMAGE` is one layer: an icon (`DRG_ICON`, an `HPOINTER`) or
//!   a bitmap (`DRG_BITMAP`, an `HBITMAP`), stretched to `sizlStretch`
//!   with `DRG_STRETCH`, its lower-left corner `cxOffset` / `cyOffset`
//!   pels from the pointer's hot spot (PM coordinates, y up).
//! - The layers are composed into one pointer picture, the first at the
//!   bottom. Over a window that refuses the drop the picture gets the
//!   "no" sign over the hot spot.
//! - `DRG_POLYGON` (the PM Reference, `DRAGIMAGE` field `fl`): `hImage`
//!   points to `cptl` `POINTL`s, "connected with GpiPolyLine to form a
//!   polygon", the first at (0,0) and the others relative to it;
//!   `DRG_CLOSED` closes it (the last point joined to the first).
//! - `DRG_TRANSPARENT` with `DRG_ICON`: "an outline of the icon is
//!   generated and displayed instead of the original icon".
//! - Warpine's choices (unverified): the polygon's and the outline's
//!   colour (black, one pel wide); an outline pel is an opaque pel with a
//!   transparent or missing neighbour above, below, left or right; at most
//!   [`MAX_POLYGON_POINTS`] points; a picture is clipped to [`IMAGE_MAX`]
//!   pels around the hot spot; a pointer set with `DrgSetDragPointer`
//!   replaces the picture over a target that accepts.

use std::sync::Arc;

use crate::gui::pointer::{PointerImage, PointerShape};

use super::{Loader, MutexExt};

// `DRAGIMAGE`'s layout and decoder are pure, in pm_records (fuzzed,
// ADR-0112).
pub use super::pm_records::dragimage::*;

/// `DRAGIMAGE.fl` flags (`<pmstddlg.h>`).
pub const DRG_ICON: u32 = 0x0001;
pub const DRG_BITMAP: u32 = 0x0002;
pub const DRG_POLYGON: u32 = 0x0004;
pub const DRG_STRETCH: u32 = 0x0008;
pub const DRG_TRANSPARENT: u32 = 0x0010;
pub const DRG_CLOSED: u32 = 0x0020;

/// The most points read of one polygon (Warpine's bound).
pub const MAX_POLYGON_POINTS: u32 = 512;
/// The colour of a polygon's lines and an icon's outline (RGB).
pub const OUTLINE_COLOR: u32 = 0x00_00_00;

/// The most `DRAGIMAGE`s read of one array (Warpine's bound).
pub const MAX_DRAG_IMAGES: u32 = 64;
/// The widest and tallest drag picture, in pels, centred on the hot spot.
pub const IMAGE_MAX: i32 = 256;
/// The "no" sign drawn over a refused drag: its radius and line width.
pub const NO_SIGN_RADIUS: i32 = 9;
pub const NO_SIGN_WIDTH: i32 = 2;
/// The "no" sign's colour (RGB).
pub const NO_SIGN_COLOR: u32 = 0xD0_00_00;

/// One picture of a drag image: `w` × `h` pels, rows from the top
/// (`None`: transparent), its lower-left corner `(dx, dy)` from the hot
/// spot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageLayer {
    pub w: i32,
    pub h: i32,
    pub pels: Vec<Option<u32>>,
    pub dx: i32,
    pub dy: i32,
}

impl ImageLayer {
    /// The layer stretched to `w` × `h` (nearest pel).
    pub fn stretched(&self, w: i32, h: i32) -> ImageLayer {
        let (w, h) = (w.clamp(1, IMAGE_MAX), h.clamp(1, IMAGE_MAX));
        let pels = (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| {
            let (sx, sy) = (c * self.w / w, r * self.h / h);
            self.pels.get((sy * self.w + sx) as usize).copied().flatten()
        }).collect();
        ImageLayer { w, h, pels, dx: self.dx, dy: self.dy }
    }
}

/// The drag pictures: shown over a target that accepts, and with the "no"
/// sign over one that refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragImage {
    pub accepted: PointerShape,
    pub refused: PointerShape,
}

/// Compose `layers` into one pointer picture, the hot spot where the
/// layers' offsets start; with `refused`, the "no" sign over the hot spot.
/// `None` without a layer.
pub fn compose(layers: &[ImageLayer], refused: bool) -> Option<PointerImage> {
    if layers.is_empty() { return None; }
    let r = if refused { NO_SIGN_RADIUS } else { 0 };
    let half = IMAGE_MAX / 2;
    let x0 = layers.iter().map(|l| l.dx).min()?.min(-r).max(-half);
    let y0 = layers.iter().map(|l| l.dy).min()?.min(-r).max(-half);
    let x1 = layers.iter().map(|l| l.dx.saturating_add(l.w)).max()?.max(r + 1).min(half);
    let y1 = layers.iter().map(|l| l.dy.saturating_add(l.h)).max()?.max(r + 1).min(half);
    let (w, h) = (x1 - x0, y1 - y0);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let mut put = |x: i32, y: i32, c: u32| {
        if x < x0 || x >= x1 || y < y0 || y >= y1 { return; }
        let i = (((y1 - 1 - y) * w + (x - x0)) * 4) as usize;
        rgba[i..i + 4].copy_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 0xFF]);
    };
    for l in layers {
        for row in 0..l.h {
            for col in 0..l.w {
                if let Some(c) = l.pels.get((row * l.w + col) as usize).copied().flatten() {
                    put(l.dx + col, l.dy + l.h - 1 - row, c);
                }
            }
        }
    }
    if refused {
        // A ring and its falling diagonal.
        let (outer, inner) = (r * r, (r - NO_SIGN_WIDTH) * (r - NO_SIGN_WIDTH));
        for y in -r..=r {
            for x in -r..=r {
                let d = x * x + y * y;
                if (d <= outer && d > inner) || (d <= outer && (x + y).abs() < NO_SIGN_WIDTH) {
                    put(x, y, NO_SIGN_COLOR);
                }
            }
        }
    }
    Some(PointerImage { width: w as u32, height: h as u32, hot_x: -x0, hot_y: y1 - 1, rgba, hi: None })
}

/// A polygon through `points` (relative to the first, PM coordinates, y
/// up) as a layer of one-pel lines, closed back to the first point with
/// `closed`, and where the layer's lower-left corner lies from the first
/// point. `None` for fewer than two points.
pub fn polygon_layer(points: &[(i32, i32)], closed: bool) -> Option<(ImageLayer, (i32, i32))> {
    if points.len() < 2 { return None; }
    let bound = |v: i32| v.clamp(-IMAGE_MAX, IMAGE_MAX);
    let pts: Vec<(i32, i32)> = points.iter().map(|&(x, y)| (bound(x), bound(y))).collect();
    let (x0, x1) = (pts.iter().map(|p| p.0).min()?, pts.iter().map(|p| p.0).max()?);
    let (y0, y1) = (pts.iter().map(|p| p.1).min()?, pts.iter().map(|p| p.1).max()?);
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut pels = vec![None; (w * h) as usize];
    let mut plot = |x: i32, y: i32| {
        let (c, r) = (x - x0, y1 - y);
        if (0..w).contains(&c) && (0..h).contains(&r) { pels[(r * w + c) as usize] = Some(OUTLINE_COLOR); }
    };
    let mut segments: Vec<((i32, i32), (i32, i32))> = pts.windows(2).map(|p| (p[0], p[1])).collect();
    if closed { segments.push((pts[pts.len() - 1], pts[0])); }
    for ((ax, ay), (bx, by)) in segments {
        // Bresenham's line.
        let (dx, dy) = ((bx - ax).abs(), -(by - ay).abs());
        let (sx, sy) = ((bx - ax).signum(), (by - ay).signum());
        let (mut x, mut y, mut err) = (ax, ay, dx + dy);
        loop {
            plot(x, y);
            if (x, y) == (bx, by) { break; }
            let e2 = 2 * err;
            if e2 >= dy { err += dy; x += sx; }
            if e2 <= dx { err += dx; y += sy; }
        }
    }
    Some((ImageLayer { w, h, pels, dx: 0, dy: 0 }, (x0, y0)))
}

/// The outline of a `w` × `h` picture's opaque pels (rows from the top):
/// each opaque pel with a transparent or missing neighbour above, below,
/// left or right, drawn in [`OUTLINE_COLOR`]; the rest transparent.
pub fn outline(w: i32, h: i32, pels: &[Option<u32>]) -> Vec<Option<u32>> {
    let opaque = |c: i32, r: i32| (0..w).contains(&c) && (0..h).contains(&r) && pels[(r * w + c) as usize].is_some();
    (0..h).flat_map(|r| (0..w).map(move |c| (c, r))).map(|(c, r)| {
        let edge = opaque(c, r) && [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dc, dr)| !opaque(c + dc, r + dr));
        edge.then_some(OUTLINE_COLOR)
    }).collect()
}

impl Loader {
    /// The drag image of the `cdimg` `DRAGIMAGE`s at `pdimg`; `None` when
    /// none of them is a picture Warpine draws.
    pub(super) fn drag_image(&self, pdimg: u32, cdimg: u32) -> Option<DragImage> {
        if pdimg == 0 { return None; }
        let layers: Vec<ImageLayer> = (0..cdimg.min(MAX_DRAG_IMAGES))
            .filter_map(|i| self.drag_image_layer(pdimg.checked_add(i * DRAGIMAGE_SIZE)?))
            .collect();
        let shape = |refused| compose(&layers, refused).map(|img| PointerShape::Image(Arc::new(img)));
        Some(DragImage { accepted: shape(false)?, refused: shape(true)? })
    }

    /// Where the `cdimg` `DRAGIMAGE`s at `pdimg` lie from the hot spot;
    /// `None` when one of them cannot be read.
    pub(super) fn drag_offsets(&self, pdimg: u32, cdimg: u32) -> Option<Vec<(i16, i16)>> {
        if pdimg == 0 { return Some(Vec::new()); }
        (0..cdimg.min(MAX_DRAG_IMAGES)).map(|i| {
            let at = pdimg.checked_add(i * DRAGIMAGE_SIZE)?;
            let rec = parse_drag_image(&self.guest_read_bytes(at, DRAGIMAGE_SIZE as usize)?)?;
            Some((rec.cx_offset, rec.cy_offset))
        }).collect()
    }

    /// The layer of the `DRAGIMAGE` at `at`, if it is a picture: the record
    /// read once, whole, and decoded by `parse_drag_image` (round five,
    /// P5); one that does not lie wholly in readable memory is none (code
    /// review 2026-12-04: near the top of the address space `at + offset`
    /// overflowed).
    fn drag_image_layer(&self, at: u32) -> Option<ImageLayer> {
        let rec = parse_drag_image(&self.guest_read_bytes(at, DRAGIMAGE_SIZE as usize)?)?;
        let (h, fl) = (rec.h_image, rec.fl);
        let (dx, dy) = (i32::from(rec.cx_offset), i32::from(rec.cy_offset));
        let (w, ht, pels) = if fl & DRG_POLYGON != 0 {
            let cptl = u32::from(rec.cptl).min(MAX_POLYGON_POINTS);
            let points = parse_pointls(&self.guest_read_bytes(h, cptl as usize * 8)?);
            let (layer, (ox, oy)) = polygon_layer(&points, fl & DRG_CLOSED != 0)?;
            return Some(ImageLayer { dx: dx + ox, dy: dy + oy, ..layer });
        } else if fl & DRG_BITMAP != 0 {
            self.bitmap_layer_pels(h)?
        } else if fl & DRG_ICON != 0 {
            let (w, ht, pels) = self.icon_layer_pels(h)?;
            if fl & DRG_TRANSPARENT != 0 { (w, ht, outline(w, ht, &pels)) } else { (w, ht, pels) }
        } else {
            return None;
        };
        let layer = ImageLayer { w, h: ht, pels, dx, dy };
        if fl & DRG_STRETCH != 0 {
            let (cx, cy) = (rec.cx_stretch, rec.cy_stretch);
            if cx > 0 && cy > 0 { return Some(layer.stretched(cx, cy)); }
        }
        Some(layer)
    }

    /// Bitmap `hbm`'s pels, rows from the top, clipped to [`IMAGE_MAX`].
    fn bitmap_layer_pels(&self, hbm: u32) -> Option<(i32, i32, Vec<Option<u32>>)> {
        let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&hbm).map(|b| b.surface.clone())?;
        let s = surface.lock_or_recover();
        let (w, h) = ((s.width as i32).min(IMAGE_MAX), (s.height as i32).min(IMAGE_MAX));
        let pels = (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| s.pel(c, h - 1 - r)).collect();
        Some((w, h, pels))
    }

    /// Icon (pointer) `hptr`'s pels, rows from the top: a created pointer's
    /// picture, or Warpine's pictogram of a system icon.
    fn icon_layer_pels(&self, hptr: u32) -> Option<(i32, i32, Vec<Option<u32>>)> {
        let shape = self.shared.pointers.lock_or_recover().shape(hptr)?;
        match shape {
            PointerShape::Image(img) => {
                let (w, h) = ((img.width as i32).min(IMAGE_MAX), (img.height as i32).min(IMAGE_MAX));
                let iw = img.width as usize;
                let pels = (0..h as usize).flat_map(|r| (0..w as usize).map(move |c| (r, c))).map(|(r, c)| {
                    let i = (r * iw + c) * 4;
                    img.rgba.get(i..i + 4).and_then(|p| (p[3] >= 0x80)
                        .then(|| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32))
                }).collect();
                Some((w, h, pels))
            }
            PointerShape::System(_) => {
                let sptr = hptr.wrapping_sub(super::pm_pointer::PointerManager::system_handle(0));
                let n = super::pm_msgbox::MSGBOX_ICON_SIZE;
                Some((n, n, super::pm_msgbox::icon_pels(sptr)?))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DRG_POLYGON: one-pel lines through the points, from the first at
    /// (0,0); DRG_CLOSED joins the last to the first.
    #[test]
    fn a_polygon_is_drawn_through_its_points() {
        let square = [(0, 0), (4, 0), (4, 4), (0, 4)];
        let (open, at) = polygon_layer(&square, false).unwrap();
        assert_eq!((open.w, open.h, at), (5, 5, (0, 0)));
        let pel = |l: &ImageLayer, x: i32, y: i32| l.pels[((l.h - 1 - y) * l.w + x) as usize];
        assert_eq!(pel(&open, 2, 0), Some(OUTLINE_COLOR), "the bottom edge");
        assert_eq!(pel(&open, 0, 2), None, "open: no left edge");
        let (closed, _) = polygon_layer(&square, true).unwrap();
        assert_eq!(pel(&closed, 0, 2), Some(OUTLINE_COLOR), "closed: the left edge");
        assert_eq!(pel(&closed, 2, 2), None, "not filled");
        // Points left of and below the first move the layer's corner.
        let (_, at) = polygon_layer(&[(0, 0), (-3, -2)], false).unwrap();
        assert_eq!(at, (-3, -2));
        assert!(polygon_layer(&[(0, 0)], true).is_none(), "one point is no polygon");
    }

    /// DRG_TRANSPARENT: an icon's outline replaces it.
    #[test]
    fn a_transparent_icon_is_its_outline() {
        let solid3 = vec![Some(0x123456); 9];
        let o = outline(3, 3, &solid3);
        assert_eq!(o[4], None, "the middle is inside");
        assert!(o.iter().enumerate().filter(|&(i, _)| i != 4).all(|(_, p)| *p == Some(OUTLINE_COLOR)));
        assert!(outline(2, 1, &[None, None]).iter().all(Option::is_none));
    }

    /// A polygon DRAGIMAGE read from the program's memory.
    #[test]
    fn a_polygon_dragimage_is_read_from_the_program() {
        let l = Loader::new_mock();
        let img = l.shared.mem_mgr.lock_or_recover().alloc(DRAGIMAGE_SIZE + 32).unwrap();
        let pts = img + DRAGIMAGE_SIZE;
        l.guest_write_bytes(img, &[0; DRAGIMAGE_SIZE as usize]).unwrap();
        for (i, (x, y)) in [(0i32, 0i32), (10, 0), (10, 6), (0, 6)].into_iter().enumerate() {
            l.guest_write::<i32>(pts + i as u32 * 8, x).unwrap();
            l.guest_write::<i32>(pts + i as u32 * 8 + 4, y).unwrap();
        }
        l.guest_write::<u16>(img + DIM_CPTL, 4).unwrap();
        l.guest_write::<u32>(img + DIM_HIMAGE, pts).unwrap();
        l.guest_write::<u32>(img + DIM_FL, DRG_POLYGON | DRG_CLOSED).unwrap();
        l.guest_write::<i16>(img + DIM_CX_OFFSET, 5).unwrap();
        let layer = l.drag_image_layer(img).expect("a picture");
        assert_eq!((layer.w, layer.h, layer.dx, layer.dy), (11, 7, 5, 0));
        assert!(l.drag_image(img, 1).is_some());
    }

    fn solid(w: i32, h: i32, c: u32, dx: i32, dy: i32) -> ImageLayer {
        ImageLayer { w, h, pels: vec![Some(c); (w * h) as usize], dx, dy }
    }

    fn pel(img: &PointerImage, x: i32, y: i32) -> Option<u32> {
        // (x, y) from the hot spot, y up.
        let (col, row) = (img.hot_x + x, img.hot_y - y);
        let i = ((row * img.width as i32 + col) * 4) as usize;
        let p = img.rgba.get(i..i + 4)?;
        (p[3] != 0).then(|| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32)
    }

    #[test]
    fn layers_sit_at_their_offsets_from_the_hot_spot() {
        let img = compose(&[solid(4, 4, 0x0000FF, -2, -2), solid(2, 2, 0x00FF00, 4, 4)], false).unwrap();
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!((img.hot_x, img.hot_y), (2, 5));
        assert_eq!(pel(&img, -2, -2), Some(0x0000FF));
        assert_eq!(pel(&img, 1, 1), Some(0x0000FF));
        assert_eq!(pel(&img, 2, 2), None);
        assert_eq!(pel(&img, 5, 5), Some(0x00FF00));
    }

    #[test]
    fn later_layers_cover_earlier_ones_and_rows_run_from_the_top() {
        let mut top_red = solid(2, 2, 0x0000FF, 0, 0);
        top_red.pels[0] = Some(0xFF0000); // the top-left pel
        let img = compose(&[solid(2, 2, 0x00FF00, 0, 0), top_red], false).unwrap();
        assert_eq!(pel(&img, 0, 1), Some(0xFF0000));
        assert_eq!(pel(&img, 0, 0), Some(0x0000FF));
    }

    #[test]
    fn a_refused_drag_shows_the_no_sign_over_the_hot_spot() {
        let layers = [solid(4, 4, 0x0000FF, 20, 20)];
        let ok = compose(&layers, false).unwrap();
        let no = compose(&layers, true).unwrap();
        assert_eq!(pel(&ok, 0, 0), None);
        assert_eq!(pel(&no, 0, 0), Some(NO_SIGN_COLOR), "the diagonal crosses the hot spot");
        assert_eq!(pel(&no, NO_SIGN_RADIUS, 0), Some(NO_SIGN_COLOR), "the ring");
        assert_eq!(pel(&no, 21, 21), Some(0x0000FF), "the picture stays");
    }

    #[test]
    fn pictures_are_clipped_around_the_hot_spot_and_stretched() {
        let img = compose(&[solid(1000, 10, 1, 0, 0)], false).unwrap();
        assert_eq!(img.width as i32, IMAGE_MAX / 2);
        let s = solid(2, 2, 7, 3, 4).stretched(6, 4);
        assert_eq!((s.w, s.h, s.dx, s.dy, s.pels.len()), (6, 4, 3, 4, 24));
        assert!(compose(&[], false).is_none());
    }

    /// Code review 2026-12-04: a DRAGIMAGE array at the top of the address
    /// space overflowed `at + DIM_*` (a panic in debug builds). It now just
    /// has no picture.
    #[test]
    fn a_drag_image_array_at_the_top_of_memory_has_no_picture() {
        let l = Loader::new_mock();
        for pdimg in [u32::MAX - 3, u32::MAX - DRAGIMAGE_SIZE + 1] {
            assert!(l.drag_image(pdimg, 2).is_none());
        }
    }
}
