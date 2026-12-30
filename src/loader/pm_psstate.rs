// SPDX-License-Identifier: GPL-3.0-or-later

//! Presentation-space state (PMGPI): save / restore, reset, `GpiQueryPS` /
//! `GpiSetPS`. The attributes themselves are `pm_attrs.rs`'s.
//!
//! - `GpiSavePS` pushes a copy of the whole presentation-space state (every
//!   attribute, the current position, transforms, page viewport, viewing
//!   limits, graphics field, clip path, the selected clip region, colour
//!   table, logical fonts) and returns its depth (1 = the first save).
//!   Copying the whole `PresentationSpace` rather than a field list means
//!   attributes added later are saved too. Not saved: the window, device
//!   context, bitmap, creator and open area / path brackets.
//!   The clip region is saved as its handle *and* its contents: restoring
//!   puts the contents back into that handle, so the common Save →
//!   `GpiIntersectClipRectangle` → draw → Restore sequence gets its old
//!   clip back (the reference only says "references … must not be
//!   changed"; Warpine's choice); when that handle was destroyed or is
//!   now selected into another presentation space, into a new region. At most `MAX_SAVED_PS` levels
//!   (`PMERR_INSUFFICIENT_MEMORY` beyond, Warpine's bound).
//! - `GpiRestorePS(lPSid)`: a positive id is an absolute depth, a negative
//!   one counts back from the most recent (-1); 0 or a missing level fails
//!   with `PMERR_INV_ID`. The levels above the restored one are discarded
//!   and their clip regions destroyed, as is the clip region selected
//!   before the restore when nothing kept references it (unverified: the
//!   reference speaks of "clip regions selected into discarded
//!   presentation spaces").
//! - `GpiResetPS`: `GRES_ATTRS` resets the attributes, model transform,
//!   current position (0, 0), ends open area / path brackets, removes the
//!   clip path and viewing limits, closes the open segment;
//!   `GRES_SEGMENTS` also deletes the segments, destroys the clip region,
//!   and resets the default view matrix, viewing transform and graphics
//!   field, the modes, the draw controls and the `GpiSetDef*` defaults; `GRES_ALL` also deletes the logical fonts and resets the
//!   colour table (the *GPI Reference* wording).
//! - `GpiQueryPS` returns the options (`PU_*`, `GPIF_*`, `GPIT_*`,
//!   `GPIA_*`) and the page size; `GpiSetPS` changes units, format and size
//!   and resets the presentation space (`GRES_ALL`, or `GRES_SEGMENTS` with
//!   `PS_NORESET`); its codepage becomes the process codepage.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::PathState;
use super::pm_types::{PresentationSpace, WindowManager};
use super::pm_xform::{pels_per_unit, CoordState};
use super::Loader;
use crate::gui::region::Region;

/// Most states `GpiSavePS` keeps per presentation space.
pub const MAX_SAVED_PS: usize = 256;

/// A state saved by `GpiSavePS`.
#[derive(Clone)]
pub struct SavedPs {
    /// The presentation space as it was (empty brackets and stack).
    pub ps: PresentationSpace,
    /// The contents of its clip region (`ps.clip_region`) at that time.
    pub clip_region: Option<Arc<Region>>,
}

/// Whether `options` are ones `GpiCreatePS` takes: units, a format that is
/// (a micro presentation space has the default one alone), no mode, and a
/// micro presentation space associated.
pub(super) fn ps_options_ok(options: u32) -> bool {
    let micro = options & PS_TYPE == GPIT_MICRO;
    let format = options & PS_FORMAT;
    pels_per_unit(options & PS_UNITS).is_some() && matches!(format, GPIF_DEFAULT | GPIF_SHORT | GPIF_LONG) && options & PS_MODE == 0
        && !(micro && (options & PS_ASSOCIATE == 0 || format != GPIF_DEFAULT))
}

/// The reset level of `GpiResetPS` options (`GRES_*`, one of them).
fn reset_level(options: u32) -> Option<u32> {
    match options {
        GRES_ATTRS | GRES_SEGMENTS | GRES_ALL => Some(options),
        _ => None,
    }
}

