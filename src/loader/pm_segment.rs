// SPDX-License-Identifier: GPL-3.0-or-later
//
// GPI segments, retained drawing (ADR-0201; the IBM *GPI Guide*'s
// "Segments" and the PM Reference's calls, `<pmgpi.h>`'s prototypes and
// `DM_*` values): `GpiSetDrawingMode` (522) / `GpiQueryDrawingMode` (447),
// `GpiOpenSegment` (408) / `GpiCloseSegment` (361), `GpiDrawSegment`
// (383), `GpiDrawChain` (380), `GpiDeleteSegment` (376) /
// `GpiDeleteSegments` (377) and `GpiQuerySegmentNames` (483).
//
// A normal presentation space (`GpiCreatePS` without `GPIT_MICRO`; a
// cached one is a micro PS) keeps, for each segment,
// the device-level drawing operations its primitives made while the
// segment was open and the drawing mode retained them (`DM_RETAIN`: kept,
// not drawn; `DM_DRAWANDRETAIN`: both; `DM_DRAW`: drawn only). Drawing a
// segment replays them into the PS's current target, clipped as it is
// now; the chain is the segments in the order they were first opened.
// What is kept is what the primitives drew, not the calls: a later change
// of attributes or transforms does not change a kept segment (Warpine's
// own model, unverified: PM keeps the orders and draws them with the
// current transforms). Segment attributes, tags, correlation, editing
// and the segment transforms are not built (doc/TODOs.md).

use super::constants::*;
use super::mutex_ext::MutexExt;
use crate::gui::region::{RRect, Region, SetOp};
use crate::gui::surface::DrawOp;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Most drawing operations one presentation space keeps in its segments
/// (Warpine's own bound, unverified): past it segments keep no more,
/// silently (the drawing itself goes on as the mode says).
pub const MAX_KEPT_OPS: usize = 65_536;
/// Most segments one presentation space holds (Warpine's bound).
pub const MAX_SEGMENTS: usize = 4096;
/// Most bytes the kept operations of one presentation space hold
/// (Warpine's bound; a kept blit holds its source's pels: code review
/// 2026-12-16).
pub const MAX_KEPT_BYTES: usize = 64 << 20;
/// Most bytes the kept operations of all its presentation spaces hold in a
/// process (Warpine's bound; code review 2026-12-17: 130 full ones reached
/// the session's memory limit).
pub const MAX_PROCESS_KEPT_BYTES: usize = 256 << 20;

/// What every [`KeptBytes`] of this process counts.
#[cfg(not(test))]
static PROCESS_KEPT: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    /// Under test, each test's thread counts on its own: unit tests run
    /// side by side in one process, and one filling the process's bound
    /// (`the_process_bound_is_shared_and_given_back`) made the others'
    /// kept operations refused.
    static PROCESS_KEPT: AtomicUsize = const { AtomicUsize::new(0) };
}

/// `f` over the process's count ([`PROCESS_KEPT`]).
fn process_kept<R>(f: impl FnOnce(&AtomicUsize) -> R) -> R {
    #[cfg(not(test))]
    { f(&PROCESS_KEPT) }
    #[cfg(test)]
    { PROCESS_KEPT.with(f) }
}

/// A presentation space's share of [`MAX_PROCESS_KEPT_BYTES`], given back
/// when it goes.
#[derive(Debug, Default)]
pub struct KeptBytes(usize);

impl KeptBytes {
    pub fn get(&self) -> usize { self.0 }
    /// `more` bytes taken, unless the space's or the process's bound is
    /// passed.
    fn take(&mut self, more: usize) -> bool {
        if self.0.saturating_add(more) > MAX_KEPT_BYTES { return false; }
        let fits = |all: usize| all.checked_add(more).filter(|&n| n <= MAX_PROCESS_KEPT_BYTES);
        if process_kept(|c| c.try_update(Ordering::Relaxed, Ordering::Relaxed, fits)).is_err() { return false; }
        self.0 += more;
        true
    }
    /// Down to `bytes` (never more than it has).
    fn shrink_to(&mut self, bytes: usize) {
        let bytes = bytes.min(self.0);
        let less = self.0 - bytes;
        // Saturating: under test a space dropped on another thread than
        // its own gives back to that thread's count.
        let _ = process_kept(|c| c.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_sub(less))));
        self.0 = bytes;
    }
}

