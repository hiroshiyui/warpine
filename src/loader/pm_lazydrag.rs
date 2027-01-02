// SPDX-License-Identifier: GPL-3.0-or-later
//
//! PMDRAG's lazy drag (ADR-0045 addendum): a drag that does not hold the
//! pointer (PM Reference, `DrgLazyDrag`, `DrgLazyDrop`,
//! `DrgCancelLazyDrag`, `WM_PICKUP`, `DM_DROPNOTIFY`).
//!
//! - **Pick up.** Button 2 with Alt posts `WM_PICKUP` to the window under
//!   the pointer (the GUI thread, `sdl_renderer.rs`); its program builds a
//!   `DRAGINFO` and calls `DrgLazyDrag`, which records the drag
//!   ([`LazyDrag`]) and returns TRUE at once.
//! - **Following the pointer.** Pointer input is routed as usual; each
//!   move also queues `DM_DRAGLEAVE` for the window left and `DM_DRAGOVER`
//!   for the window under the pointer as sent messages of that window's
//!   thread ([`SentKind::LazyDrag`]), run when it reads its queue, as host
//!   file drops are (ADR-0068). One `DM_DRAGOVER` waits at a time; the
//!   latest position is asked when its reply comes.
//! - **The drop.** Button 2 with Ctrl / Shift / Ctrl+Shift over a window
//!   whose last reply was `DOR_DROP`, or `DrgLazyDrop` for a window the
//!   program names, queues `DM_DROP` for it and ends the drag; once it ran,
//!   the source is posted `DM_DROPNOTIFY(pdinfo, hwndTarget)`.
//!   `DrgCancelLazyDrag` sends `DM_DRAGLEAVE` and posts
//!   `DM_DROPNOTIFY(pdinfo, 0)`.
//! - **The pointer** is an arrow with a case at its lower right while the
//!   drag runs (`lazy_pointer`).
//! - **Cleaned up** (code review 2026-12-08): the drag ends without a drop
//!   when its source window is destroyed (`DM_DRAGLEAVE` to the target;
//!   no `DM_DROPNOTIFY`, as there is no source left), also when its
//!   thread ends and takes its windows; when its `DRAGINFO` is freed
//!   (`DrgFreeDraginfo`; `DrgReallocDraginfo` moves the drag to the new
//!   one). A destroyed target is only forgotten. The pointer the windows
//!   set comes back. The drag is the process's, so it ends with it.
//!
//! - **Containers** (ADR-0045 addendum, 2026-12-09): a container posted
//!   `WM_PICKUP` tells its owner `CN_PICKUP` with a `CNRDRAGINIT` (the
//!   record under the pointer or NULL); a lazy drop on one tells its owner
//!   `CN_DROPNOTIFY` with a `CNRLAZYDRAGINFO` (the `DRAGINFO`, the record
//!   dropped on or NULL for white space, the container) in place of
//!   `CN_DROP` (`pm_container.rs`, `pm_drag.rs`).
//!
//! Only this program's windows are targets (the GUI thread sees only their
//! pointer input).
//!
//! [`SentKind::LazyDrag`]: super::pm_remote::SentKind::LazyDrag

use std::sync::Arc;

use super::constants::*;
use super::pm_drag::{
    operation_for, DI_HWND_SOURCE, DI_OPERATION, DI_X_DROP, DI_Y_DROP, DM_DRAGLEAVE, DM_DRAGOVER, DM_DROP,
    DOR_DROP, DOR_NEVERDROP, DOR_NODROP, DO_DEFAULT, PMERR_ALREADY_DRAGGING, PMERR_NOT_DRAGGING,
};
use super::pm_remote::{SentKind, SentMessage};
use super::pm_types::WindowManager;
use super::{ApiResult, Loader, MutexExt};
use crate::gui::pointer::{PointerImage, PointerShape, SystemPointer};

