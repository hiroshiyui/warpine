// SPDX-License-Identifier: GPL-3.0-or-later

//! GPI segments (ADR-0250; the *GPI Guide*'s "Segments" and the *GPI
//! Reference*'s pages of the calls): opening, closing, deleting and drawing
//! them. What is kept is `pm_segstore.rs`'s, what an element does
//! `pm_element.rs`'s.
//!
//! A segment belongs to a normal presentation space (`GpiCreatePS` without
//! `GPIT_MICRO`); a cached one is a micro PS and has none.

use std::collections::HashSet;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::{Part, PathState};
use super::pm_element::Element;
use super::pm_error::error_id;
use super::pm_segstore::{attr_bit, checked_attr, has, segment_name, Key, Opened, Segment, Segments};
use super::pm_types::PresentationSpace;
use super::pm_xform::{MatrixLf, MATRIX_ELEMENTS};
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
    pub(super) fn end_brackets(&mut self) -> Option<u32> {
        let area = self.area.take().map(|_| PMERR_AREA_INCOMPLETE);
        let open = matches!(self.path, Some(PathState::Open(_)));
        if open { self.path = None; }
        area.or(open.then_some(PMERR_PATH_INCOMPLETE))
    }

    /// What happens when the drawing of a chained segment starts
    /// (*GpiOpenSegment*). With `ATTR_FASTCHAIN` a program may
    /// not depend on the attributes, and they are left alone; the model
    /// transform is then `model`, the drawing's, so that one segment's does
    /// not reach the next.
    fn start_root(&mut self, attrs: u32, model: MatrixLf, viewing: MatrixLf) {
        let fast = has(attrs, ATTR_FASTCHAIN);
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
    Section(u32, u32),
}

