// SPDX-License-Identifier: GPL-3.0-or-later

//! What a presentation space's drawing is about (PMGPI, ADR-0250; the *GPI
//! Reference*'s pages of the calls): the draw controls, the boundary data,
//! the "stop draw" condition, the attribute mode with the stack of
//! preserved values, and the segments being drawn.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::Part;
use super::pm_attrs::{Attr, Value};
use super::pm_element::{Element, Pt, Push};
use super::pm_error::error_id;
use super::pm_gpi::PsTarget;
use super::pm_rect::Rectl;
use super::pm_segstore::Key;
use super::pm_types::{DeviceContext, PresentationSpace};
use super::pm_xform::MatrixLf;
use super::Loader;
use crate::gui::surface::DrawOp;

/// Most groups of preserved values one presentation space holds
/// (Warpine's bound).
pub const MAX_PRESERVED: usize = 65_536;

/// `GpiSetStopDraw` and `GpiQueryStopDraw`: they work on a presentation
/// space another thread draws in.
pub const STOP_DRAW_CALLS: [u32; 2] = [550, 487];

/// How often a drawing looks whether the calls of other threads that came
/// before it have ended.
const CALL_END_STEP: std::time::Duration = std::time::Duration::from_micros(50);

/// `AM_ERROR`, `DCTL_ERROR` and `SDW_ERROR`.
const MINUS_ONE: u32 = u32::MAX;

/// A value that `GpiPop` puts back.
#[derive(Clone, Copy, Debug)]
pub enum Old {
    Attr(Attr, Option<Value>),
    Position(Pt),
    Model(MatrixLf),
}

/// A segment that is being drawn, root or called.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// `None` for a nonretained one.
    pub key: Option<Key>,
    /// How many groups were preserved before it.
    base: usize,
    /// Whether it is visible, and whether that holds for those it calls.
    shown: bool,
    forces: bool,
}

/// A presentation space's drawing.
#[derive(Clone)]
pub struct DrawState {
    /// `DCTL_*` as bits.
    controls: u32,
    /// The boundary data in model space, inclusive.
    bounds: Option<(i32, i32, i32, i32)>,
    /// `GpiSetStopDraw`.
    stop: bool,
    /// `AM_PRESERVE` or `AM_NOPRESERVE`.
    attr_mode: u32,
    /// The preserved values, a group for each `GpiPop`.
    preserved: Vec<Vec<Old>>,
    /// The segments being drawn, the root first; the open one, when it is
    /// drawn as it comes, before them.
    pub frames: Vec<Frame>,
    /// Dynamic segments are being drawn: every mix is exclusive-OR, every
    /// background is left alone.
    pub dynamic: bool,
    /// The thread drawing segments.
    busy: Option<u32>,
    /// The threads inside other calls on the space, once for each call.
    users: Vec<u32>,
    /// `GpiRemoveDynamics`' range, for the next `GpiDrawDynamics`.
    pub range: Option<(u32, u32)>,
}

impl Default for DrawState {
    fn default() -> Self {
        DrawState {
            controls: 1 << DCTL_DISPLAY,
            bounds: None,
            stop: false,
            attr_mode: AM_NOPRESERVE,
            preserved: Vec::new(),
            frames: Vec::new(),
            dynamic: false,
            busy: None,
            users: Vec::new(),
            range: None,
        }
    }
}

impl DrawState {
    pub fn control(&self, control: u32) -> bool { self.controls & 1 << control != 0 }

    /// Whether what is drawn reaches the output medium.
    pub fn is_shown(&self) -> bool {
        self.control(DCTL_DISPLAY) && self.frames.last().is_none_or(|f| f.shown)
    }

    /// Whether the bounds of what is drawn are accumulated.
    pub fn is_bounded(&self) -> bool {
        self.control(DCTL_BOUNDARY) && self.frames.last().is_none_or(|f| f.shown)
    }

    /// Whether another thread than `tid` is drawing segments.
    pub fn is_busy_for(&self, tid: u32) -> bool { self.busy.is_some_and(|t| t != tid) }

    /// `tid` enters a call on the space, and leaves it.
    pub fn begin_call(&mut self, tid: u32) { self.users.push(tid); }

