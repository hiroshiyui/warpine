// SPDX-License-Identifier: GPL-3.0-or-later

//! `GpiImage` (395): a rectangle of one bit a pel, and `GpiFloodFill`
//! (560): what is around the current position, as far as a colour goes (the
//! *GPI Reference*).
//!
//! - An image is as many pels wide and high as it says under every
//!   transform; only where it lies is transformed.
//! - A flood fill sees what is drawn, as the page warns, and goes up, down,
//!   left and right within what the presentation space may draw in.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_attrs::{Attr, Prim, Value};
use super::pm_element::Element;
use super::pm_gpi::Paint;
use super::Loader;
use crate::gui::region::{Region, SetOp};
use crate::gui::surface::{DrawOp, Mix, Pattern};

/// The widest image (the page), and the highest (Warpine's bound).
const MAX_IMAGE_WIDTH: i32 = 2040;
const MAX_IMAGE_HEIGHT: i32 = crate::gui::region::RASTER_LIMIT;
/// How many rows of an image are drawn in one operation.
const IMAGE_STRIP_ROWS: usize = 64;
/// `FF_BOUNDARY`: up to the colour; `FF_SURFACE`: while on it.
const FF_BOUNDARY: u32 = 0;
const FF_SURFACE: u32 = 1;
/// `PMERR_*` of these calls alone.
const PMERR_INV_FLOOD_FILL_OPTIONS: u32 = 0x210D;
const PMERR_INV_IMAGE_DATA_LENGTH: u32 = 0x2082;
const PMERR_INV_IMAGE_DIMENSION: u32 = 0x2083;
const PMERR_INV_IMAGE_FORMAT: u32 = 0x2084;
const PMERR_NO_FILL: u32 = 0x2114;
pub(super) const PMERR_START_POINT_CLIPPED: u32 = 0x2113;

/// The raster operation that mixes the pattern into what is there: bit
/// `(p << 2 | s << 1 | d)` is its result (`ROP_*`).
fn pattern_rop(mix: Mix) -> u8 {
    const PATTERN: u32 = 0xF0;
    const DESTINATION: u32 = 0xAA;
    mix.apply(PATTERN, DESTINATION) as u8
}

/// The pels to fill from `(x, y)` on, as rows of spans: those `fillable`
/// (`w` × `h`, row by row) that are reached through others beside, above
/// and below. Each filled pel is taken out of `fillable`.
fn flood(fillable: &mut [bool], (w, h): (usize, usize), (x, y): (usize, usize)) -> Vec<Vec<(i32, i32)>> {
    let mut rows = vec![Vec::new(); h];
    let mut seeds = vec![(x, y)];
    while let Some((x, y)) = seeds.pop() {
        let row = &mut fillable[y * w..(y + 1) * w];
        if !row[x] { continue; }
        let from = row[..x].iter().rposition(|&f| !f).map_or(0, |i| i + 1);
        let to = row[x..].iter().position(|&f| !f).map_or(w, |i| x + i);
        row[from..to].fill(false);
        rows[y].push((from as i32, to as i32));
        // One seed for each run above and below it.
        for near in [y.checked_sub(1), Some(y + 1).filter(|&y| y < h)].into_iter().flatten() {
            let row = &fillable[near * w..(near + 1) * w];
            seeds.extend((from..to).filter(|&i| row[i] && (i == from || !row[i - 1])).map(|i| (i, near)));
        }
    }
    rows
}