/// `DM_DROPNOTIFY` (`<pmstddlg.h>`): posted to a lazy drag's source when
/// its drag set was dropped (mp2 the target) or the drag cancelled (0).
pub const DM_DROPNOTIFY: u32 = 0x031E;
/// `WM_PICKUP` (`<pmwin.h>`): button 2 pressed with Alt, the lazy drag
/// augmentation key, over a window; mp1 the pointer in its coordinates.
pub const WM_PICKUP: u32 = 0x0429;
/// `DrgQueryDragStatus`: a lazy drag runs (`<pmstddlg.h>`).
pub const DGS_LAZYDRAGINPROGRESS: u32 = 0x0002;

/// The steps of a lazy drag's conversation with one window.
pub const LAZY_OVER: u8 = 0;
pub const LAZY_LEAVE: u8 = 1;
pub const LAZY_DROP: u8 = 2;

/// A running lazy drag: its source and `DRAGINFO`, the window under the
/// pointer with its last `DM_DRAGOVER` reply, where the pointer is, and
/// whether a `DM_DRAGOVER` waits for its window's thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LazyDrag {
    pub source: u32,
    pub pdinfo: u32,
    pub target: u32,
    pub reply: u32,
    pub pos: (i32, i32),
    pub over_pending: bool,
}

/// What button 2 does with the modifier keys held (`ctrl`, `shift`,
/// `alt`) while `lazy` says whether a lazy drag runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LazyButton {
    /// Alt alone: `WM_PICKUP` to the window under the pointer.
    Pickup,
    /// Ctrl / Shift / Ctrl+Shift during a lazy drag: drop with this
    /// `usOperation`.
    Drop(u16),
    /// An ordinary button 2.
    Plain,
}

/// What button 2 means with these keys (ADR-0045 addendum).
pub fn lazy_button(lazy: bool, ctrl: bool, shift: bool, alt: bool) -> LazyButton {
    if alt && !ctrl && !shift { return LazyButton::Pickup; }
    if lazy && !alt && (ctrl || shift) { return LazyButton::Drop(operation_for(ctrl, shift)); }
    LazyButton::Plain
}

/// The pointer while a lazy drag runs: the arrow with a small case at its
/// lower right (PM Reference: "an arrow with an attache case attached to
/// the lower right-hand corner"; the picture is Warpine's own).
pub fn lazy_pointer() -> PointerShape {
    let Some(arrow) = crate::gui::assets::pointer(SystemPointer::Arrow) else {
        return PointerShape::System(SystemPointer::Arrow);
    };
    let mut img: PointerImage = (*arrow).clone();
    let (w, h) = (img.width as i32, img.height as i32);
    draw_case((w, h), &mut |i, argb| {
        let Some([r, g, b, a]) = img.rgba.as_chunks_mut::<4>().0.get_mut(i) else { return 0 };
        if let Some(ink) = argb { let [ia, ir, ig, ib] = u32::to_be_bytes(ink); (*r, *g, *b, *a) = (ir, ig, ib, ia); }
        *a
    });
    // On the larger picture too, which a display scale shows.
    if let Some(hi) = img.hi.as_mut().map(Arc::make_mut) {
        let (w, h) = (hi.w as i32, hi.h as i32);
        draw_case((w, h), &mut |i, argb| {
            let Some(p) = hi.argb.get_mut(i) else { return 0 };
            if let Some(ink) = argb { *p = ink; }
            p.to_be_bytes()[0]
        });
    }
    PointerShape::Image(Arc::new(img))
}