    fn end_call(&mut self, tid: u32) {
        if let Some(i) = self.users.iter().position(|&t| t == tid) { self.users.swap_remove(i); }
    }

    pub fn is_stopped(&self) -> bool { self.stop }

    /// The state after `GpiResetPS(GRES_SEGMENTS)`; the "stop draw"
    /// condition is not named there and stays.
    pub fn reset(self) -> DrawState { DrawState { stop: self.stop, busy: self.busy, users: self.users, ..Default::default() } }

    /// The preserved values and the open segment's frame go.
    pub fn forget_preserved(&mut self) {
        self.preserved.clear();
        self.frames.clear();
    }

    pub fn reset_bounds(&mut self) { self.bounds = None; }

    /// Preserve `groups`: all, or none when they are too many.
    pub fn push(&mut self, groups: impl IntoIterator<Item = Vec<Old>>) -> Result<(), u32> {
        let before = self.preserved.len();
        self.preserved.extend(groups);
        if self.preserved.len() <= MAX_PRESERVED { return Ok(()); }
        self.preserved.truncate(before);
        Err(PMERR_SEG_CALL_STACK_FULL)
    }
}

impl PresentationSpace {
    /// How an attribute call preserves the old values now: as `how`, or
    /// not at all.
    pub fn preserved(&self, how: Push) -> Push {
        if self.draw.attr_mode == AM_PRESERVE { how } else { Push::No }
    }

    /// Start drawing segment `key` of the attributes `attrs`
    /// (`ATTR_VISIBLE` and `ATTR_PROP_VISIBLE`); called by another, that
    /// one may have a say in whether it is visible.
    pub fn enter_segment(&mut self, key: Option<Key>, (visible, propagates): (bool, bool), called: bool) {
        let forced = self.draw.frames.last().filter(|f| called && f.forces).map(|f| f.shown);
        self.draw.frames.push(Frame {
            key,
            base: self.draw.preserved.len(),
            shown: forced.unwrap_or(visible),
            forces: forced.is_some() || propagates,
        });
    }

    /// The end of the segment entered last: its preserved values are put
    /// back.
    pub fn leave_segment(&mut self) {
        let Some(frame) = self.draw.frames.pop() else { return };
        while self.draw.preserved.len() > frame.base { self.pop_group(); }
    }

    /// Put the group preserved last back; whether that starts a new figure.
    fn pop_group(&mut self) -> bool {
        let group = self.draw.preserved.pop().unwrap_or_default();
        for &old in &group {
            match old {
                Old::Attr(attr, value) => self.attrs.change((attr, value)),
                Old::Position(p) => self.current_pos = p,
                Old::Model(m) => self.coords.model = m,
            }
        }
        group.iter().any(|old| !matches!(old, Old::Attr(..)))
    }
}

/// Whether `control` is a `DCTL_*`; and one that a micro PS has.
fn check_control(ps: &PresentationSpace, control: u32) -> Result<(), u32> {
    if !(DCTL_ERASE..=DCTL_CORRELATE).contains(&control) { return Err(PMERR_INV_DRAW_CONTROL); }
    if ps.is_micro() && matches!(control, DCTL_ERASE | DCTL_DYNAMIC) { return Err(PMERR_INV_MICROPS_DRAW_CONTROL); }
    Ok(())
}

