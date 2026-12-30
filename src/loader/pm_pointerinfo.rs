// SPDX-License-Identifier: GPL-3.0-or-later

//! Pointers and icons made from bitmaps (`WinCreatePointer`,
//! `WinCreatePointerIndirect`), and back again (`WinQueryPointerInfo`).
//!
//! A pointer keeps copies of the bitmaps it is made from, stretched to the
//! size of the system's pointers or icons (PM Reference); both are
//! `POINTER_SIZE` pels here. At a display scale the program's larger
//! picture is drawn in its place.
//!
//! `WinQueryPointerInfo` gives bitmaps of the pointer's own: they are made
//! when first asked for, stay the same ones afterwards, and go with the
//! pointer. The colours' bitmap is there only when the picture has other
//! colours than black and white.

use std::sync::Arc;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_pointer::PointerManager;
use super::pointer_codec::MINI_SIZE;
use super::{ApiResult, Loader};
use crate::gui::assets::rgba_to_argb;
use crate::gui::pointer::{PointerImage, PointerShape};
use crate::gui::surface::{resample_argb, HostImage, Surface};

/// White, as a pel of a bitmap's surface.
const RGB_WHITE: u32 = 0x00FF_FFFF;
const OPAQUE: u32 = 0xFF00_0000;
/// How many times wider than the pointer the larger picture kept beside it
/// is at most, so that 16384 pointers have a bound (Warpine's own).
const HI_SCALE: u32 = 4;
/// The words of a `POINTERINFO`.
const INFO_WORDS: usize = 7;

/// The picture behind `shape`: its own, or the system pointer's.
pub(super) fn shape_image(shape: &PointerShape) -> Option<Arc<PointerImage>> {
    match shape {
        PointerShape::Image(img) => Some(Arc::clone(img)),
        PointerShape::System(s) => crate::gui::assets::pointer(*s),
    }
}