impl Clone for KeptBytes {
    fn clone(&self) -> Self {
        process_kept(|c| c.fetch_add(self.0, Ordering::Relaxed));
        KeptBytes(self.0)
    }
}

impl Drop for KeptBytes {
    fn drop(&mut self) { self.shrink_to(0); }
}

/// About how many bytes `op` holds, itself and what it points to (shared
/// host images not counted).
pub fn op_bytes(op: &DrawOp) -> usize {
    use std::mem::size_of;
    let heap = match op {
        DrawOp::Text { text, .. } | DrawOp::TextFont { text, .. } => text.len(),
        DrawOp::GlyphRun { glyphs, .. } => glyphs.len() * size_of::<(char, i32, i32)>(),
        DrawOp::Shape { points, .. } => points.len() * size_of::<(i32, i32)>(),
        DrawOp::Fine { shape, points } => op_bytes(shape)
            + points.iter().map(|p| p.len() * size_of::<(f32, f32)>()).sum::<usize>(),
        DrawOp::Figures { figures, .. } => figures.iter().map(|(p, _)| p.len() * size_of::<(i32, i32)>()).sum(),
        DrawOp::Blit { src, .. } => src.as_ref().map_or(0, |v| v.len() * size_of::<Option<u32>>()),
        DrawOp::BlitAlpha { argb, .. } => argb.len() * size_of::<u32>(),
        _ => 0,
    };
    size_of::<DrawOp>() + heap
}

/// `<pmerr.h>`'s segment errors.
pub const PMERR_ALREADY_IN_SEG: u32 = 0x2004;
pub const PMERR_CALLED_SEG_IS_CURRENT: u32 = 0x200E;
pub const PMERR_INV_DRAWING_MODE: u32 = 0x2065;
pub const PMERR_INV_IN_SEG: u32 = 0x208D;
pub const PMERR_INV_MICROPS_FUNCTION: u32 = 0x20A1;
pub const PMERR_INV_SEG_NAME: u32 = 0x20C8;
pub const PMERR_NOT_IN_SEG: u32 = 0x20E3;
pub const PMERR_SEG_NOT_FOUND: u32 = 0x2100;
/// `GpiQueryDrawingMode`'s failure (`DM_ERROR`).
const DM_ERROR: u32 = 0;
/// `GpiQuerySegmentNames`' failure.
const GPI_ALTERROR_U32: u32 = GPI_ALTERROR as u32;

/// A segment: its name and what was drawn into it.
#[derive(Clone, Debug, Default)]
pub struct Segment {
    pub id: u32,
    pub ops: Vec<KeptOp>,
}

/// A kept operation, with the rectangle a `CHS_CLIP` string is clipped to
/// beside the presentation space's own clip when it is drawn.
#[derive(Clone, Debug)]
pub struct KeptOp {
    pub op: DrawOp,
    pub rect: Option<RRect>,
}

/// A presentation space's retained drawing.
#[derive(Clone, Debug)]
pub struct Segments {
    /// `DM_DRAW`, `DM_RETAIN` or `DM_DRAWANDRETAIN`.
    pub mode: u32,
    /// In chain order.
    pub list: Vec<Segment>,
    /// The open segment's name.
    pub open: Option<u32>,
    /// Operations kept in every segment.
    pub kept: usize,
    /// Their bytes ([`op_bytes`]).
    pub kept_bytes: KeptBytes,
}

impl Default for Segments {
    fn default() -> Self {
        Segments { mode: DM_DRAW, list: Vec::new(), open: None, kept: 0, kept_bytes: KeptBytes::default() }
    }
}

impl Segments {
    /// Whether drawing is kept in the open segment, and whether it is
    /// drawn. Outside a segment it is drawn and not kept, in every mode
    /// (unverified).
    pub fn modes(&self) -> (bool, bool) {
        if self.open.is_none() { return (false, true); }
        (self.mode != DM_DRAW, self.mode != DM_RETAIN)
    }

