// SPDX-License-Identifier: GPL-3.0-or-later

//! GPI segments (ADR-0250; the *GPI Guide*'s "Segments" and the *GPI
//! Reference*'s pages of the calls): opening, closing, deleting and drawing
//! them. What is kept is `pm_segstore.rs`'s, what an element does
//! `pm_element.rs`'s.
//!
//! A segment belongs to a normal presentation space (`GpiCreatePS` without
//! `GPIT_MICRO`); a cached one is a micro PS and has none.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::PathState;
use super::pm_error::error_id;
use super::pm_segstore::{Key, Opened, Segments};
use super::pm_types::PresentationSpace;
use super::pm_xform::MatrixLf;
use super::Loader;

/// `GpiQueryDrawingMode`'s failure (`DM_ERROR`).
const DM_ERROR: u32 = 0;
/// `GpiQuerySegmentNames`' failure.
const GPI_ALTERROR_U32: u32 = GPI_ALTERROR as u32;

impl PresentationSpace {
    /// Whether it is a micro PS: one created so, or a cached one
    /// (`WinGetPS`, `WinBeginPaint`), which the *GPI Guide* calls micro-PSs.
    pub fn is_micro(&self) -> bool {
        self.coords.options & GPIT_MICRO != 0 || self.origin != super::pm_types::PsOrigin::Created
    }

    /// Give up an area or path that is being built; the error that says so.
    fn end_brackets(&mut self) -> Option<u32> {
        let area = self.area.take().map(|_| PMERR_AREA_INCOMPLETE);
        let open = matches!(self.path, Some(PathState::Open(_)));
        if open { self.path = None; }
        area.or(open.then_some(PMERR_PATH_INCOMPLETE))
    }

    /// What happens when the drawing of a chained segment starts
    /// (*GpiOpenSegment*). With `ATTR_FASTCHAIN` (`fast`) a program may
    /// not depend on the attributes, and they are left alone; the model
    /// transform is then `model`, the drawing's, so that one segment's does
    /// not reach the next.
    fn start_root(&mut self, fast: bool, model: MatrixLf, viewing: MatrixLf) {
        if !fast {
            self.attrs.reset();
            self.current_pos = (0, 0);
            self.clip_path = None;
            self.coords.viewing_limits = self.coords.default_viewing_limits;
        }
        self.coords.model = if fast { model } else { MatrixLf::IDENTITY };
        self.coords.viewing = viewing;
    }
}

/// Which segments a call draws.
#[derive(Clone, Copy)]
enum Roots {
    Chain,
    One(u32),
}