impl WindowManager {
    /// Destroy the regions in `candidates` that `hps` no longer selects or
    /// keeps on its save stack.
    pub(super) fn drop_unused_clip_regions(&mut self, hps: u32, candidates: &[u32]) {
        let Some(ps) = self.ps_map.get(&hps) else { return };
        let in_use: Vec<u32> = std::iter::once(ps.clip_region)
            .chain(ps.saved.iter().map(|s| s.ps.clip_region)).collect();
        for &h in candidates {
            if h != 0 && !in_use.contains(&h) && self.clip_owner(h).is_none() {
                self.regions.remove(h);
            }
        }
    }
}

impl Loader {
    /// The PMGPI presentation-space state calls by ordinal; `None` for other
    /// ordinals.
    pub(super) fn handle_psstate_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            501 => {
                // GpiSavePS(HPS hps) → LONG
                self.gpi_save_ps(tid, arg(4))
            }
            499 => {
                // GpiRestorePS(HPS hps, LONG lPSid) → BOOL
                self.gpi_restore_ps(tid, arg(4), arg(8) as i32)
            }
            498 => {
                // GpiResetPS(HPS hps, ULONG flOptions) → BOOL
                let (hps, options) = (arg(4), arg(8));
                let Some(level) = reset_level(options) else { return Some(self.state_fail(tid, PMERR_INV_RESET_OPTIONS)) };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if !wm.ps_map.contains_key(&hps) { drop(wm); return Some(self.state_fail(tid, PMERR_INV_HPS)); }
                reset_ps(&mut wm, hps, level);
                1
            }
            471 => {
                // GpiQueryPS(HPS hps, PSIZEL psizlSize) → ULONG
                let (hps, psizl) = (arg(4), arg(8));
                let Some((options, size)) = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
                    .map(|ps| (ps.coords.options, ps.coords.page_size()))
                else { return Some(self.state_fail(tid, PMERR_INV_HPS)) };
                if psizl != 0 && (self.guest_write::<i32>(psizl, size.0).is_none()
                    || self.guest_write::<i32>(psizl.wrapping_add(4), size.1).is_none())
                {
                    return Some(self.state_fail(tid, PMERR_INVALID_PARAMETERS));
                }
                options
            }
            539 => {
                // GpiSetPS(HPS hps, PSIZEL psizlsize, ULONG flOptions) → BOOL
                self.gpi_set_ps(tid, arg(4), arg(8), arg(12))
            }
            _ => return None,
        })
    }

    /// Record `code` and return FALSE / `GPI_ERROR`.
    fn state_fail(&self, tid: u32, code: u32) -> u32 {
        self.pm_fail_value(tid, code, GPI_ERROR)
    }

    fn gpi_save_ps(&self, tid: u32, hps: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.state_fail(tid, PMERR_INV_HPS) };
        if !ps.segments.draws_alone() { drop(wm); return self.state_fail(tid, PMERR_NOT_IN_DRAW_MODE); }
        if ps.saved.len() >= MAX_SAVED_PS { drop(wm); return self.state_fail(tid, PMERR_INSUFFICIENT_MEMORY); }
        let clip_region = (ps.clip_region != 0).then(|| wm.regions.get(ps.clip_region).cloned()).flatten();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { drop(wm); return self.state_fail(tid, PMERR_INV_HPS) };
        // Copy without the stack, the brackets and the retained drawing
        // (up to 64 MB of it, and no part of what is saved: code review
        // 2026-12-17).
        let saved = std::mem::take(&mut ps.saved);
        let segments = std::mem::take(&mut ps.segments);
        let draw = std::mem::take(&mut ps.draw);
        let (area, path) = (ps.area.take(), ps.path.take());
        let snapshot = SavedPs { ps: ps.clone(), clip_region };
        (ps.saved, ps.area, ps.path, ps.segments, ps.draw) = (saved, area, path, segments, draw);
        ps.saved.push(snapshot);
        ps.saved.len() as u32
    }

    fn gpi_restore_ps(&self, tid: u32, hps: u32, id: i32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { drop(wm); return self.state_fail(tid, PMERR_INV_HPS) };
        if !ps.segments.draws_alone() { drop(wm); return self.state_fail(tid, PMERR_NOT_IN_DRAW_MODE); }
        let depth = ps.saved.len() as i64;
        let level = match id {
            0 => None,
            i if i > 0 => (i as i64 <= depth).then_some(i as i64),
            i => (depth + 1 + i as i64 >= 1).then_some(depth + 1 + i as i64),
        };
        let Some(level) = level else { drop(wm); return self.state_fail(tid, PMERR_INV_ID) };
        let index = (level - 1) as usize;
        // The restored level and the ones above it leave the stack.
        let mut popped: Vec<SavedPs> = ps.saved.drain(index..).collect();
        let SavedPs { ps: mut restored, clip_region } = popped.remove(0);
        let before = ps.clip_region;
        // Keep what is not part of the saved state.
        restored.hps = ps.hps;
        restored.hwnd = ps.hwnd;
        restored.hdc = ps.hdc;
        restored.bitmap = ps.bitmap;
        restored.origin = ps.origin;
        restored.area = ps.area.take();
        restored.path = ps.path.take();
        // The segments, the drawing mode, the draw controls and the
        // attribute mode.
        restored.segments = std::mem::take(&mut ps.segments);
        restored.draw = std::mem::take(&mut ps.draw);
        // The open segment's, or none outside one.
        restored.coords.viewing = ps.coords.viewing;
        restored.saved = std::mem::take(&mut ps.saved);
        *ps = restored;
        // Put the clip region's saved contents back (in its old handle, or
        // a new one when that was destroyed meanwhile or is now selected
        // into another presentation space: overwriting it would change that
        // one's clip, and two spaces would then share one region).
        let handle = ps.clip_region;
        if handle != 0 {
            let selected_elsewhere = wm.ps_map.values().any(|p| p.hps != hps && p.clip_region == handle);
            match clip_region {
                // Past the process's region bound it keeps the pels it has.
                Some(content) if wm.regions.get(handle).is_some() && !selected_elsewhere => {
                    let _ = wm.regions.set(handle, (*content).clone());
                }
                Some(content) => {
                    let h = wm.regions.create((*content).clone()).unwrap_or(0);
                    if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.clip_region = h; }
                }
                None => if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.clip_region = 0; },
            }
        }
        let mut discarded: Vec<u32> = popped.iter().map(|s| s.ps.clip_region).collect();
        discarded.push(before);
        wm.drop_unused_clip_regions(hps, &discarded);
        wm.refresh_clip(hps);
        1
    }

    fn gpi_set_ps(&self, tid: u32, hps: u32, psizl: u32, options: u32) -> u32 {
        let Some((cx, cy)) = self.read_pointl(psizl).filter(|&(cx, cy)| cx >= 0 && cy >= 0)
            else { return self.state_fail(tid, PMERR_INV_PS_SIZE) };
        let units = options & PS_UNITS;
        let format = options & PS_FORMAT;
        if pels_per_unit(units).is_none() || !matches!(format, GPIF_DEFAULT | GPIF_SHORT | GPIF_LONG) {
            return self.state_fail(tid, PMERR_INV_OR_INCOMPAT_OPTIONS);
        }
        let process_cp = self.shared.active_codepage.load(Ordering::Relaxed);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.state_fail(tid, PMERR_INV_HPS) };
        if ps.is_micro() && format != GPIF_DEFAULT { drop(wm); return self.state_fail(tid, PMERR_INV_OR_INCOMPAT_OPTIONS); }
        let printing = matches!(wm.dcs.get(&ps.hdc), Some(super::pm_types::DeviceContext::Printer(..) | super::pm_types::DeviceContext::Metafile(_)));
        if printing { drop(wm); return self.state_fail(tid, PMERR_INV_FOR_THIS_DC_TYPE); }
        // Type, mode and association stay; units and format change.
        let kept = ps.coords.options & (PS_TYPE | PS_MODE | PS_ASSOCIATE);
        reset_ps(&mut wm, hps, if options & PS_NORESET != 0 { GRES_SEGMENTS } else { GRES_ALL });
        if let Some(ps) = wm.ps_map.get_mut(&hps) {
            let limits = (ps.coords.viewing_limits, ps.coords.default_viewing_limits);
            ps.coords = CoordState::with_page(kept | units | format, (cx, cy));
            (ps.coords.viewing_limits, ps.coords.default_viewing_limits) = limits;
            ps.codepage = process_cp;
        }
        wm.refresh_clip(hps);
        1
    }

}