    /// Keep `op` in the open segment, within [`MAX_KEPT_OPS`] and
    /// [`MAX_KEPT_BYTES`].
    pub fn keep(&mut self, op: &DrawOp, rect: Option<RRect>) {
        let Some(id) = self.open else { return };
        if self.kept >= MAX_KEPT_OPS { return; }
        if let Some(s) = self.list.iter_mut().find(|s| s.id == id) && self.kept_bytes.take(op_bytes(op)) {
            s.ops.push(KeptOp { op: op.clone(), rect });
            self.kept += 1;
        }
    }

    /// Count the kept operations and their bytes again.
    fn recount(&mut self) {
        self.kept = self.list.iter().map(|s| s.ops.len()).sum();
        self.kept_bytes.shrink_to(self.list.iter().flat_map(|s| &s.ops).map(|k| op_bytes(&k.op)).sum());
    }

    /// Open segment `id`: one of that name is emptied and keeps its place
    /// in the chain, otherwise it is added at the chain's end.
    pub fn open(&mut self, id: u32) -> Result<(), u32> {
        if id == 0 { return Err(PMERR_INV_SEG_NAME); }
        if self.open.is_some() { return Err(PMERR_ALREADY_IN_SEG); }
        let full = self.list.len() >= MAX_SEGMENTS;
        match self.list.iter_mut().find(|s| s.id == id) {
            Some(s) => s.ops.clear(),
            None if full => return Err(PMERR_INV_SEG_NAME),
            None => self.list.push(Segment { id, ops: Vec::new() }),
        }
        self.recount();
        self.open = Some(id);
        Ok(())
    }

    /// Delete the segments named `first` ..= `last`; the open one may not be.
    pub fn delete(&mut self, first: u32, last: u32) -> Result<(), u32> {
        if first == 0 || last < first { return Err(PMERR_INV_SEG_NAME); }
        if self.open.is_some_and(|o| (first..=last).contains(&o)) { return Err(PMERR_CALLED_SEG_IS_CURRENT); }
        self.list.retain(|s| !(first..=last).contains(&s.id));
        self.recount();
        Ok(())
    }

    /// The names of the segments in `first` ..= `last`, in chain order.
    pub fn names(&self, first: u32, last: u32) -> Vec<u32> {
        self.list.iter().map(|s| s.id).filter(|id| (first..=last).contains(id)).collect()
    }
}

/// The part of `clip` (all, without one) inside `rect`.
pub(super) fn clip_to(rect: RRect, clip: Option<&Region>) -> Option<Arc<Region>> {
    let r = Region::rect(rect);
    Some(Arc::new(match clip {
        Some(c) => Region::combine(&r, c, SetOp::And).unwrap_or_else(Region::empty),
        None => r,
    }))
}