/// Draw the lazy pointer's case on a picture of `w` × `h` pels of the
/// arrow. `pel` sets pel number `i` to a colour (ARGB), when given one,
/// and tells its alpha.
fn draw_case((w, h): (i32, i32), pel: &mut dyn FnMut(usize, Option<u32>) -> u8) {
    /// The pels a side of the picture whose lines are one pel wide.
    const PLAIN_SIDE: i32 = 32;
    const INK: u32 = 0xFF20_1000;
    const LEATHER: u32 = 0xFF9A_5B1E;
    // Where the arrow is drawn: the bounds of its opaque pels.
    let (mut bx, mut by) = (0, 0);
    for y in 0..h {
        for x in 0..w {
            if pel((y * w + x) as usize, None) != 0 { bx = bx.max(x); by = by.max(y); }
        }
    }
    // The case: a dark outlined brown box with a handle, at the arrow's
    // lower right, about half the arrow's height.
    let line = (w.min(h) / PLAIN_SIDE).max(1);
    let side = (by / 2).clamp((6 * line).min(w.min(h) / 2), w.min(h) / 2);
    let (x0, y0) = ((bx - side / 3).min(w - side - line), (by - side / 2).min(h - side * 3 / 4 - line));
    let (x1, y1) = (x0 + side + line - 1, y0 + side * 3 / 4 + line - 1);
    let mut put = |x: i32, y: i32, argb: u32| {
        if x >= 0 && y >= 0 && x < w && y < h { pel((y * w + x) as usize, Some(argb)); }
    };
    for y in y0..=y1 {
        for x in x0..=x1 {
            let edge = x < x0 + line || x > x1 - line || y < y0 + line || y > y1 - line;
            put(x, y, if edge { INK } else { LEATHER });
        }
    }
    // The handle on top.
    let (hx0, hx1) = (x0 + side / 3, x1 - side / 3);
    for y in y0 - 2 * line..y0 {
        for x in hx0..=hx1 {
            if y < y0 - line || x < hx0 + line || x > hx1 - line { put(x, y, INK); }
        }
    }
}