impl Loader {
    /// GpiImage and GpiFloodFill; `None` for other ordinals.
    pub(super) fn handle_image_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let element = match ordinal {
            395 => {
                // GpiImage(HPS hps, LONG lFormat, PSIZEL psizlImageSize, LONG lLength, PBYTE pbData) → LONG
                self.read_image(arg(8), arg(12), arg(16), arg(20))
            }
            560 => {
                // GpiFloodFill(HPS hps, LONG lOptions, LONG lColor) → LONG
                match arg(8) {
                    FF_BOUNDARY | FF_SURFACE => Ok(Element::FloodFill { surface: arg(8) == FF_SURFACE, color: arg(12) }),
                    _ => Err(PMERR_INV_FLOOD_FILL_OPTIONS),
                }
            }
            _ => return None,
        };
        Some(match element {
            Ok(e) => self.element(tid, arg(4), e),
            Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
        })
    }

    fn read_image(&self, format: u32, size: u32, length: u32, data: u32) -> Result<Element, u32> {
        if format != 0 { return Err(PMERR_INV_IMAGE_FORMAT); }
        let (cx, cy) = self.read_pointl(size)
            .filter(|&(cx, cy)| (1..=MAX_IMAGE_WIDTH).contains(&cx) && (1..=MAX_IMAGE_HEIGHT).contains(&cy))
            .ok_or(PMERR_INV_IMAGE_DIMENSION)?;
        let (width, rows) = (cx as u32, cy as u32);
        if length != width.div_ceil(u8::BITS) * rows || data == 0 { return Err(PMERR_INV_IMAGE_DATA_LENGTH); }
        let bits = self.guest_read_bytes(data, length as usize).ok_or(PMERR_INV_IMAGE_DATA_LENGTH)?;
        Ok(Element::Image { width, bits })
    }

    /// GpiImage: its top left pel at the current position.
    pub(super) fn draw_image(&self, hps: u32, width: u32, bits: &[u8]) -> Result<(), u32> {
        self.of_ps(hps, |ps| ps.outside_brackets())?;
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let Paint { color, back_color, mix, back_mix } = t.of(Prim::Image);
        let (x, top) = t.dev(t.pos);
        let stride = width.div_ceil(u8::BITS) as usize;
        for (strip, rows) in bits.chunks(stride * IMAGE_STRIP_ROWS).enumerate() {
            let h = (rows.len() / stride) as u32;
            // Its lowest row is the last one.
            let y = top.saturating_sub((strip * IMAGE_STRIP_ROWS) as i32 + h as i32 - 1);
            let paint = |ones: bool, color: u32, mix: Mix| {
                let src = rows.rchunks(stride).flat_map(|row| (0..width as usize).map(move |i| {
                    let set = row[i / 8] & (0x80 >> (i % 8)) != 0;
                    (set == ones).then_some(0)
                })).collect();
                self.draw_ps(&t, DrawOp::Blit { x, y, w: width, h, src: Some(src), rop: pattern_rop(mix), pattern: Pattern::solid(color), hi_src: None });
            };
            paint(true, color, mix);
            if let Some(mix) = back_mix { paint(false, back_color, mix); }
        }
        Ok(())
    }

    /// GpiFloodFill from the current position on, with the area's fill.
    pub(super) fn flood_fill(&self, hps: u32, on_surface: bool, color: u32) -> Result<(), u32> {
        let color = self.of_ps(hps, |ps| {
            ps.outside_brackets()?;
            ps.check_attr(Attr::Color(Prim::Area), Value::One(color)).map(|()| ps.resolve_color(color))
        })?;
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let (x, y) = t.dev(t.pos);
        let (clip, surface, (ox, oy)) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let clip = wm.effective_clip(hps);
            let surface = wm.target_surface(t.target).ok_or(PMERR_START_POINT_CLIPPED)?;
            (clip, surface, wm.target_view(t.target).0)
        };
        let pels = Region::rect(super::pm_types::WindowManager::part_on_surface((ox, oy), &surface.lock_or_recover()));
        let clip = Region::combine(&clip, &pels, SetOp::And).ok_or(PMERR_INSUFFICIENT_MEMORY)?;
        let bounds = clip.bounds().filter(|_| clip.contains(x, y)).ok_or(PMERR_START_POINT_CLIPPED)?;
        let (w, h) = ((bounds.x1 - bounds.x0) as usize, (bounds.y1 - bounds.y0) as usize);
        let mut fillable = vec![false; w.checked_mul(h).ok_or(PMERR_INSUFFICIENT_MEMORY)?];
        {
            let surface = surface.lock_or_recover();
            for (row, y) in fillable.chunks_mut(w).zip(bounds.y0..) {
                for px in clip.spans_at(y).iter().flat_map(|&(from, to)| from..to) {
                    let there = px.checked_add(ox).zip(y.checked_add(oy)).and_then(|(x, y)| surface.pel(x, y));
                    row[(px - bounds.x0) as usize] = there.is_some_and(|p| (p == color) == on_surface);
                }
            }
        }
        let at = ((x - bounds.x0) as usize, (y - bounds.y0) as usize);
        if !fillable[at.1 * w + at.0] { return Err(PMERR_NO_FILL); }
        let rows = flood(&mut fillable, (w, h), at);
        let mut region = Region::from_rows(bounds.y0, rows).ok_or(PMERR_INSUFFICIENT_MEMORY)?;
        region.offset(bounds.x0, 0);
        self.paint_region(&t, &region, t.fill());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_are_raster_operations() {
        assert_eq!((pattern_rop(Mix::Overpaint), pattern_rop(Mix::Xor), pattern_rop(Mix::LeaveAlone)), (0xF0, 0x5A, 0xAA));
    }

    #[test]
    fn a_flood_goes_round_corners_and_not_through_them() {
        let map = ["#.##", "..#.", "##..", "...#"];
        let mut fillable: Vec<bool> = map.concat().chars().map(|c| c == '.').collect();
        let rows = flood(&mut fillable, (4, 4), (3, 1));
        assert_eq!(rows, [vec![], vec![(3, 4)], vec![(2, 4)], vec![(0, 3)]]);
        assert_eq!(fillable.iter().filter(|&&f| f).count(), 3, "the other part is left");
    }
}