impl super::Loader {
    /// The segment calls; `None` for other ordinals.
    pub(super) fn handle_segment_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            522 => {
                // GpiSetDrawingMode(HPS hps, LONG lMode) → BOOL
                let mode = arg(8);
                if !(DM_DRAW..=DM_DRAWANDRETAIN).contains(&mode) {
                    return Some(self.pm_fail_value(tid, PMERR_INV_DRAWING_MODE, GPI_ERROR));
                }
                self.with_segments(tid, arg(4), GPI_ERROR, |s| { s.mode = mode; Ok(GPI_OK) })
            }
            447 => {
                // GpiQueryDrawingMode(HPS hps) → LONG
                self.with_segments(tid, arg(4), DM_ERROR, |s| Ok(s.mode))
            }
            408 => {
                // GpiOpenSegment(HPS hps, LONG lSegment) → BOOL
                let id = arg(8);
                self.with_segments(tid, arg(4), GPI_ERROR, |s| s.open(id).map(|()| GPI_OK))
            }
            361 => {
                // GpiCloseSegment(HPS hps) → BOOL
                self.with_segments(tid, arg(4), GPI_ERROR, |s| s.open.take().map(|_| GPI_OK).ok_or(PMERR_NOT_IN_SEG))
            }
            376 => {
                // GpiDeleteSegment(HPS hps, LONG lSegid) → BOOL
                let id = arg(8);
                self.with_segments(tid, arg(4), GPI_ERROR, |s| s.delete(id, id).map(|()| GPI_OK))
            }
            377 => {
                // GpiDeleteSegments(HPS hps, LONG lFirstSegment, LONG lLastSegment) → BOOL
                let (first, last) = (arg(8), arg(12));
                self.with_segments(tid, arg(4), GPI_ERROR, |s| s.delete(first, last).map(|()| GPI_OK))
            }
            383 => {
                // GpiDrawSegment(HPS hps, LONG lSegment) → BOOL
                self.gpi_draw_segments(tid, arg(4), Some(arg(8)))
            }
            380 => {
                // GpiDrawChain(HPS hps) → BOOL
                self.gpi_draw_segments(tid, arg(4), None)
            }
            483 => {
                // GpiQuerySegmentNames(HPS hps, LONG lFirstSegid, LONG lLastSegid, LONG lMax, PLONG alSegid) → LONG
                let (hps, first, last, max, out) = (arg(4), arg(8), arg(12), arg(16), arg(20));
                let names = match self.with_segments_ok(hps, |s| Ok(s.names(first, last))) {
                    Ok(names) => names,
                    Err(code) => return Some(self.pm_fail_value(tid, code, GPI_ALTERROR_U32)),
                };
                // A negative lMax asks for none.
                let n = names.len().min(usize::try_from(max as i32).unwrap_or(0));
                for (i, id) in names.iter().take(n).enumerate() {
                    let at = out.wrapping_add(4 * i as u32);
                    if self.guest_write::<u32>(at, *id).is_none() {
                        return Some(self.pm_fail_value(tid, PMERR_INVALID_PARAMETERS, GPI_ALTERROR_U32));
                    }
                }
                n as u32
            }
            _ => return None,
        })
    }

    /// `f` on `hps`'s segments: `fail` with an error recorded for an
    /// unknown PS, a micro PS (`PMERR_INV_MICROPS_FUNCTION`) or `f`'s error.
    fn with_segments(&self, tid: u32, hps: u32, fail: u32, f: impl FnOnce(&mut Segments) -> Result<u32, u32>) -> u32 {
        match self.with_segments_ok(hps, f) {
            Ok(v) => v,
            Err(code) => self.pm_fail_value(tid, code, fail),
        }
    }

    fn with_segments_ok<T>(&self, hps: u32, f: impl FnOnce(&mut Segments) -> Result<T, u32>) -> Result<T, u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { return Err(PMERR_INV_HPS) };
        // A micro PS: one created so, or a cached one (`WinGetPS`,
        // `WinBeginPaint`), which the GPI Guide calls micro-PSs.
        let micro = ps.coords.options & GPIT_MICRO != 0 || ps.origin != super::pm_types::PsOrigin::Created;
        if micro { return Err(PMERR_INV_MICROPS_FUNCTION); }
        f(&mut ps.segments)
    }

    /// GpiDrawSegment (`id`) / GpiDrawChain (`None`): replay the kept
    /// operations into the PS's current target and clip. Not while a
    /// segment is open (`PMERR_INV_IN_SEG`, unverified).
    fn gpi_draw_segments(&self, tid: u32, hps: u32, id: Option<u32>) -> u32 {
        let ops = self.with_segments_ok(hps, |s| {
            if s.open.is_some() { return Err(PMERR_INV_IN_SEG); }
            match id {
                Some(id) => s.list.iter().find(|x| x.id == id).map(|x| x.ops.clone()).ok_or(PMERR_SEG_NOT_FOUND),
                None => Ok(s.list.iter().flat_map(|x| x.ops.iter().cloned()).collect()),
            }
        });
        let ops = match ops {
            Ok(o) => o,
            Err(code) => return self.pm_fail_value(tid, code, GPI_ERROR),
        };
        let Some(t) = self.ps_target(hps) else { return self.pm_fail_value(tid, PMERR_INV_HPS, GPI_ERROR) };
        for k in ops {
            let clip = match k.rect {
                Some(r) => clip_to(r, t.clip.as_deref()),
                None => t.clip.clone(),
            };
            self.draw_clipped(t.target, k.op, clip.as_deref());
        }
        GPI_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(x: i32) -> DrawOp {
        DrawOp::Box { x1: x, y1: 0, x2: x, y2: 0, color: 0, fill: true, mix: crate::gui::surface::Mix::Overpaint }
    }

    #[test]
    fn segments_keep_by_mode_and_reopen_in_place() {
        let mut s = Segments::default();
        assert_eq!(s.modes(), (false, true), "outside a segment: drawn");
        assert_eq!(s.open(0), Err(PMERR_INV_SEG_NAME));
        s.open(1).unwrap();
        assert_eq!(s.modes(), (false, true), "DM_DRAW keeps nothing");
        assert_eq!(s.open(2), Err(PMERR_ALREADY_IN_SEG));
        s.mode = DM_RETAIN;
        assert_eq!(s.modes(), (true, false));
        s.keep(&op(1), None);
        s.open = None;
        s.mode = DM_DRAWANDRETAIN;
        s.open(2).unwrap();
        assert_eq!(s.modes(), (true, true));
        s.keep(&op(2), None);
        s.keep(&op(3), None);
        s.open = None;
        assert_eq!((s.names(1, 9), s.kept), (vec![1, 2], 3));
        // Opened again: emptied, its place kept.
        s.open(1).unwrap();
        assert!(s.list[0].ops.is_empty());
        assert_eq!(s.delete(1, 1), Err(PMERR_CALLED_SEG_IS_CURRENT));
        s.open = None;
        s.delete(1, 1).unwrap();
        assert_eq!((s.names(0, u32::MAX), s.kept), (vec![2], 2));
        assert_eq!(s.delete(3, 2), Err(PMERR_INV_SEG_NAME));
    }

    #[test]
    fn kept_operations_are_bounded() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        s.open(1).unwrap();
        for i in 0..MAX_KEPT_OPS + 10 { s.keep(&op(i as i32), None); }
        assert_eq!((s.kept, s.list[0].ops.len()), (MAX_KEPT_OPS, MAX_KEPT_OPS));
        // Bytes too: a big blit's pels count.
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        s.open(1).unwrap();
        let blit = DrawOp::Blit { x: 0, y: 0, w: 1024, h: 1024, src: Some(vec![Some(0); 1024 * 1024]), rop: 0xCC,
                                  pattern: crate::gui::surface::Pattern::solid(0), hi_src: None };
        for _ in 0..100 { s.keep(&blit, None); }
        assert!(s.kept_bytes.get() <= MAX_KEPT_BYTES && s.kept == MAX_KEPT_BYTES / op_bytes(&blit), "{} kept", s.kept);
    }

    /// Code review 2026-12-17: the process's spaces share one bound, and
    /// each gives its part back when it goes. (Under test the count is the
    /// thread's, so the tests beside this one keep theirs.)
    #[test]
    fn the_process_bound_is_shared_and_given_back() {
        let mut all: Vec<KeptBytes> = Vec::new();
        let mut refused = false;
        for _ in 0..MAX_PROCESS_KEPT_BYTES / MAX_KEPT_BYTES + 1 {
            let mut k = KeptBytes::default();
            if !k.take(MAX_KEPT_BYTES) { refused = true; break; }
            assert!(!k.take(1), "one space's own bound");
            all.push(k);
        }
        assert!(refused, "the process's bound");
        assert!(process_kept(|c| c.load(Ordering::Relaxed)) <= MAX_PROCESS_KEPT_BYTES);
        drop(all);
        let mut k = KeptBytes::default();
        assert!(k.take(MAX_KEPT_BYTES / 2), "given back");
        k.shrink_to(10);
        assert_eq!(k.get(), 10);
    }

    #[test]
    fn a_kept_rectangle_narrows_the_clip_it_is_drawn_in() {
        let r = |x1, y1, w, h| RRect::new(x1, y1, w, h);
        let alone = clip_to(r(0, 0, 10, 10), None).unwrap();
        assert_eq!(alone.rects(crate::gui::region::RectOrder::LeftRightTopBottom), [r(0, 0, 10, 10)]);
        let both = clip_to(r(0, 0, 10, 10), Some(&Region::rect(r(5, 5, 20, 20)))).unwrap();
        assert_eq!(both.rects(crate::gui::region::RectOrder::LeftRightTopBottom), [r(5, 5, 10, 10)]);
        assert!(clip_to(r(0, 0, 4, 4), Some(&Region::rect(r(5, 5, 20, 20)))).unwrap().rects(crate::gui::region::RectOrder::LeftRightTopBottom).is_empty());
    }
}