impl Loader {
    /// The segment calls; `None` for other ordinals.
    pub(super) fn handle_segment_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let hps = arg(4);
        Some(match ordinal {
            522 => {
                // GpiSetDrawingMode(HPS hps, LONG lMode) → BOOL
                let mode = arg(8);
                if !(DM_DRAW..=DM_DRAWANDRETAIN).contains(&mode) {
                    return Some(self.pm_fail_value(tid, PMERR_INV_DRAWING_MODE, GPI_ERROR));
                }
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| {
                    ps.outside_segment()?;
                    ps.segments.mode = mode;
                    Ok(GPI_OK)
                })
            }
            447 => {
                // GpiQueryDrawingMode(HPS hps) → LONG
                self.with_normal_ps(tid, hps, DM_ERROR, |ps| Ok(ps.segments.mode))
            }
            408 => {
                // GpiOpenSegment(HPS hps, LONG lSegment) → BOOL
                self.gpi_open_segment(tid, hps, arg(8))
            }
            361 => {
                // GpiCloseSegment(HPS hps) → BOOL
                self.gpi_close_segment(tid, hps, |s| s.close())
            }
            376 => {
                // GpiDeleteSegment(HPS hps, LONG lSegid) → BOOL
                let id = arg(8);
                self.gpi_close_segment(tid, hps, |s| s.delete(id, id))
            }
            377 => {
                // GpiDeleteSegments(HPS hps, LONG lFirstSegment, LONG lLastSegment) → BOOL
                let (first, last) = (arg(8), arg(12));
                self.gpi_close_segment(tid, hps, |s| s.delete(first, last))
            }
            383 => {
                // GpiDrawSegment(HPS hps, LONG lSegment) → BOOL
                self.gpi_done(tid, self.draw_segments(hps, Roots::One(arg(8))))
            }
            380 => {
                // GpiDrawChain(HPS hps) → BOOL
                self.gpi_done(tid, self.draw_segments(hps, Roots::Chain))
            }
            483 => {
                // GpiQuerySegmentNames(HPS hps, LONG lFirstSegid, LONG lLastSegid, LONG lMax, PLONG alSegids) → LONG
                self.gpi_query_segment_names(tid, hps, (arg(8), arg(12)), arg(16) as i32, arg(20))
            }
            _ => return None,
        })
    }

    fn gpi_query_segment_names(&self, tid: u32, hps: u32, (first, last): (u32, u32), max: i32, out: u32) -> u32 {
        let fail = |code| self.pm_fail_value(tid, code, GPI_ALTERROR_U32);
        let Ok(max) = usize::try_from(max) else { return fail(PMERR_INV_LENGTH_OR_COUNT) };
        let names = match self.normal_ps(hps, |ps| ps.segments.names(first, last)) { Ok(n) => n, Err(code) => return fail(code) };
        let bytes: Vec<u8> = names.iter().take(max).flat_map(|id| id.to_le_bytes()).collect();
        if !bytes.is_empty() && (out == 0 || self.guest_write_bytes(out, &bytes).is_none()) { return fail(PMERR_INVALID_PARAMETERS); }
        names.len().min(max) as u32
    }

    /// `f` on the normal presentation space `hps`: `fail` with the error
    /// recorded for an unknown PS, a micro PS (`PMERR_INV_MICROPS_FUNCTION`)
    /// or `f`'s error.
    pub(super) fn with_normal_ps(&self, tid: u32, hps: u32, fail: u32, f: impl FnOnce(&mut PresentationSpace) -> Result<u32, u32>) -> u32 {
        self.normal_ps(hps, f).unwrap_or_else(|code| self.pm_fail_value(tid, code, fail))
    }

    fn normal_ps<T>(&self, hps: u32, f: impl FnOnce(&mut PresentationSpace) -> Result<T, u32>) -> Result<T, u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        if ps.is_micro() { return Err(PMERR_INV_MICROPS_FUNCTION); }
        f(ps)
    }

    /// GpiOpenSegment. An area or path open outside a segment is given up
    /// with a warning.
    fn gpi_open_segment(&self, tid: u32, hps: u32, id: u32) -> u32 {
        let opened = self.normal_ps(hps, |ps| {
            let Opened { draw, fast, viewing } = ps.segments.open(id, ps.coords.next_viewing)?;
            let warning = ps.end_brackets();
            if draw { ps.start_root(fast, ps.coords.model, viewing); }
            Ok(warning)
        });
        self.brackets_ended(tid, hps, opened)
    }

    /// GpiCloseSegment, or `f` deleting segments, the open one perhaps
    /// (then it answers `true`). An area or path open in one that was drawn
    /// is given up with a warning.
    fn gpi_close_segment(&self, tid: u32, hps: u32, f: impl FnOnce(&mut Segments) -> Result<bool, u32>) -> u32 {
        let closed = self.normal_ps(hps, |ps| {
            if !f(&mut ps.segments)? { return Ok(None); }
            ps.coords.viewing = MatrixLf::IDENTITY;
            Ok(ps.end_brackets())
        });
        self.brackets_ended(tid, hps, closed)
    }

    fn brackets_ended(&self, tid: u32, hps: u32, done: Result<Option<u32>, u32>) -> u32 {
        match done {
            Ok(warning) => {
                self.shared.window_mgr.lock_or_recover().refresh_clip(hps);
                if let Some(code) = warning { self.shared.pm_errors.set_id(tid, error_id(SEVERITY_WARNING, code)); }
                GPI_OK
            }
            Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
        }
    }

    // ── Drawing ──────────────────────────────────────────────────────────────

    /// Draw segments, whether or not one is open. What an element fails
    /// with ends the drawing.
    fn draw_segments(&self, hps: u32, roots: Roots) -> Result<(), u32> {
        let (keys, model) = self.normal_ps(hps, |ps| {
            ps.outside_brackets()?;
            let keys = match roots {
                Roots::Chain => ps.segments.chain().to_vec(),
                Roots::One(id) => vec![ps.segments.named(id)?],
            };
            Ok((keys, ps.coords.model))
        })?;
        let done = keys.iter().try_for_each(|&key| self.draw_root(hps, key, model));
        self.normal_ps(hps, |ps| {
            // The open segment drawn last is gone on with as it stands.
            if ps.segments.open_key().is_none_or(|open| keys.last() != Some(&open)) {
                ps.coords.model = model;
                ps.coords.viewing = MatrixLf::IDENTITY;
            }
            Ok(())
        })?;
        self.shared.window_mgr.lock_or_recover().refresh_clip(hps);
        done
    }

    /// Draw segment `key`, the drawing's model transform being `model`.
    fn draw_root(&self, hps: u32, key: Key, model: MatrixLf) -> Result<(), u32> {
        let elements = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            // Deleted meanwhile.
            let Some(s) = ps.segments.get(key) else { return Ok(()) };
            let (fast, viewing, elements) = (s.has(ATTR_FASTCHAIN), s.viewing, s.elements.clone());
            ps.start_root(fast, model, viewing);
            wm.refresh_clip(hps);
            elements
        };
        let done = elements.iter().try_for_each(|e| self.carry_out_element(hps, e));
        // An area or path left open is given up, an error by itself.
        let open = self.normal_ps(hps, |ps| Ok(ps.end_brackets()))?;
        done.and(open.map_or(Ok(()), Err))
    }
}