/// `argb` (`w` × `h`, top row first) as a pointer's picture `side` pels a
/// side, its hot spot `(hx, hy)` counted from the bottom left of the
/// picture given.
fn stretched(argb: Vec<u32>, (w, h): (u32, u32), side: u32, (hx, hy): (i32, i32)) -> PointerImage {
    let fits = (w, h) == (side, side);
    let pels = if fits { argb.clone() } else { resample_argb(&argb, (w as usize, h as usize), (side as usize, side as usize)) };
    // A pel is there or not: half covered counts as there.
    let rgba = pels.iter().flat_map(|&p| if p >> 24 >= 0x80 { [(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xFF] } else { [0; 4] }).collect();
    let hot = |v: i32, n: u32| (i64::from(v) * i64::from(side) / i64::from(n)).clamp(0, i64::from(side) - 1) as i32;
    let hi = (w > side && h > side).then(|| {
        let (hw, hh) = (w.min(HI_SCALE * side), h.min(HI_SCALE * side));
        let argb = if (hw, hh) == (w, h) { argb } else { resample_argb(&argb, (w as usize, h as usize), (hw as usize, hh as usize)) };
        Arc::new(HostImage { w: hw, h: hh, argb })
    });
    PointerImage { width: side, height: side, hot_x: hot(hx, w), hot_y: side as i32 - 1 - hot(hy, h), rgba, hi }
}

/// The masks of `img` as `WinCreatePointer` takes them (the AND mask above
/// the XOR mask), and its colours when it has other ones than black and
/// white.
fn bitmaps_of(img: &PointerImage) -> (Surface, Option<Surface>) {
    let (w, h) = (img.width, img.height);
    let pels = rgba_to_argb(&img.rgba);
    let there = |p: u32| p >> 24 != 0;
    let coloured = pels.iter().any(|&p| there(p) && !matches!(p & RGB_WHITE, 0 | RGB_WHITE));
    let mut masks = Surface::new(w, 2 * h);
    let (and, xor) = masks.buffer.split_at_mut((w * h) as usize);
    for ((a, x), &p) in and.iter_mut().zip(xor).zip(&pels) {
        *a = if there(p) { 0 } else { RGB_WHITE };
        *x = if there(p) && !coloured { p & RGB_WHITE } else { 0 };
    }
    let colours = coloured.then(|| {
        let mut s = Surface::new(w, h);
        for (c, &p) in s.buffer.iter_mut().zip(&pels) { *c = if there(p) { p & RGB_WHITE } else { 0 }; }
        s
    });
    (masks, colours)
}

impl Loader {
    /// A pointer from `POINTERINFO` `info` (fPointer, xHotspot, yHotspot,
    /// hbmPointer, hbmColor, hbmMiniPointer, hbmMiniColor): the masks'
    /// bitmap (white pels are 1 bits, unverified) and, when given, the
    /// colour bitmap of the same width and half the height.
    pub(super) fn create_pointer_from(&self, tid: u32, info: [u32; INFO_WORDS]) -> ApiResult {
        let hot = (info[1] as i32, info[2] as i32);
        let (image, size) = match self.pointer_from_bitmaps(info[3], info[4], hot, POINTER_SIZE) {
            Ok(i) => i,
            Err(e) => return self.pm_fail(tid, e),
        };
        // The mini icon from hbmMiniPointer / hbmMiniColor, when given
        // (drawn by WinDrawPointer's DP_MINI). The hot spot is the
        // pointer's, scaled to it (unverified: POINTERINFO has one).
        let mini = match info[5] {
            0 => None,
            hbm => {
                let half = |v: i32, n: u32| v.saturating_mul(MINI_SIZE as i32) / n.max(1) as i32;
                match self.pointer_from_bitmaps(hbm, info[6], (half(hot.0, size.0), half(hot.1, size.1)), MINI_SIZE) {
                    Ok((m, _)) => Some(m),
                    Err(e) => return self.pm_fail(tid, e),
                }
            }
        };
        let mut mgr = self.shared.pointers.lock_or_recover();
        let Some(hptr) = mgr.create_with_mini(PointerShape::Image(Arc::new(image)), mini, tid) else {
            drop(mgr);
            return self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY);
        };
        if info[0] == 0 { mgr.mark_icon(hptr); }
        ApiResult::Normal(hptr)
    }

    /// The picture, `side` pels a side, of mask bitmap `mask_hbm` (the AND
    /// mask above the XOR mask, twice the picture's height) and colour
    /// bitmap `color_hbm` (0 for none), with the size it had; the PM error
    /// when a bitmap is missing or its size does not fit.
    fn pointer_from_bitmaps(&self, mask_hbm: u32, color_hbm: u32, hot: (i32, i32), side: u32) -> Result<(PointerImage, (u32, u32)), u32> {
        let pels = |hbm: u32| -> Option<(u32, u32, Vec<u32>)> {
            let wm = self.shared.window_mgr.lock_or_recover();
            let s = wm.bitmaps.get(&hbm)?.surface.lock_or_recover();
            Some((s.width, s.height, s.buffer.clone()))
        };
        let (w, h2, mask) = pels(mask_hbm).ok_or(PMERR_INV_HBITMAP)?;
        let h = h2 / 2;
        if w == 0 || h == 0 || h2 % 2 != 0 { return Err(PMERR_INVALID_PARAMETERS); }
        let color = match color_hbm {
            0 => None,
            hbm => match pels(hbm) {
                Some((cw, ch, c)) if (cw, ch) == (w, h) => Some(c),
                _ => return Err(PMERR_INV_HBITMAP),
            },
        };
        let half = w as usize * h as usize;
        let argb = (0..half).map(|at| {
            let (and, xor) = (mask[at] & RGB_WHITE != 0, mask[half + at] & RGB_WHITE != 0);
            match (and, xor) {
                (true, false) => 0,
                // An inverted pel: black (a host cursor cannot invert).
                (true, true) => OPAQUE,
                (false, _) => OPAQUE | match &color { Some(c) => c[at] & RGB_WHITE, None if xor => RGB_WHITE, None => 0 },
            }
        }).collect();
        Ok((stretched(argb, (w, h), side, hot), (w, h)))
    }

    /// `WinQueryPointerInfo(hptr, pptri)`.
    pub(super) fn win_query_pointer_info(&self, tid: u32, hptr: u32, out: GuestPtr) -> ApiResult {
        let mut mgr = self.shared.pointers.lock_or_recover();
        let Some(shape) = mgr.drawn_shape(hptr) else {
            drop(mgr);
            return self.pm_fail(tid, PMERR_INVALID_HPTR);
        };
        let image = shape_image(&shape);
        let hot = image.as_ref().map_or((0, 0), |i| (i.hot_x, i.height as i32 - 1 - i.hot_y));
        let bitmaps = image.map_or([0; 4], |i| self.pointer_bitmaps(&mut mgr, hptr, &i));
        let head = [u32::from(!mgr.is_icon(hptr)), hot.0 as u32, hot.1 as u32];
        drop(mgr);
        let bytes: Vec<u8> = head.iter().chain(&bitmaps).flat_map(|v| v.to_le_bytes()).collect();
        ApiResult::Normal(self.write_bytes_at(out, &bytes).is_some() as u32)
    }

    /// The bitmaps of pointer `hptr` (its masks, its colours, the mini
    /// icon's two): those given out before while they are there, else new
    /// ones; 0 for one it has not, or without room.
    fn pointer_bitmaps(&self, mgr: &mut PointerManager, hptr: u32, image: &PointerImage) -> [u32; 4] {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let given = mgr.bitmaps(hptr);
        if let Some(b) = given && b.iter().all(|h| *h == 0 || wm.bitmaps.contains_key(h)) { return b; }
        // The program deleted one of them: all of them anew.
        for h in given.into_iter().flatten() { wm.delete_bitmap(h); }
        let mut make = |s: Surface, bits: u16| if wm.bitmap_room(s.width, s.height) { wm.create_bitmap(s, bits, 1) } else { 0 };
        let mut both = |img: &PointerImage| {
            let (masks, colours) = bitmaps_of(img);
            [make(masks, 1), colours.map_or(0, |c| make(c, 24))]
        };
        let ([a, b], [c, d]) = (both(image), mgr.mini(hptr).map_or([0; 2], |m| both(&m)));
        drop(wm);
        mgr.set_bitmaps(hptr, [a, b, c, d]);
        [a, b, c, d]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: u32 = 0x2000;

    /// A bitmap of `w` × `h` pels in `color`.
    fn bitmap(l: &Loader, w: u32, h: u32, color: u32) -> u32 {
        let mut s = Surface::new(w, h);
        s.buffer.fill(color);
        l.shared.window_mgr.lock_or_recover().create_bitmap(s, 24, 1)
    }

    fn value(r: ApiResult) -> u32 {
        match r { ApiResult::Normal(v) => v, _ => panic!("no value") }
    }

    fn info(l: &Loader, hptr: u32) -> [u32; INFO_WORDS] {
        assert_eq!(value(l.win_query_pointer_info(0, hptr, GuestPtr::narrow(INFO))), 1);
        std::array::from_fn(|k| l.guest_read::<u32>(INFO + 4 * k as u32).unwrap())
    }

    /// A pointer is stretched to the system's size, its hot spot with it,
    /// and keeps its picture when the program deletes its bitmaps.
    #[test]
    fn a_pointer_is_stretched_and_keeps_its_picture() {
        let l = Loader::new_mock();
        for (w, h) in [(16, 16), (64, 64), (300, 300)] {
            let (masks, red) = (bitmap(&l, w, 2 * h, 0), bitmap(&l, w, h, 0x00FF_0000));
            let hptr = value(l.create_pointer_from(0, [1, w / 4, h / 2, masks, red, 0, 0]));
            for b in [masks, red] { assert!(l.shared.window_mgr.lock_or_recover().delete_bitmap(b)); }
            let i = info(&l, hptr);
            assert_eq!(i[..3], [1, POINTER_SIZE / 4, POINTER_SIZE / 2], "{w} x {h}");
            let wm = l.shared.window_mgr.lock_or_recover();
            let (m, c) = (wm.bitmaps[&i[3]].surface.lock_or_recover(), wm.bitmaps[&i[4]].surface.lock_or_recover());
            assert_eq!((m.width, m.height, c.width, c.height), (POINTER_SIZE, 2 * POINTER_SIZE, POINTER_SIZE, POINTER_SIZE));
            assert!(m.buffer.iter().all(|&p| p & RGB_WHITE == 0), "every pel is there");
            assert!(c.buffer.iter().all(|&p| p & RGB_WHITE == 0x00FF_0000));
            assert_eq!(i[5..], [0, 0]);
            drop((m, c));
            drop(wm);
            // The larger picture is kept, but not a huge one.
            let shape = l.shared.pointers.lock_or_recover().shape(hptr).unwrap();
            let hi = shape_image(&shape).unwrap().hi.as_ref().map(|hi| (hi.w, hi.h));
            assert_eq!(hi, (w > POINTER_SIZE).then_some((w.min(128), h.min(128))));
        }
    }

    /// The bitmaps a query gives make the same pointer again; they are the
    /// same ones at the next query, new ones when the program deleted them,
    /// and go with the pointer.
    #[test]
    fn the_bitmaps_of_a_pointer_are_its_own() {
        let l = Loader::new_mock();
        let hptr = value(l.win_query_sys_pointer(0, HWND_DESKTOP, SPTR_ARROW, true));
        let i = info(&l, hptr);
        assert!(i[0] == 1 && i[3] != 0);
        assert_eq!(info(&l, hptr), i);
        let again = value(l.create_pointer_from(0, i));
        let rgba = |h: u32| shape_image(&l.shared.pointers.lock_or_recover().drawn_shape(h).unwrap()).unwrap().rgba.clone();
        let flat = |v: Vec<u8>| v.chunks(4).map(|p| if p[3] == 0 { 0 } else { u32::from_be_bytes([0, p[0], p[1], p[2]]) | OPAQUE }).collect::<Vec<_>>();
        assert_eq!(flat(rgba(again)), flat(rgba(hptr)));
        assert!(l.shared.window_mgr.lock_or_recover().delete_bitmap(i[3]));
        let j = info(&l, hptr);
        assert_ne!(j[3], i[3]);
        let there = |b: u32| l.shared.window_mgr.lock_or_recover().bitmaps.contains_key(&b);
        assert!(there(j[3]));
        assert_eq!(value(l.win_destroy_pointer(0, hptr)), 1);
        assert!(!there(j[3]) && (j[4] == 0 || !there(j[4])));
        // The system's file icon is an icon, copied or not.
        for copy in [false, true] {
            let h = value(l.win_query_sys_pointer(0, HWND_DESKTOP, SPTR_FILE, copy));
            assert_eq!(info(&l, h)[0], 0, "copy {copy}");
        }
    }
}