impl Loader {
    /// The calls of this module; `None` for other ordinals.
    pub(super) fn handle_drawctl_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let hps = arg(4);
        Some(match ordinal {
            519 => {
                // GpiSetCurrentPosition(HPS hps, PPOINTL pptl) → BOOL
                let Some(to) = Some(arg(8)).filter(|&p| p != 0).and_then(|p| self.read_pointl(p)) else {
                    return Some(self.pm_fail_value(tid, PMERR_INV_COORDINATE, GPI_ERROR));
                };
                let push = self.preserves(hps);
                self.element(tid, hps, Element::CurrentPosition { to, push })
            }
            418 => {
                // GpiPop(HPS hps, LONG lCount) → BOOL
                let Ok(count) = usize::try_from(arg(8) as i32) else {
                    return Some(self.pm_fail_value(tid, PMERR_INV_LENGTH_OR_COUNT, GPI_ERROR));
                };
                match self.with_normal_ps(tid, hps, GPI_ERROR, |_| Ok(GPI_OK)) {
                    GPI_OK => self.element(tid, hps, Element::Pop(count)),
                    failed => failed,
                }
            }
            503 => {
                // GpiSetAttrMode(HPS hps, LONG lMode) → BOOL
                let mode = arg(8);
                if !matches!(mode, AM_PRESERVE | AM_NOPRESERVE) { return Some(self.pm_fail_value(tid, PMERR_INV_ATTR_MODE, GPI_ERROR)); }
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| { ps.draw.attr_mode = mode; Ok(GPI_OK) })
            }
            423 => {
                // GpiQueryAttrMode(HPS hps) → LONG
                self.with_any_ps(tid, hps, MINUS_ONE, |ps| Ok(ps.draw.attr_mode))
            }
            521 => {
                // GpiSetDrawControl(HPS hps, LONG lControl, LONG lValue) → BOOL
                let (control, value) = (arg(8), arg(12));
                self.with_any_ps(tid, hps, GPI_ERROR, |ps| {
                    check_control(ps, control)?;
                    if !matches!(value, DCTL_OFF | DCTL_ON) { return Err(PMERR_INV_DRAW_VALUE); }
                    ps.outside_segment()?;
                    ps.draw.controls = ps.draw.controls & !(1 << control) | value << control;
                    Ok(GPI_OK)
                })
            }
            446 => {
                // GpiQueryDrawControl(HPS hps, LONG lControl) → LONG
                let control = arg(8);
                self.with_any_ps(tid, hps, MINUS_ONE, |ps| {
                    check_control(ps, control)?;
                    Ok(ps.draw.control(control).into())
                })
            }
            428 => {
                // GpiQueryBoundaryData(HPS hps, PRECTL prclBoundary) → BOOL
                self.gpi_query_boundary_data(tid, hps, arg(8))
            }
            497 => {
                // GpiResetBoundaryData(HPS hps) → BOOL
                self.with_any_ps(tid, hps, GPI_ERROR, |ps| { ps.draw.reset_bounds(); Ok(GPI_OK) })
            }
            550 => {
                // GpiSetStopDraw(HPS hps, LONG lValue) → BOOL
                let value = arg(8);
                if !matches!(value, SDW_OFF | SDW_ON) { return Some(self.pm_fail_value(tid, PMERR_INV_STOP_DRAW_VALUE, GPI_ERROR)); }
                self.with_normal_ps(tid, hps, GPI_ERROR, |ps| { ps.draw.stop = value == SDW_ON; Ok(GPI_OK) })
            }
            487 => {
                // GpiQueryStopDraw(HPS hps) → LONG
                self.with_normal_ps(tid, hps, MINUS_ONE, |ps| Ok(ps.draw.stop.into()))
            }
            _ => return None,
        })
    }

    /// `f` on presentation space `hps`, micro or not: `fail` with the error
    /// recorded for an unknown one or `f`'s error.
    fn with_any_ps(&self, tid: u32, hps: u32, fail: u32, f: impl FnOnce(&mut PresentationSpace) -> Result<u32, u32>) -> u32 {
        self.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS).and_then(f)
            .unwrap_or_else(|code| self.pm_fail_value(tid, code, fail))
    }

    // ── Preserved values ─────────────────────────────────────────────────────

    /// Whether the attribute mode of `hps` is `AM_PRESERVE`.
    pub(super) fn preserves(&self, hps: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).is_some_and(|ps| ps.draw.attr_mode == AM_PRESERVE)
    }

    /// GpiSetCurrentPosition: GpiMove, but the old position can be
    /// preserved.
    pub(super) fn change_position(&self, hps: u32, to: Pt, push: bool) -> Result<(), u32> {
        if push {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            ps.draw.push([vec![Old::Position(ps.current_pos)]])?;
        }
        self.carry_out_element(hps, &Element::Move(to))
    }

    /// GpiPop: none is popped when there are fewer, those of the callers
    /// of the segment being drawn not counted.
    pub(super) fn pop_attrs(&self, hps: u32, count: usize) -> Result<(), u32> {
        let figure = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            let base = ps.draw.frames.last().map_or(0, |f| f.base);
            if count > ps.draw.preserved.len() - base { return Err(PMERR_SEG_CALL_STACK_EMPTY); }
            let figure = (0..count).fold(false, |figure, _| ps.pop_group() | figure);
            wm.refresh_clip(hps);
            figure
        };
        if figure { self.figure_part(hps, Part::Move).unwrap_or(Ok(())) } else { Ok(()) }
    }

    // ── Boundary data ────────────────────────────────────────────────────────

    /// Extend the boundary data by the pels `(x0, y0, x1, y1)`, which are
    /// not clipped first (unverified).
    pub(super) fn add_bounds(&self, hps: u32, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { return };
        let Ok(model) = ps.coords.convert(CVTC_DEVICE, CVTC_MODEL) else { return };
        for corner in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
            let (x, y) = model.apply((corner.0.into(), corner.1.into()));
            let (x, y) = (x.round() as i32, y.round() as i32);
            let (a, b, c, d) = ps.draw.bounds.unwrap_or((x, y, x, y));
            ps.draw.bounds = Some((a.min(x), b.min(y), c.max(x), d.max(y)));
        }
    }

    fn gpi_query_boundary_data(&self, tid: u32, hps: u32, out: u32) -> u32 {
        if !self.guest_output_ok(out, std::mem::size_of::<[i32; 4]>()) { return self.pm_fail_value(tid, PMERR_INVALID_PARAMETERS, GPI_ERROR); }
        let bounds = match self.shared.window_mgr.lock_or_recover().ps_map.get(&hps) {
            // Null: the left past the right, the bottom past the top.
            Some(ps) => ps.draw.bounds.unwrap_or((i32::MAX, i32::MAX, i32::MIN, i32::MIN)),
            None => return self.pm_fail_value(tid, PMERR_INV_HPS, GPI_ERROR),
        };
        self.write_rectl(out, Rectl::new(bounds.0, bounds.1, bounds.2, bounds.3));
        GPI_OK
    }

    // ── A drawing ────────────────────────────────────────────────────────────

    /// GpiErase: past the draw controls, without bounds.
    pub(super) fn erase(&self, hps: u32, t: &PsTarget) {
        if let Some(ps) = self.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps) { ps.segments.forget_drawn(); }
        self.draw_clipped(t.target, DrawOp::Clear, t.clip.as_deref());
    }

    /// Whether a drawing of `hps` has to end: the "stop draw" condition, or
    /// the thread's end.
    pub(super) fn stop_draw(&self, hps: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).is_none_or(|ps| ps.draw.stop) || self.killed_or_ending()
    }

    /// A drawing call's end by the "stop draw" condition: a warning.
    pub(super) fn stopped(&self, tid: u32) -> u32 {
        self.shared.pm_errors.set_id(tid, error_id(SEVERITY_WARNING, PMERR_STOP_DRAW_OCCURRED));
        GPI_OK
    }

    /// Have `hps` for `tid` alone until the guard goes, to draw segments:
    /// `PMERR_PS_BUSY` while another thread draws some. From here on other
    /// threads' calls are refused, and those already inside are waited for,
    /// so that nothing changes the space under the drawing (the segments
    /// being drawn, which end a recursion, above all). No drawing starts
    /// within another.
    pub(super) fn drawing(&self, tid: u32, hps: u32) -> Result<Drawing<'_>, u32> {
        let claimed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let draw = &mut wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?.draw;
            if draw.is_busy_for(tid) { return Err(PMERR_PS_BUSY); }
            draw.busy = Some(tid);
            Drawing { loader: self, hps, tid }
        };
        let others = || self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
            .is_some_and(|ps| ps.draw.users.iter().any(|&t| t != tid));
        while others() {
            if self.killed_or_ending() { return Err(PMERR_PS_BUSY); }
            std::thread::sleep(CALL_END_STEP);
        }
        Ok(claimed)
    }

    /// Whether `hps` draws into a metafile.
    pub(super) fn draws_metafile(&self, hps: u32) -> bool {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.ps_map.get(&hps).and_then(|ps| wm.dcs.get(&ps.hdc)).is_some_and(|dc| matches!(dc, DeviceContext::Metafile(_)))
    }
}