impl WindowManager {
    /// End the lazy drag without a drop because what it needs went away:
    /// the pointer the windows set is shown again. Returns the drag.
    fn abandon_lazy_drag(&mut self) -> Option<LazyDrag> {
        let l = self.drag.lazy.take()?;
        let shape = self.drag.lazy_restore.take().unwrap_or_else(|| super::pm_pointer::system_shape(SPTR_ARROW));
        if let Some(tx) = &self.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetPointer(Some(shape))); }
        Some(l)
    }

    /// Windows `doomed` are destroyed: a lazy drag from one of them ends
    /// (`DM_DRAGLEAVE` to its target, if that stays); a target among them
    /// is forgotten.
    pub fn lazy_drag_windows_gone(&mut self, doomed: &[u32]) {
        let Some(l) = self.drag.lazy else { return };
        if doomed.contains(&l.source) {
            let Some(l) = self.abandon_lazy_drag() else { return };
            if l.target != 0 && !doomed.contains(&l.target) {
                self.queue_lazy(l.target, LAZY_LEAVE, l.pdinfo, l.pos, DO_DEFAULT);
            }
        } else if doomed.contains(&l.target) {
            self.drag.lazy = Some(LazyDrag { target: 0, reply: DOR_NODROP, over_pending: false, ..l });
        }
    }

    /// Forget `DRAGINFO` `pdinfo` (it is being freed): a lazy drag of it
    /// ends, as its steps would find it gone. Whether it was known.
    pub fn forget_draginfo(&mut self, pdinfo: u32) -> bool {
        if self.drag.lazy.is_some_and(|l| l.pdinfo == pdinfo) {
            self.abandon_lazy_drag();
        }
        self.drag.forget_heard(pdinfo);
        self.drag.left_to_target.remove(&pdinfo);
        self.drag.freed_by_target.remove(&pdinfo);
        self.drag.infos.remove(&pdinfo).is_some()
    }

    /// `DrgReallocDraginfo` replaced `DRAGINFO` `old` by `new`: a lazy drag
    /// of it goes on with the new one, its target asked again (a step
    /// waiting with the old one would find it gone).
    pub fn lazy_drag_info_moved(&mut self, old: u32, new: u32) {
        let Some(l) = self.drag.lazy.filter(|l| l.pdinfo == old) else { return };
        self.drag.lazy = Some(LazyDrag { pdinfo: new, reply: DOR_NODROP, over_pending: false, ..l });
        if l.target != 0 {
            let over = self.queue_lazy(l.target, LAZY_OVER, new, l.pos, DO_DEFAULT);
            if let Some(l) = self.drag.lazy.as_mut() { l.over_pending = over; }
        }
    }

    /// Queue step `stage` of the lazy drag for window `hwnd`, the pointer
    /// at desktop `pos`, as a sent message of its thread; `op` the drop's
    /// `usOperation` (`DO_DEFAULT`: keep the `DRAGINFO`'s). Whether it was
    /// queued.
    fn queue_lazy(&self, hwnd: u32, stage: u8, pdinfo: u32, pos: (i32, i32), op: u16) -> bool {
        let Some(hmq) = self.find_hmq_for_hwnd(hwnd) else { return false };
        let kind = SentKind::LazyDrag { stage, pdinfo, x: pos.0, y: pos.1, op };
        self.queue_sent(hmq, SentMessage { id: None, hwnd, kind })
    }

    /// The pointer moved to desktop `pos` during a lazy drag: `DM_DRAGLEAVE`
    /// for the window it left, `DM_DRAGOVER` for the one under it (unless
    /// one waits already; its reply asks again for the latest position).
    pub fn lazy_drag_moved(&mut self, pos: (i32, i32)) {
        let Some(mut l) = self.drag.lazy else { return };
        let under = self.window_under(pos.0, pos.1).map_or(0, |w| w.0);
        if under != l.target {
            if l.target != 0 { self.queue_lazy(l.target, LAZY_LEAVE, l.pdinfo, pos, DO_DEFAULT); }
            (l.target, l.reply, l.over_pending) = (under, DOR_NODROP, false);
        }
        l.pos = pos;
        if under != 0 && !l.over_pending {
            l.over_pending = self.queue_lazy(under, LAZY_OVER, l.pdinfo, pos, DO_DEFAULT);
        }
        self.drag.lazy = Some(l);
    }

    /// Button 2 with a drop key at desktop `pos`: the window there takes
    /// the drop with `usOperation` `op` when its last reply was `DOR_DROP`;
    /// the lazy drag then ends. Whether it dropped (else the drag goes on).
    pub fn lazy_drag_drop(&mut self, pos: (i32, i32), op: u16) -> bool {
        let Some(l) = self.drag.lazy else { return false };
        let under = self.window_under(pos.0, pos.1).map_or(0, |w| w.0);
        if under == 0 || under != l.target || l.reply & 0xFFFF != DOR_DROP { return false; }
        self.drag.lazy = None;
        self.drag.lazy_restore = None;
        self.queue_lazy(under, LAZY_DROP, l.pdinfo, pos, op)
    }
}