/// `GpiResetPS` at `level` (`GRES_*`) of an existing presentation space.
pub(super) fn reset_ps(wm: &mut WindowManager, hps: u32, level: u32) {
    let Some(ps) = wm.ps_map.get_mut(&hps) else { return };
    let fresh = PresentationSpace::fresh(ps.hps, ps.hwnd, ps.codepage, Arc::clone(&ps.sys_colors));
    let old = std::mem::replace(ps, fresh);
    // Never reset: the window, DC, bitmap, creator, save stack and page.
    ps.hdc = old.hdc;
    ps.bitmap = old.bitmap;
    ps.origin = old.origin;
    ps.saved = old.saved;
    // GRES_ATTRS restores the defaults, the others also reset those.
    if level == GRES_ATTRS {
        ps.attrs = old.attrs;
        ps.attrs.reset();
        ps.coords.default_viewing_limits = old.coords.default_viewing_limits;
        ps.coords.viewing_limits = old.coords.default_viewing_limits;
    }
    ps.coords.options = old.coords.options;
    ps.coords.page_size = old.coords.page_size;
    ps.coords.viewport = old.coords.viewport;
    // Open brackets end; a defined path stays (unverified).
    ps.path = old.path.filter(|p| !matches!(p, PathState::Open(_)));
    if level == GRES_ATTRS {
        ps.clip_region = old.clip_region;
        ps.coords.default_view = old.coords.default_view;
        ps.coords.viewing = old.coords.viewing;
        ps.coords.next_viewing = old.coords.next_viewing;
        ps.coords.graphics_field = old.coords.graphics_field;
    }
    if level != GRES_ALL {
        ps.color_table = old.color_table;
        ps.color_options = old.color_options;
        ps.rgb_mode = old.rgb_mode;
        ps.log_fonts = old.log_fonts;
        ps.bitmap_ids = old.bitmap_ids;
    }
    // GRES_ATTRS closes the open segment; GRES_SEGMENTS and GRES_ALL also
    // delete the kept ones and reset the modes and draw controls.
    if level == GRES_ATTRS {
        ps.segments = old.segments;
        if ps.segments.close().is_ok() { ps.coords.viewing = super::pm_xform::MatrixLf::IDENTITY; }
        ps.draw = old.draw;
        ps.draw.forget_preserved();
    } else {
        ps.segments = old.segments.emptied();
        ps.draw = old.draw.reset();
        wm.drop_unused_clip_regions(hps, &[old.clip_region]);
    }
    wm.refresh_clip(hps);
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_region::testing::*;

    // PMGPI ordinals (doc/os2_ordinals.md).
    const SAVE_PS: u32 = 501;
    const RESTORE_PS: u32 = 499;
    const RESET_PS: u32 = 498;
    const QUERY_PS: u32 = 471;
    const SET_PS: u32 = 539;
    const SET_COLOR: u32 = 517;
    const QUERY_COLOR: u32 = 437;
    const SET_MIX: u32 = 537;
    const QUERY_MIX: u32 = 467;
    const MOVE: u32 = 404;
    const QUERY_POS: u32 = 441;
    const SET_MODEL: u32 = 538;
    const QUERY_MODEL: u32 = 468;
    const INTERSECT_CLIP: u32 = 396;
    const QUERY_CLIP_BOX: u32 = 435;
    const QUERY_CLIP_REGION: u32 = 436;
    const SET_LINE_TYPE: u32 = 530;
    const QUERY_LINE_TYPE: u32 = 459;
    const BEGIN_AREA: u32 = 352;
    const QUERY_CP: u32 = 440;

    const PT: u32 = 0x5000;
    const MAT: u32 = 0x5200;
    const RC: u32 = 0x5300;
    const ONE: i32 = 0x1_0000;

    fn pos(l: &super::Loader, hps: u32) -> (i32, i32) {
        gpi(l, QUERY_POS, &[hps, PT]);
        (l.guest_read::<i32>(PT).unwrap(), l.guest_read::<i32>(PT + 4).unwrap())
    }

    #[test]
    fn save_and_restore_relative_and_absolute() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 1, "first level");
        gpi(&l, SET_COLOR, &[hps, CLR_BLUE]);
        put_points(&l, PT, &[(7, 8)]);
        gpi(&l, MOVE, &[hps, PT]);
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 2);
        gpi(&l, SET_COLOR, &[hps, CLR_GREEN]);
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 3);
        gpi(&l, SET_MIX, &[hps, FM_XOR]);
        // -1: the most recent.
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, -1i32 as u32]), 1);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_GREEN);
        assert_eq!(gpi(&l, QUERY_MIX, &[hps]), FM_DEFAULT);
        // Absolute 1 discards level 2 too.
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 1]), 1);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_RED);
        assert_eq!(pos(&l, hps), (0, 0));
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 1]), 0, "nothing left");
        assert_eq!(last_error(&l), PMERR_INV_ID);
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 1, "the stack is empty again");
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 0]), 0);
        assert_eq!(last_error(&l), PMERR_INV_ID);
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, -2i32 as u32]), 0, "only one level");
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 2]), 0);
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, -1i32 as u32]), 1);
        assert_eq!(gpi(&l, SAVE_PS, &[0xBAD]), 0);
        assert_eq!(last_error(&l), PMERR_INV_HPS);
    }

    #[test]
    fn save_restore_covers_transforms_and_bounds_the_stack() {
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 1);
        for (i, v) in [2 * ONE, 0, 0, 0, 2 * ONE, 0, 0, 0, 1].iter().enumerate() {
            l.guest_write::<i32>(MAT + 4 * i as u32, *v).unwrap();
        }
        gpi(&l, SET_MODEL, &[hps, 9, MAT, TRANSFORM_REPLACE]);
        gpi(&l, RESTORE_PS, &[hps, -1i32 as u32]);
        gpi(&l, QUERY_MODEL, &[hps, 1, MAT]);
        assert_eq!(l.guest_read::<i32>(MAT).unwrap(), ONE, "the model transform came back");
        for i in 0..super::MAX_SAVED_PS { assert_eq!(gpi(&l, SAVE_PS, &[hps]), i as u32 + 1); }
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 0);
        assert_eq!(last_error(&l), PMERR_INSUFFICIENT_MEMORY);
    }

    /// Save → intersect the clip → restore gives the old clip back, and a
    /// clip region created after the save is destroyed by the restore.
    #[test]
    fn restore_brings_back_the_clip_region() {
        let (l, _, hps) = setup();
        put_rects(&l, RC, &[(0, 0, 99, 49)]);
        assert_ne!(gpi(&l, INTERSECT_CLIP, &[hps, RC]), 0);
        let region = gpi(&l, QUERY_CLIP_REGION, &[hps]);
        assert_ne!(region, 0);
        gpi(&l, SAVE_PS, &[hps]);
        put_rects(&l, RC, &[(10, 10, 19, 19)]);
        gpi(&l, INTERSECT_CLIP, &[hps, RC]);
        gpi(&l, QUERY_CLIP_BOX, &[hps, RC]);
        assert_eq!(get_rect(&l, RC), (10, 10, 19, 19));
        gpi(&l, RESTORE_PS, &[hps, -1i32 as u32]);
        assert_eq!(gpi(&l, QUERY_CLIP_REGION, &[hps]), region, "the same handle");
        gpi(&l, QUERY_CLIP_BOX, &[hps, RC]);
        assert_eq!(get_rect(&l, RC), (0, 0, 99, 49), "with its old contents");

        // No clip region at save time: the one made afterwards goes away.
        let (l, _, hps) = setup();
        gpi(&l, SAVE_PS, &[hps]);
        put_rects(&l, RC, &[(10, 10, 19, 19)]);
        gpi(&l, INTERSECT_CLIP, &[hps, RC]);
        let made = gpi(&l, QUERY_CLIP_REGION, &[hps]);
        gpi(&l, RESTORE_PS, &[hps, 1]);
        assert_eq!(gpi(&l, QUERY_CLIP_REGION, &[hps]), 0);
        assert!(l.shared.window_mgr.lock_or_recover().regions.get(made).is_none(), "destroyed");
    }

    /// Code review 2026-12-04: a restore wrote the saved contents back into
    /// the old clip region handle even when the application had meanwhile
    /// selected that region into another presentation space, changing that
    /// one's clip and leaving both spaces sharing one region. It now gets a
    /// new region.
    #[test]
    fn restore_does_not_take_a_clip_region_another_ps_selected() {
        const SET_CLIP_REGION: u32 = 516;
        const OLD: u32 = 0x5400;
        let (l, hwnd, hps) = setup();
        let other = l.shared.window_mgr.lock_or_recover().create_ps(hwnd);
        put_rects(&l, RC, &[(0, 0, 99, 49)]);
        gpi(&l, INTERSECT_CLIP, &[hps, RC]);
        let region = gpi(&l, QUERY_CLIP_REGION, &[hps]);
        gpi(&l, SAVE_PS, &[hps]);
        // Deselect it (it is the application's again), give it to the other
        // presentation space and narrow that one's clip.
        gpi(&l, SET_CLIP_REGION, &[hps, 0, OLD]);
        assert_eq!(l.guest_read::<u32>(OLD).unwrap(), region);
        assert_ne!(gpi(&l, SET_CLIP_REGION, &[other, region, 0]), 0);
        put_rects(&l, RC, &[(5, 5, 14, 14)]);
        gpi(&l, INTERSECT_CLIP, &[other, RC]);
        assert_eq!(gpi(&l, QUERY_CLIP_REGION, &[other]), region, "narrowed in place");
        gpi(&l, RESTORE_PS, &[hps, -1i32 as u32]);
        let restored = gpi(&l, QUERY_CLIP_REGION, &[hps]);
        assert_ne!(restored, 0);
        assert_ne!(restored, region, "a new region, not the other space's");
        gpi(&l, QUERY_CLIP_BOX, &[hps, RC]);
        assert_eq!(get_rect(&l, RC), (0, 0, 99, 49), "with the saved contents");
        assert_eq!(gpi(&l, QUERY_CLIP_REGION, &[other]), region);
        gpi(&l, QUERY_CLIP_BOX, &[other, RC]);
        assert_eq!(get_rect(&l, RC), (5, 5, 14, 14), "the other space's clip is unchanged");
    }

    #[test]
    fn reset_levels() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        gpi(&l, SET_LINE_TYPE, &[hps, LINETYPE_DOT]);
        put_points(&l, PT, &[(5, 5)]);
        gpi(&l, MOVE, &[hps, PT]);
        for (i, v) in [3 * ONE].iter().enumerate() { l.guest_write::<i32>(MAT + 4 * i as u32, *v).unwrap(); }
        gpi(&l, SET_MODEL, &[hps, 1, MAT, TRANSFORM_REPLACE]);
        put_rects(&l, RC, &[(0, 0, 9, 9)]);
        gpi(&l, INTERSECT_CLIP, &[hps, RC]);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, 0]), 1);
        assert_eq!(gpi(&l, RESET_PS, &[hps, GRES_ATTRS]), 1);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_DEFAULT as u32);
        assert_eq!(gpi(&l, QUERY_LINE_TYPE, &[hps]), LINETYPE_DEFAULT);
        assert_eq!(pos(&l, hps), (0, 0));
        gpi(&l, QUERY_MODEL, &[hps, 1, MAT]);
        assert_eq!(l.guest_read::<i32>(MAT).unwrap(), ONE, "model transform reset");
        assert!(l.shared.window_mgr.lock_or_recover().ps_map[&hps].area.is_none(), "area ended");
        let region = gpi(&l, QUERY_CLIP_REGION, &[hps]);
        assert_ne!(region, 0, "GRES_ATTRS keeps the clip region");
        assert_eq!(gpi(&l, RESET_PS, &[hps, GRES_SEGMENTS]), 1);
        assert_eq!(gpi(&l, QUERY_CLIP_REGION, &[hps]), 0, "deselected");
        assert!(l.shared.window_mgr.lock_or_recover().regions.get(region).is_none(), "and destroyed");
        assert_eq!(gpi(&l, RESET_PS, &[hps, GRES_ALL]), 1);
        assert_eq!(gpi(&l, RESET_PS, &[hps, 3]), 0);
        assert_eq!(last_error(&l), PMERR_INV_RESET_OPTIONS);
        assert_eq!(gpi(&l, RESET_PS, &[0xBAD, GRES_ALL]), 0);
    }

    #[test]
    fn query_and_set_ps() {
        let (l, _, hps) = setup();
        let (dw, dh) = desktop_size();
        assert_eq!(gpi(&l, QUERY_PS, &[hps, PT]), PU_PELS);
        assert_eq!((l.guest_read::<i32>(PT).unwrap(), l.guest_read::<i32>(PT + 4).unwrap()), (dw as i32, dh as i32));
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        put_points(&l, PT, &[(2000, 1000)]);
        assert_eq!(gpi(&l, SET_PS, &[hps, PT, PU_LOMETRIC | GPIF_LONG]), 1);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_DEFAULT as u32, "reset");
        assert_eq!(gpi(&l, QUERY_PS, &[hps, PT]), PU_LOMETRIC | GPIF_LONG);
        assert_eq!(l.guest_read::<i32>(PT).unwrap(), 2000);
        assert_eq!(gpi(&l, QUERY_CP, &[hps]), 437, "the process codepage");
        put_points(&l, PT, &[(-1, 0)]);
        assert_eq!(gpi(&l, SET_PS, &[hps, PT, PU_PELS]), 0);
        assert_eq!(last_error(&l), PMERR_INV_PS_SIZE);
        put_points(&l, PT, &[(0, 0)]);
        assert_eq!(gpi(&l, SET_PS, &[hps, PT, 0x20]), 0);
        assert_eq!(last_error(&l), PMERR_INV_OR_INCOMPAT_OPTIONS);
        assert_eq!(gpi(&l, QUERY_PS, &[0xBAD, PT]), 0);
    }

    /// Code review 2026-12-17: the segments are no part of what GpiSavePS
    /// saves. A saved level holds no copy, and GpiRestorePS keeps what was
    /// drawn into them since.
    #[test]
    fn save_and_restore_leave_the_segments() {
        const SET_DRAWING_MODE: u32 = 522;
        const OPEN_SEGMENT: u32 = 408;
        const CLOSE_SEGMENT: u32 = 361;
        const BOX: u32 = 356;
        let (l, _, hps) = setup();
        l.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps).unwrap().origin = super::super::pm_types::PsOrigin::Created;
        let kept = |l: &super::Loader| {
            let wm = l.shared.window_mgr.lock_or_recover();
            let s = &wm.ps_map[&hps].segments;
            (s.bytes(), s.chain().len(), s.mode)
        };
        let draw_into = |id: u32| {
            assert_eq!(gpi(&l, OPEN_SEGMENT, &[hps, id]), 1);
            put_points(&l, PT, &[(20, 20)]);
            assert_eq!(gpi(&l, BOX, &[hps, 1, PT, 0, 0]), 1);
            assert_eq!(gpi(&l, CLOSE_SEGMENT, &[hps]), 1);
        };
        assert_eq!(gpi(&l, SET_DRAWING_MODE, &[hps, DM_RETAIN]), 1);
        draw_into(1);
        let one = kept(&l);
        assert!(one.0 > 0 && one.1 == 1, "{one:?}");
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 1);
        assert_eq!(kept(&l), one, "saving leaves them");
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let saved = &wm.ps_map[&hps].saved[0].ps.segments;
            assert!(saved.chain().is_empty() && saved.bytes() == 0, "no copy in the saved level");
        }
        draw_into(2);
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 1]), 1);
        assert_eq!(kept(&l), (2 * one.0, 2, DM_RETAIN), "what was drawn since stays");
    }
}