/// A drawing of segments under way: its presentation space is busy for
/// other threads.
pub struct Drawing<'a> {
    loader: &'a Loader,
    hps: u32,
    tid: u32,
}

impl Drop for Drawing<'_> {
    fn drop(&mut self) {
        if let Some(ps) = self.loader.shared.window_mgr.lock_or_recover().ps_map.get_mut(&self.hps)
            && ps.draw.busy == Some(self.tid) { ps.draw.busy = None; }
    }
}

/// A call of `tid` on `hps` that [`DrawState::begin_call`] began, until it
/// goes.
pub struct InCall<'a> {
    pub loader: &'a Loader,
    pub hps: u32,
    pub tid: u32,
}

impl Drop for InCall<'_> {
    fn drop(&mut self) {
        if let Some(ps) = self.loader.shared.window_mgr.lock_or_recover().ps_map.get_mut(&self.hps) { ps.draw.end_call(self.tid); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::pm_region::testing::{gpi, setup};

    /// *GpiSetStopDraw*: while a thread draws a space's segments, another's
    /// calls on the space fail, that one and its query excepted.
    #[test]
    fn a_space_in_use_by_another_thread_is_busy() {
        const SET_MIX: u32 = 537;
        let (l, _, hps) = setup();
        let error = || l.shared.pm_errors.take(0) & 0xFFFF;
        l.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps).unwrap().origin = crate::loader::pm_types::PsOrigin::Created;
        let drawing = l.drawing(7, hps).unwrap();
        error();
        assert_eq!((gpi(&l, SET_MIX, &[hps, 1]), error()), (GPI_ERROR, PMERR_PS_BUSY));
        for call in STOP_DRAW_CALLS {
            gpi(&l, call, &[hps, SDW_ON]);
            assert_eq!(error(), 0, "{call}");
        }
        assert_eq!(l.drawing(0, hps).err(), Some(PMERR_PS_BUSY), "nor does a second drawing begin");
        // WinFillRect and WinDrawText draw there as GPI calls do.
        for call in [743, 913] {
            let r = l.pmwin_with(0, call, &|at| if at == 4 { hps } else { 0 });
            assert!(matches!(r, crate::loader::ApiResult::Normal(0)), "{call}");
            assert_eq!(error(), PMERR_PS_BUSY, "{call}");
        }
        assert_eq!((gpi(&l, SET_MIX, &[hps, 1]), error()), (GPI_ERROR, PMERR_PS_BUSY), "or end the first");
        drop(drawing);
        assert_eq!((gpi(&l, SET_MIX, &[hps, 1]), error()), (GPI_OK, 0));
        let _own = l.drawing(0, hps).unwrap();
        assert_eq!((gpi(&l, SET_MIX, &[hps, 1]), error()), (GPI_OK, 0), "the thread that draws");
    }

    /// A call that was inside before a drawing claimed the space is over
    /// before the drawing starts: it could take away what ends a recursion.
    #[test]
    fn a_drawing_waits_for_the_calls_before_it() {
        let (l, _, hps) = setup();
        l.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps).unwrap().draw.begin_call(7);
        let call = InCall { loader: &l, hps, tid: 7 };
        let claimed = || l.shared.window_mgr.lock_or_recover().ps_map[&hps].draw.is_busy_for(7);
        let ended = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let drawing = s.spawn(|| {
                let _claim = l.drawing(0, hps).unwrap();
                ended.load(std::sync::atomic::Ordering::SeqCst)
            });
            while !claimed() { std::thread::yield_now(); }
            std::thread::sleep(std::time::Duration::from_millis(5));
            ended.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(call);
            assert!(drawing.join().unwrap(), "it starts when the other call is over");
        });
    }

    #[test]
    fn preserved_values_are_bounded() {
        let mut d = DrawState::default();
        let old = || vec![Old::Position((0, 0))];
        d.push((0..MAX_PRESERVED).map(|_| old())).unwrap();
        assert_eq!(d.push([old()]), Err(PMERR_SEG_CALL_STACK_FULL));
        assert_eq!(d.preserved.len(), MAX_PRESERVED, "none of a refused call's");
    }

    #[test]
    fn a_reset_keeps_the_stop_condition() {
        let d = DrawState { controls: 0, stop: true, attr_mode: AM_PRESERVE, ..Default::default() }.reset();
        assert!(d.stop && d.control(DCTL_DISPLAY));
        assert_eq!(d.attr_mode, AM_NOPRESERVE);
    }
}