impl Loader {
    /// Show the lazy drag's pointer, or the pointer the windows set once
    /// it ended.
    fn show_lazy_pointer(&self, on: bool) {
        let shape = if on { Some(lazy_pointer()) } else {
            let mgr = self.shared.pointers.lock_or_recover();
            Some(mgr.shape(mgr.current()).unwrap_or(super::pm_pointer::system_shape(SPTR_ARROW)))
        };
        let wm = self.shared.window_mgr.lock_or_recover();
        if let Some(tx) = &wm.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetPointer(shape)); }
    }

    /// `DrgLazyDrag(hwndSource, pdinfo, pdimg, cdimg, pRsvd)`: start a
    /// lazy drag of `pdinfo` (again, after `DrgReallocDraginfo`, with the
    /// new one) and return TRUE at once; FALSE for a `DRAGINFO` or window
    /// that is not one, or while `DrgDrag` runs. The images are not shown.
    pub(crate) fn drg_lazy_drag(&self, vcpu: u32, source: u32, pdinfo: u32) -> ApiResult {
        // The pointer to show again when the drag ends (the pointers'
        // lock before the window manager's).
        let restore = {
            let mgr = self.shared.pointers.lock_or_recover();
            mgr.shape(mgr.current()).unwrap_or(super::pm_pointer::system_shape(SPTR_ARROW))
        };
        let start = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.is_window(source) {
                Err(PMERR_INVALID_HWND)
            } else if !wm.drag.infos.contains_key(&pdinfo) {
                Err(PMERR_INVALID_PARAMETERS)
            } else if wm.drag.session.is_some() {
                Err(PMERR_ALREADY_DRAGGING)
            } else {
                let pos = wm.key_state.pointer.get();
                let again = wm.drag.lazy.is_some();
                // A target keeps its place; it is asked again about the
                // new drag set.
                let (target, _) = wm.drag.lazy.map_or((0, 0), |l| (l.target, l.reply));
                if !again { wm.drag.lazy_restore = Some(restore); }
                wm.drag.lazy = Some(LazyDrag { source, pdinfo, target, reply: DOR_NODROP, pos, over_pending: false });
                if target != 0 {
                    // The window under the pointer is asked at once.
                    let over = wm.queue_lazy(target, LAZY_OVER, pdinfo, pos, DO_DEFAULT);
                    if let Some(l) = wm.drag.lazy.as_mut() { l.over_pending = over; }
                } else {
                    wm.lazy_drag_moved(pos);
                }
                Ok(again)
            }
        };
        match start {
            Err(code) => self.pm_fail(vcpu, code),
            Ok(again) => {
                if self.guest_read::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE)) == Some(0) {
                    self.write_out::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE), source);
                }
                if !again { self.show_lazy_pointer(true); }
                ApiResult::Normal(1)
            }
        }
    }

    /// `DrgCancelLazyDrag()`: end the lazy drag without a drop:
    /// `DM_DRAGLEAVE` to the window under the pointer, `DM_DROPNOTIFY(pdinfo,
    /// 0)` posted to the source. FALSE without one.
    pub(crate) fn drg_cancel_lazy_drag(&self, vcpu: u32) -> ApiResult {
        let ended = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let l = wm.drag.lazy.take();
            wm.drag.lazy_restore = None;
            if let Some(l) = l {
                if l.target != 0 { wm.queue_lazy(l.target, LAZY_LEAVE, l.pdinfo, l.pos, DO_DEFAULT); }
                wm.post_msg(l.source, DM_DROPNOTIFY, l.pdinfo, 0);
            }
            l
        };
        match ended {
            None => self.pm_fail(vcpu, PMERR_NOT_DRAGGING),
            Some(_) => { self.show_lazy_pointer(false); ApiResult::Normal(1) }
        }
    }

    /// `DrgLazyDrop(hwndTarget, ulOperation, pptlDrop)`: drop the lazy
    /// drag's set on `hwndTarget` at desktop point `*pptlDrop` with
    /// `ulOperation` (`DO_DEFAULT` keeps the `DRAGINFO`'s), whatever its
    /// last reply ("a drop choice from a menu"); the source is posted
    /// `DM_DROPNOTIFY` once `DM_DROP` ran. FALSE without a lazy drag or for
    /// a target or point that is not one.
    pub(crate) fn drg_lazy_drop(&self, vcpu: u32, target: u32, op: u32, pptl: u32) -> ApiResult {
        let pos = (self.guest_read::<i32>(pptl), self.guest_read::<i32>(pptl.wrapping_add(4)));
        let (Some(x), Some(y)) = pos else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        let op = op as u16;
        if ![DO_DEFAULT, super::pm_drag::DO_COPY, super::pm_drag::DO_MOVE, super::pm_drag::DO_LINK].contains(&op) {
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        }
        let dropped = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            match wm.drag.lazy {
                None => Err(PMERR_NOT_DRAGGING),
                Some(_) if !wm.is_window(target) => Err(PMERR_INVALID_HWND),
                Some(l) => {
                    wm.drag.lazy = None;
                    wm.drag.lazy_restore = None;
                    if l.target != 0 && l.target != target {
                        wm.queue_lazy(l.target, LAZY_LEAVE, l.pdinfo, (x, y), DO_DEFAULT);
                    }
                    Ok(wm.queue_lazy(target, LAZY_DROP, l.pdinfo, (x, y), op))
                }
            }
        };
        match dropped {
            Err(code) => self.pm_fail(vcpu, code),
            Ok(queued) => {
                self.show_lazy_pointer(false);
                ApiResult::Normal(queued as u32)
            }
        }
    }

    /// The `DM_*` message and call of lazy drag step `stage` for window
    /// `hwnd` at desktop `pos` (run on its thread): the position, and for
    /// a drop the operation, written into the `DRAGINFO` first. None when
    /// the drag set is gone or the window takes no part.
    pub(super) fn lazy_drag_step(&self, hwnd: u32, stage: u8, pdinfo: u32, pos: (i32, i32), op: u16)
        -> Option<super::pm_hook::CallStep> {
        let (known, local) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let local = wm.window_under(pos.0, pos.1).filter(|w| w.0 == hwnd).map_or((0, 0), |w| (w.1, w.2));
            (wm.drag.infos.contains_key(&pdinfo), local)
        };
        if !known { return None; }
        let msg = match stage { LAZY_OVER => DM_DRAGOVER, LAZY_DROP => DM_DROP, _ => DM_DRAGLEAVE };
        if msg != DM_DRAGLEAVE {
            self.write_out::<i16>(pdinfo.wrapping_add(DI_X_DROP), pos.0 as i16);
            self.write_out::<i16>(pdinfo.wrapping_add(DI_Y_DROP), pos.1 as i16);
        }
        if msg == DM_DROP && op != DO_DEFAULT {
            self.write_out::<u16>(pdinfo.wrapping_add(DI_OPERATION), op);
        }
        self.drag_step(hwnd, msg, pdinfo, pos, local, true)
    }

    /// Lazy drag step `stage` for window `hwnd` ran (`took_part`: the window
    /// was asked), `reply` its answer: a `DM_DRAGOVER`'s reply is kept (and
    /// the latest position asked about if the pointer moved meanwhile); after
    /// `DM_DROP` the source is posted `DM_DROPNOTIFY(pdinfo, hwnd)`.
    pub(super) fn lazy_drag_step_done(&self, hwnd: u32, stage: u8, pdinfo: u32, pos: (i32, i32), reply: u32,
                                      took_part: bool) {
        match stage {
            LAZY_OVER => {
                if took_part { self.container_drag_reply(hwnd, reply); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(mut l) = wm.drag.lazy.filter(|l| l.target == hwnd && l.pdinfo == pdinfo) else { return };
                l.reply = if took_part { reply & 0xFFFF } else { DOR_NEVERDROP };
                l.over_pending = false;
                if l.pos != pos && l.reply != DOR_NEVERDROP {
                    l.over_pending = wm.queue_lazy(hwnd, LAZY_OVER, pdinfo, l.pos, DO_DEFAULT);
                }
                wm.drag.lazy = Some(l);
            }
            LAZY_DROP => {
                let source = self.guest_read::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE)).unwrap_or(0);
                let wm = self.shared.window_mgr.lock_or_recover();
                if source != 0 && wm.drag.infos.contains_key(&pdinfo) {
                    wm.post_msg(source, DM_DROPNOTIFY, pdinfo, hwnd);
                }
            }
            _ => {
                if took_part { self.set_container_target(hwnd, None); }
            }
        }
    }

}