/// Most segments that are being drawn at once, each called by the one
/// before (Warpine's bound).
const MAX_CALL_DEPTH: usize = 64;
/// `ATTR_OFF` / `ATTR_ON`.
fn attr_value(value: u32) -> Result<bool, u32> {
    match value { 0 => Ok(false), 1 => Ok(true), _ => Err(PMERR_INV_SEG_ATTR_VALUE) }
}
fn visibility(attrs: u32) -> (bool, bool) { (has(attrs, ATTR_VISIBLE), has(attrs, ATTR_PROP_VISIBLE)) }
fn checked_order(order: u32) -> Result<i32, u32> {
    match order as i32 { o @ (LOWER_PRI | HIGHER_PRI) => Ok(o), _ => Err(PMERR_INV_ORDERING_PARM) }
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
                self.gpi_draw(tid, hps, Roots::One(arg(8)))
            }
            380 => {
                // GpiDrawChain(HPS hps) → BOOL
                self.gpi_draw(tid, hps, Roots::Chain)
            }
            382 => {
                // GpiDrawFrom(HPS hps, LONG lFirstSegment, LONG lLastSegment) → BOOL
                self.gpi_draw(tid, hps, Roots::Section(arg(8), arg(12)))
            }
            381 => {
                // GpiDrawDynamics(HPS hps) → BOOL
                self.gpi_draw_dynamics(tid, hps)
            }
            496 => {
                // GpiRemoveDynamics(HPS hps, LONG lFirstSegid, LONG lLastSegid) → BOOL
                self.gpi_remove_dynamics(tid, hps, (arg(8), arg(12)))
            }
            357 => {
                // GpiCallSegmentMatrix(HPS hps, LONG lSegment, LONG lCount, PMATRIXLF pmatlfArray, LONG lOptions) → LONG
                self.gpi_call_segment(tid, hps, arg(8), (arg(12) as i32, arg(16)), arg(20))
            }
            527 => {
                // GpiSetInitialSegmentAttrs(HPS hps, LONG lAttribute, LONG lValue) → BOOL
                let (attr, value) = (arg(8), arg(12));
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| {
                    let (bit, on) = (attr_bit(checked_attr(attr)?), attr_value(value)?);
                    let attrs = &mut ps.segments.initial_attrs;
                    *attrs = if on { *attrs | bit } else { *attrs & !bit };
                    Ok(GPI_OK)
                })
            }
            455 => {
                // GpiQueryInitialSegmentAttrs(HPS hps, LONG lAttribute) → LONG
                let attr = arg(8);
                self.with_normal_ps(tid, hps, GPI_ALTERROR_U32, |ps| Ok(has(ps.segments.initial_attrs, checked_attr(attr)?).into()))
            }
            547 => {
                // GpiSetSegmentAttrs(HPS hps, LONG lSegid, LONG lAttribute, LONG lValue) → BOOL
                let (id, attr, value) = (arg(8), arg(12), arg(16));
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| {
                    let (attr, on) = (checked_attr(attr)?, attr_value(value)?);
                    let key = ps.segments.named(id)?;
                    ps.segments.set_attr(key, attr, on);
                    Ok(GPI_OK)
                })
            }
            482 => {
                // GpiQuerySegmentAttrs(HPS hps, LONG lSegid, LONG lAttribute) → LONG
                let (id, attr) = (arg(8), arg(12));
                self.with_normal_ps(tid, hps, GPI_ALTERROR_U32, |ps| {
                    let attr = checked_attr(attr)?;
                    Ok(ps.segments.get(ps.segments.named(id)?).is_some_and(|s| s.has(attr)).into())
                })
            }
            548 => {
                // GpiSetSegmentPriority(HPS hps, LONG lSegid, LONG lRefSegid, LONG lOrder) → BOOL
                let (id, reference, order) = (arg(8), arg(12), arg(16));
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| {
                    ps.segments.set_priority(id, reference, checked_order(order)?)?;
                    Ok(GPI_OK)
                })
            }
            484 => {
                // GpiQuerySegmentPriority(HPS hps, LONG lRefSegid, LONG lOrder) → LONG
                let (reference, order) = (arg(8), arg(12));
                self.with_normal_ps(tid, hps, GPI_ALTERROR_U32, |ps| ps.segments.priority(reference, checked_order(order)?))
            }
            549 => {
                // GpiSetSegmentTransformMatrix(HPS hps, LONG lSegid, LONG lCount, PMATRIXLF pmatlfarray, LONG lOptions) → BOOL
                let (id, option) = (arg(8), arg(20));
                if option > TRANSFORM_PREEMPT { return Some(self.pm_fail_value(tid, PMERR_INV_TRANSFORM_TYPE, GPI_ERROR)); }
                let matrix = match self.read_matrix(arg(12) as i32, arg(16)) { Ok(m) => m, Err(e) => return Some(self.pm_fail_value(tid, e, GPI_ERROR)) };
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| {
                    let key = ps.segments.named(id)?;
                    // "Segment ... No" for the open one (*GPI Function
                    // Context*, note 5).
                    if ps.segments.open_key() == Some(key) { return Err(PMERR_INV_IN_SEG); }
                    let old = ps.segments.get(key).map_or(MatrixLf::IDENTITY, |s| s.transform);
                    ps.segments.set_transform(key, old.combine(&matrix.affine(), option)?);
                    Ok(GPI_OK)
                })
            }
            485 => {
                // GpiQuerySegmentTransformMatrix(HPS hps, LONG lSegid, LONG lCount, PMATRIXLF pmatlfArray) → BOOL
                let id = arg(8);
                let count = usize::try_from(arg(12) as i32).ok().filter(|&n| n <= MATRIX_ELEMENTS);
                let Some(count) = count else { return Some(self.pm_fail_value(tid, PMERR_INV_LENGTH_OR_COUNT, GPI_ERROR)) };
                let matrix = self.normal_ps(hps, |ps| {
                    let key = ps.segments.named(id)?;
                    Ok(ps.segments.get(key).map_or(MatrixLf::IDENTITY, |s| s.transform))
                });
                match matrix {
                    Ok(m) if count == 0 || arg(16) != 0 && self.write_matrix(&m, count, arg(16)) => GPI_OK,
                    Ok(_) => self.pm_fail_value(tid, PMERR_INVALID_PARAMETERS, GPI_ERROR),
                    Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
                }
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
            let Opened { draw, key, attrs, viewing } = ps.segments.open(id, ps.coords.next_viewing)?;
            let warning = ps.end_brackets();
            if draw {
                ps.enter_segment(key, visibility(attrs), false);
                ps.start_root(attrs, ps.coords.model, viewing);
            }
            Ok(warning)
        });
        self.brackets_ended(tid, hps, opened)
    }

    /// GpiCloseSegment, or `f` deleting segments, the open one perhaps
    /// (then it answers `true`). An area or path open in it is given up
    /// with a warning.
    fn gpi_close_segment(&self, tid: u32, hps: u32, f: impl FnOnce(&mut Segments) -> Result<bool, u32>) -> u32 {
        let closed = self.normal_ps(hps, |ps| {
            let kept = ps.segments.kept_bracket().map(|b| match b {
                super::pm_segstore::Bracket::Area => PMERR_AREA_INCOMPLETE,
                super::pm_segstore::Bracket::Path => PMERR_PATH_INCOMPLETE,
            });
            if !f(&mut ps.segments)? { return Ok(kept.filter(|_| !ps.segments.is_open())); }
            // Only one that is drawn as it comes was entered.
            ps.leave_segment();
            ps.coords.viewing = MatrixLf::IDENTITY;
            Ok(ps.end_brackets().or(kept))
        });
        self.brackets_ended(tid, hps, closed)
    }

    pub(super) fn brackets_ended(&self, tid: u32, hps: u32, done: Result<Option<u32>, u32>) -> u32 {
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

    fn gpi_draw(&self, tid: u32, hps: u32, roots: Roots) -> u32 {
        self.drawing_done(tid, self.draw_segments(tid, hps, roots))
    }

    /// A drawing call's result; stopped by the "stop draw" condition it
    /// ends with a warning.
    fn drawing_done(&self, tid: u32, done: Result<(), u32>) -> u32 {
        if done == Err(PMERR_STOP_DRAW_OCCURRED) { self.stopped(tid) } else { self.gpi_done(tid, done) }
    }

    /// GpiDrawChain, GpiDrawFrom, GpiDrawSegment, whether or not a segment
    /// is open. What an element fails with ends the drawing.
    fn draw_segments(&self, tid: u32, hps: u32, roots: Roots) -> Result<(), u32> {
        let (keys, dynamic, erase) = self.normal_ps(hps, |ps| {
            ps.outside_brackets()?;
            let segments = &ps.segments;
            let mut keys = match roots {
                Roots::Chain => segments.chain().to_vec(),
                Roots::One(id) => vec![segments.named(id)?],
                Roots::Section(first, last) => segments.section(first, last)?.to_vec(),
            };
            // Dynamic segments are only drawn as such.
            keys.retain(|&key| !segments.is_dynamic(key));
            Ok((keys, ps.draw.control(DCTL_DYNAMIC), ps.draw.control(DCTL_ERASE)))
        })?;
        self.a_drawing(tid, hps, |model| {
            if dynamic { self.draw_dynamics(hps, model, |ps, key| ps.segments.is_drawn(key))?; }
            if erase { self.erase_drawing(hps)?; }
            for &key in &keys { self.draw_root(hps, key, model)?; }
            if dynamic { self.draw_dynamics(hps, model, |_, _| true)?; }
            Ok(if dynamic { None } else { keys.last().copied() })
        })
    }

    /// GpiDrawDynamics: those of the range GpiRemoveDynamics gave, which
    /// holds for one call.
    fn gpi_draw_dynamics(&self, tid: u32, hps: u32) -> u32 {
        let start = || {
            if self.draws_metafile(hps) { return Err(PMERR_INV_FOR_THIS_DC_TYPE); }
            self.normal_ps(hps, |ps| {
                ps.outside_brackets()?;
                let range = ps.draw.range.take();
                Ok((range.map(|(first, last)| ps.segments.section(first, last)
                    .map(|keys| keys.iter().copied().collect::<HashSet<Key>>()).unwrap_or_default()),
                    ps.draw.control(DCTL_ERASE)))
            })
        };
        let (range, erase) = match start() { Ok(s) => s, Err(code) => return self.pm_fail_value(tid, code, GPI_ERROR) };
        self.drawing_done(tid, self.a_drawing(tid, hps, |model| {
            if erase { self.erase_drawing(hps)?; }
            self.draw_dynamics(hps, model, |_, key| range.as_ref().is_none_or(|r| r.contains(&key)))?;
            Ok(None)
        }))
    }

    /// GpiRemoveDynamics: the dynamic segments of the range that are drawn
    /// are drawn again, which takes them away.
    fn gpi_remove_dynamics(&self, tid: u32, hps: u32, (first, last): (u32, u32)) -> u32 {
        let start = || {
            if self.draws_metafile(hps) { return Err(PMERR_INV_FOR_THIS_DC_TYPE); }
            self.normal_ps(hps, |ps| {
                ps.outside_brackets()?;
                ps.draw.range = Some((segment_name(first)?, segment_name(last)?));
                // A first one that is not in the chain: nothing is removed.
                Ok(ps.segments.section(first, last).map(|keys| keys.iter().copied().collect::<HashSet<Key>>()).unwrap_or_default())
            })
        };
        let range = match start() { Ok(r) => r, Err(code) => return self.pm_fail_value(tid, code, GPI_ERROR) };
        self.drawing_done(tid, self.a_drawing(tid, hps, |model| {
            self.draw_dynamics(hps, model, |ps, key| range.contains(&key) && ps.segments.is_drawn(key))?;
            Ok(None)
        }))
    }

    /// The frame of a call that draws segments: other threads find the
    /// presentation space busy, the boundary data starts anew, and the
    /// model and viewing transforms are put back unless the segment `f`
    /// drew last is the open one, which is gone on with as it stands.
    fn a_drawing(&self, tid: u32, hps: u32, f: impl FnOnce(MatrixLf) -> Result<Option<Key>, u32>) -> Result<(), u32> {
        let _busy = self.drawing(tid, hps)?;
        let (model, viewing) = self.normal_ps(hps, |ps| {
            ps.draw.reset_bounds();
            Ok((ps.coords.model, ps.coords.viewing))
        })?;
        let last = f(model);
        self.normal_ps(hps, |ps| {
            let goes_on = matches!(last, Ok(Some(last)) if ps.segments.open_key() == Some(last));
            if !goes_on { (ps.coords.model, ps.coords.viewing) = (model, viewing); }
            Ok(())
        })?;
        self.shared.window_mgr.lock_or_recover().refresh_clip(hps);
        last.map(|_| ())
    }

    fn erase_drawing(&self, hps: u32) -> Result<(), u32> {
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        self.erase(hps, &t);
        Ok(())
    }

    /// Draw the dynamic segments `which` takes, in exclusive-OR.
    fn draw_dynamics(&self, hps: u32, model: MatrixLf, which: impl Fn(&PresentationSpace, Key) -> bool) -> Result<(), u32> {
        let set = |on: bool| self.normal_ps(hps, |ps| { ps.draw.dynamic = on; Ok(()) });
        let keys: Vec<Key> = self.normal_ps(hps, |ps|
            Ok(ps.segments.chain().iter().copied().filter(|&key| ps.segments.is_dynamic(key) && which(ps, key)).collect()))?;
        set(true)?;
        let done = keys.iter().try_for_each(|&key| {
            self.draw_root(hps, key, model)?;
            self.normal_ps(hps, |ps| { ps.segments.toggle_drawn(key); Ok(()) })
        });
        set(false)?;
        done
    }

    /// Draw segment `key`, the drawing's model transform being `model`.
    fn draw_root(&self, hps: u32, key: Key, model: MatrixLf) -> Result<(), u32> {
        let elements = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            // Deleted meanwhile.
            let Some(s) = ps.segments.get(key).cloned() else { return Ok(()) };
            ps.start_root(s.attrs, model, s.viewing);
            ps.coords.model = ps.coords.model.combine(&s.transform.affine(), TRANSFORM_ADD)?;
            ps.enter_segment(Some(key), visibility(s.attrs), false);
            wm.refresh_clip(hps);
            s.elements
        };
        self.draw_entered(hps, &elements)
    }

    /// Draw the elements of the segment that was entered, and leave it.
    fn draw_entered(&self, hps: u32, elements: &[Element]) -> Result<(), u32> {
        let bracketed = self.in_bracket(hps);
        let done = elements.iter().try_for_each(|e| {
            if self.stop_draw(hps) { return Err(PMERR_STOP_DRAW_OCCURRED); }
            self.carry_out_element(hps, e)
        });
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        ps.leave_segment();
        // An area or path it left open is given up, an error by itself.
        let open = if bracketed { None } else { ps.end_brackets() };
        done.and(open.map_or(Ok(()), Err))
    }

    /// GpiCallSegmentMatrix.
    fn gpi_call_segment(&self, tid: u32, hps: u32, id: u32, (count, matrix): (i32, u32), option: u32) -> u32 {
        let checked = || {
            segment_name(id)?;
            if option > TRANSFORM_PREEMPT { return Err(PMERR_INV_TRANSFORM_TYPE); }
            let matrix = self.read_matrix(count, matrix)?;
            self.normal_ps(hps, |ps| {
                let open = ps.segments.open_key().and_then(|k| ps.segments.get(k));
                if open.is_some_and(|s| s.id == id) { return Err(PMERR_CALLED_SEG_IS_CURRENT); }
                Ok(Element::Call { segment: id, matrix, option })
            })
        };
        // Carried out at once it draws a segment, as GpiDrawSegment does.
        let done = checked().and_then(|e| {
            let draws = self.normal_ps(hps, |ps| Ok(ps.segments.modes().1))?;
            let _busy = if draws { Some(self.drawing(tid, hps)?) } else { None };
            self.keep_or_carry_out(hps, e)
        });
        self.drawing_done(tid, done)
    }

    /// Draw the unchained segment called `id`: its primitives go through
    /// its own transform, the instance transform and the current model
    /// transform, combined as `option` says. In an area or path it starts a
    /// new figure, and so does what follows it.
    pub(super) fn call_segment(&self, hps: u32, id: u32, instance: &MatrixLf, option: u32) -> Result<(), u32> {
        let (elements, model) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            let found = ps.segments.named(id).ok().and_then(|key| Some((key, ps.segments.get(key)?.clone())));
            let (key, Segment { attrs, transform, elements, .. }) = found.ok_or(PMERR_CALLED_SEG_NOT_FOUND)?;
            if has(attrs, ATTR_CHAINED) { return Err(PMERR_CALLED_SEG_IS_CHAINED); }
            if ps.draw.frames.iter().any(|f| f.key == Some(key)) { return Err(PMERR_SEG_CALL_RECURSIVE); }
            if ps.draw.frames.len() >= MAX_CALL_DEPTH { return Err(PMERR_SEG_CALL_STACK_FULL); }
            let model = ps.coords.model;
            ps.coords.model = model.combine(&instance.affine(), option)?.combine(&transform.affine(), TRANSFORM_ADD)?;
            ps.enter_segment(Some(key), visibility(attrs), true);
            wm.refresh_clip(hps);
            (elements, model)
        };
        let figure = || self.figure_part(hps, Part::Move).unwrap_or(Ok(()));
        let done = figure().and_then(|()| self.draw_entered(hps, &elements));
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.coords.model = model; }
            wm.refresh_clip(hps);
        }
        done.and_then(|()| figure())
    }
}