/// Button 2 went down at desktop `pos` with `ctrl` / `shift` / `alt`
/// held (the GUI thread): `WM_PICKUP` for the window under it, or a
/// lazy drop. Whether the press was taken (it then reaches no window).
pub fn lazy_drag_button(shared: &super::SharedState, pos: (i32, i32), ctrl: bool, shift: bool, alt: bool) -> bool {
    let mut wm = shared.window_mgr.lock_or_recover();
    match lazy_button(wm.drag.lazy.is_some(), ctrl, shift, alt) {
        LazyButton::Plain => false,
        LazyButton::Pickup => {
            let Some((hwnd, lx, ly)) = wm.window_under(pos.0, pos.1) else { return false };
            let mp1 = (lx as u16 as u32) | ((ly as u16 as u32) << 16);
            wm.post_msg(hwnd, WM_PICKUP, mp1, 0);
            true
        }
        LazyButton::Drop(op) => {
            let dropped = wm.lazy_drag_drop(pos, op);
            drop(wm);
            if dropped {
                let mgr = shared.pointers.lock_or_recover();
                let shape = mgr.shape(mgr.current()).unwrap_or(super::pm_pointer::system_shape(SPTR_ARROW));
                drop(mgr);
                let wm = shared.window_mgr.lock_or_recover();
                if let Some(tx) = &wm.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetPointer(Some(shape))); }
            }
            // A drop key held over a window that does not take the drop
            // still swallows the press: the lazy drag goes on.
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_2_picks_up_with_alt_and_drops_with_ctrl_or_shift() {
        assert_eq!(lazy_button(false, false, false, true), LazyButton::Pickup);
        assert_eq!(lazy_button(true, false, false, true), LazyButton::Pickup, "more objects during the drag");
        assert_eq!(lazy_button(false, true, false, false), LazyButton::Plain, "no lazy drag: an ordinary press");
        assert_eq!(lazy_button(true, true, false, false), LazyButton::Drop(super::super::pm_drag::DO_COPY));
        assert_eq!(lazy_button(true, false, true, false), LazyButton::Drop(super::super::pm_drag::DO_MOVE));
        assert_eq!(lazy_button(true, true, true, false), LazyButton::Drop(super::super::pm_drag::DO_LINK));
        assert_eq!(lazy_button(true, false, false, false), LazyButton::Plain);
    }

    /// `WinDefWindowProc` answers `WM_PICKUP` with TRUE and `DM_DROPNOTIFY`
    /// with 0 (the PM Reference's default processing).
    #[test]
    fn the_default_procedure_answers_the_lazy_drag_messages() {
        let l = Loader::new_mock();
        let hwnd = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("App".into(), HWND_DESKTOP, hmq)
        };
        assert!(matches!(l.def_window_proc(0, hwnd, WM_PICKUP, 0x0005_0004, 0), ApiResult::Normal(1)));
        assert!(matches!(l.def_window_proc(0, hwnd, DM_DROPNOTIFY, 0, 0), ApiResult::Normal(0)));
    }

    #[test]
    fn the_lazy_pointer_is_the_arrow_with_a_case() {
        let PointerShape::Image(img) = lazy_pointer() else { return };
        let arrow = crate::gui::assets::pointer(SystemPointer::Arrow).unwrap();
        assert_eq!((img.width, img.height, img.hot_x, img.hot_y), (arrow.width, arrow.height, arrow.hot_x, arrow.hot_y));
        assert_ne!(img.rgba, arrow.rgba, "the case is drawn on it");
        // Its upper left, where the arrow points, is unchanged.
        assert_eq!(img.rgba[..16], arrow.rgba[..16]);
        // The larger picture has the case too, in the same place.
        let (hi, plain) = (img.hi.as_ref().unwrap(), arrow.hi.as_ref().unwrap());
        assert_eq!((hi.w, hi.h), (plain.w, plain.h));
        assert_eq!(hi.argb[..4], plain.argb[..4]);
        let changed = |at: &dyn Fn(u32, u32) -> bool, w: u32, h: u32| {
            let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
            for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| at(x, y)) {
                (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
            }
            [l * 64 / w, t * 64 / h, r * 64 / w, b * 64 / h]
        };
        let small = changed(&|x, y| { let i = ((y * img.width + x) * 4) as usize; img.rgba[i..i + 4] != arrow.rgba[i..i + 4] }, img.width, img.height);
        let large = changed(&|x, y| { let i = (y * hi.w + x) as usize; hi.argb[i] != plain.argb[i] }, hi.w, hi.h);
        assert!(small.iter().zip(large).all(|(a, b)| a.abs_diff(b) <= 4), "{small:?} against {large:?}");
    }
}
