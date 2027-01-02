// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing windows: what a window is asked before it moves or changes its
//! size, and what it is told afterwards (ADR-0249, decision 4).
//!
//! `WinSetWindowPos` and `WinSetMultWindowPos` ask first:
//!
//! 1. `WM_ADJUSTWINDOWPOS` of each window that is to move or change its
//!    size, whose procedure may change the place (not with `SWP_NOADJUST`);
//! 2. `WM_CALCVALIDRECTS` of each window whose size changes, and of the
//!    client of such a frame, unless its class has `CS_SIZEREDRAW`: what of
//!    its picture stays valid, and where.
//!
//! Then the places change, and a frame that is minimized, maximized or
//! restored is asked `WM_MINMAXFRAME` (`pm_minmax.rs`).
//!
//! What the windows are told follows from comparing where a window was
//! before the call ([`WindowManager::placing`], called by everything that
//! moves, sizes, shows or hides one) with where it is when the call ends. So
//! no change goes untold, and two in one call are told as one:
//!
//! * `WM_WINDOWPOSCHANGED` with the new and the old `SWP`, to a window with
//!   a procedure of its own, whose default handling sends the window
//!   `WM_SIZE` and `WM_SHOW` ([`Loader::pos_changed_default`]);
//! * `WM_MOVE` to it and to those of its descendants that have
//!   `CS_MOVENOTIFY`.
//!
//! They are sent on the thread whose call made the change, before that call
//! returns; the windows of another thread are told on theirs, for which only
//! the calls that place or show a window wait. A change no call made (the
//! user's, the desktop server's) is told as a sent message to the window's
//! thread ([`SentKind::Placed`]).
//!
//! Warpine's own (unverified):
//! * a standard frame that is not subclassed is asked and told nothing
//!   itself; its client is told `WM_SHOW` for it;
//! * the client of a frame is not asked `WM_ADJUSTWINDOWPOS` (its place is
//!   the frame's to give), and a frame not `WM_CALCVALIDRECTS`;
//! * where the user or a state change sizes a window it is not asked: what
//!   the default answer keeps, stays;
//! * of a window's children those in the old rectangle go with its picture,
//!   as the page says, and those below it too: they went there when the
//!   window was made smaller, and would be lost when it is made larger.
//!
//! [`SentKind::Placed`]: super::pm_remote::SentKind::Placed

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_frame::{swp_words, Swp, SWP_WORDS};
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::pm_minmax::{pack_size, WinRect};
use super::pm_paint_style::{CS_MOVENOTIFY, MAX_ANCESTORS};
use super::pm_paint::{bounds_of, rect_difference, region_of_rect};
use super::pm_rect::Rectl;
use super::pm_remote::{SentKind, SentMessage};
use super::pm_types::WindowManager;
use crate::gui::surface::{DrawOp, Mix};
use crate::gui::region::{Region, SetOp};
use super::{ApiResult, Loader};

/// `WM_ADJUSTWINDOWPOS`: mp1 the `SWP` a window is to get.
pub const WM_ADJUSTWINDOWPOS: u32 = 0x0008;
/// `WM_CALCVALIDRECTS`: mp1 its old and new rectangle, mp2 the new `SWP`.
pub const WM_CALCVALIDRECTS: u32 = 0x0009;
/// `WM_SHOW`: mp1 whether the window is shown.
pub const WM_SHOW: u32 = 0x0005;
/// `WM_WINDOWPOSCHANGED`: mp1 the new and the old `SWP`, mp2 the answer to
/// `WM_ADJUSTWINDOWPOS` with what became of a frame.
pub const WM_WINDOWPOSCHANGED: u32 = 0x0055;

/// What became of a frame, in `WM_WINDOWPOSCHANGED`'s mp2.
const AWP_MINIMIZED: u32 = 0x0001_0000;
const AWP_MAXIMIZED: u32 = 0x0002_0000;
const AWP_RESTORED: u32 = 0x0004_0000;
const AWP_ACTIVATE: u32 = 0x0008_0000;
const AWP_DEACTIVATE: u32 = 0x0010_0000;

/// The answers to `WM_CALCVALIDRECTS`: what of the old picture stays, by
/// the edges of the window it keeps to.
const CVR_ALIGNLEFT: u32 = 0x0001;
const CVR_ALIGNRIGHT: u32 = 0x0004;
const CVR_ALIGNTOP: u32 = 0x0008;
const CVR_REDRAW: u32 = 0x0010;
/// The default handling's answer.
const CVR_DEFAULT: u32 = CVR_ALIGNTOP | CVR_ALIGNLEFT;

/// Words of the two `RECTL`s `WM_CALCVALIDRECTS` carries.
const TWO_RECTL_WORDS: usize = 8;

/// [`Owed::by`]: told on the window's own thread, by a sent message.
const ITS_THREAD: u32 = 0;

/// Where a window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    at: WinRect,
    shown: bool,
}

/// What a window is owed: where it was when it was told last.
#[derive(Debug, Clone, Copy)]
struct Owed {
    /// The windows are told in the order they began to change.
    seq: u64,
    old: Place,
    /// The `SWP_*` flags that do not follow from the places.
    fl: u32,
    /// `WM_WINDOWPOSCHANGED`'s mp2.
    awp: u32,
    /// Whose call tells it: a thread's number + 1, or [`ITS_THREAD`].
    by: u32,
    /// The call waits for another thread's window.
    waits: bool,
}

/// The windows that changed their place and were not told yet.
#[derive(Default)]
pub struct PlaceState {
    owed: HashMap<u32, Owed>,
    next: u64,
    /// How many of them a thread's call is to tell, with the windows told of
    /// their visible region, which any call may change. Read without the
    /// window manager's lock at the end of every call.
    to_tell: Arc<AtomicU32>,
    /// The size a window had when its frame was minimized, by which its
    /// children follow when it is a window again.
    before_minimized: HashMap<u32, (i32, i32)>,
    /// Standard frames made without a place that nobody has sized yet, with
    /// their number in the shell's cascade.
    unplaced: Vec<(u32, usize)>,
    /// The windows told of their visible region (`pm_visregion.rs`).
    pub(super) watched: super::pm_visregion::Watched,
}

/// A message a change of place owes a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceMsg {
    /// `WM_WINDOWPOSCHANGED`.
    Changed { new: Swp, old: Swp, awp: u32 },
    /// `WM_SIZE` to one of Warpine's own windows.
    Sized { old: (i32, i32), new: (i32, i32) },
    /// `WM_SHOW` to a frame's client.
    Shown(bool),
    /// `WM_MOVE`.
    Moved,
    /// `WM_VRNDISABLED` or `WM_VRNENABLED` (`pm_visregion.rs`) and its mp1.
    Region(u32, u32),
}

/// [`PlaceMsg`] `what` owed window `hwnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceNote {
    pub hwnd: u32,
    pub what: PlaceMsg,
    /// Waited for when the window is another thread's; else posted there.
    waits: bool,
}

/// The answer to `WM_CALCVALIDRECTS`: the `CVR_*` flags, and the old and the
/// new rectangle as the procedure left them (relative to the parent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Valid {
    pub align: u32,
    pub old: Rectl,
    pub new: Rectl,
}

impl Valid {
    /// Nothing of the picture stays.
    pub const NONE: Valid = Valid { align: CVR_REDRAW, old: Rectl::new(0, 0, 0, 0), new: Rectl::new(0, 0, 0, 0) };
}

/// What of a window's picture stays when its size changes: it goes
/// `(dx, dy)` further, and `kept` of the window is valid then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Kept {
    pub dx: i32,
    pub dy: i32,
    pub kept: Rectl,
}

/// The windows one call places, while they are asked.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlaceJob {
    asks: Vec<PlaceAsk>,
    /// The entry of `asks` each step of the chain is about.
    about: Vec<usize>,
    /// `WinSetMultWindowPos`: the clients of all frames that change their
    /// state are asked before the first one does.
    together: bool,
    /// `WinCreateWindow`: the window it made, the call's result (TRUE for
    /// the others).
    made: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PlaceAsk {
    swp: Swp,
    awp: u32,
    valid: Option<Valid>,
}

fn rect_of(at: WinRect) -> Rectl {
    Rectl::new(at.x, at.y, at.x.saturating_add(at.cx), at.y.saturating_add(at.cy))
}

/// What of a window stays valid that goes from size `old` to `new`, by the
/// procedure's answer (none: the default one's).
pub(super) fn kept_of(old: (i32, i32), new: (i32, i32), valid: Option<Valid>) -> Kept {
    let align = valid.map_or(CVR_DEFAULT, |v| v.align);
    let whole = Rectl::new(0, 0, new.0, new.1);
    let nothing = Rectl::new(0, 0, 0, 0);
    if align & CVR_REDRAW != 0 { return Kept { dx: 0, dy: 0, kept: nothing }; }
    if let Some(v) = valid && align == 0 {
        // The rectangles say it: the picture in the old one goes into the
        // new one, both from their bottom-left corner (Warpine's own).
        // (Any numbers of the program's; no picture goes further than a
        // window can.)
        let by = |to: i32, from: i32| to.saturating_sub(from).clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
        let (dx, dy) = (by(v.new.x_left, v.old.x_left), by(v.new.y_bottom, v.old.y_bottom));
        let kept = v.old.offset(dx, dy).intersect(&v.new).and_then(|r| r.intersect(&whole)).unwrap_or(nothing);
        return Kept { dx, dy, kept };
    }
    let dx = if align & (CVR_ALIGNRIGHT | CVR_ALIGNLEFT) == CVR_ALIGNRIGHT { new.0 - old.0 } else { 0 };
    let dy = if align & CVR_ALIGNTOP != 0 { new.1 - old.1 } else { 0 };
    let kept = Rectl::new(0, 0, old.0, old.1).offset(dx, dy).intersect(&whole).unwrap_or(nothing);
    Kept { dx, dy, kept }
}

impl WindowManager {
    /// The count of windows a call is to tell, for the end of every call.
    pub fn places_to_tell(&self) -> Arc<AtomicU32> { Arc::clone(&self.place.to_tell) }

    fn place_of(&self, hwnd: u32) -> Option<Place> {
        let w = self.get_window(hwnd)?;
        Some(Place { at: WinRect { x: w.x, y: w.y, cx: w.cx, cy: w.cy }, shown: self.ws_visible(hwnd) })
    }

    pub(super) fn recount_places(&self) {
        let n = self.place.owed.values().filter(|o| o.by != ITS_THREAD).count() + self.place.watched.len();
        self.place.to_tell.store(n as u32, Ordering::Relaxed);
    }

    /// Window `hwnd` is about to be moved, sized, shown or hidden: it is
    /// told what changed when the call ends, or on its own thread when this
    /// is no thread's call. Called before the change, under the same lock.
    pub fn placing(&mut self, hwnd: u32) {
        let by = super::interrupt::own_vcpu().map_or(ITS_THREAD, |tid| tid + 1);
        if let Some(o) = self.place.owed.get_mut(&hwnd) {
            // A message that is on its way finds nothing then.
            if o.by == ITS_THREAD && by != ITS_THREAD { o.by = by; self.recount_places(); }
            return;
        }
        let Some(old) = self.place_of(hwnd) else { return };
        self.place.next += 1;
        let owed = Owed { seq: self.place.next, old, fl: 0, awp: 0, by, waits: false };
        if by == ITS_THREAD {
            self.owe_its_thread(hwnd, owed);
        } else {
            self.place.owed.insert(hwnd, owed);
            self.recount_places();
        }
    }

    /// `hwnd`, which is being placed ([`Self::placing`]), is also told `fl`
    /// and `awp`.
    fn placed_as(&mut self, hwnd: u32, fl: u32, awp: u32) {
        if let Some(o) = self.place.owed.get_mut(&hwnd) { o.fl |= fl; o.awp |= awp; }
    }

    /// Frame `frame`'s state changes as `op` says.
    pub(super) fn placing_state(&mut self, frame: u32, op: u32) {
        self.placing(frame);
        let awp = match op { SWP_MINIMIZE => AWP_MINIMIZED, SWP_MAXIMIZE => AWP_MAXIMIZED, _ => AWP_RESTORED };
        self.placed_as(frame, op, awp);
    }

    /// What thread `tid`'s call has done so far is a placing or showing it
    /// was asked for: it waits for the windows of other threads.
    pub(super) fn place_waits(&mut self, tid: u32) {
        for o in self.place.owed.values_mut().filter(|o| o.by == tid + 1) { o.waits = true; }
    }

    /// `hwnd` is new: it has been told nothing yet, and is not told of what
    /// led to its first place (`WM_SIZE`, "not sent by `WinCreateWindow`").
    pub(super) fn place_is_new(&mut self, hwnd: u32) {
        if self.place.owed.remove(&hwnd).is_some() { self.recount_places(); }
    }

    /// The new client `hwnd` of a frame the shell placed: the frame was
    /// made without a size, and got one after `WM_CREATE`.
    pub(super) fn first_size(&mut self, tid: u32, hwnd: u32) {
        let Some(mut old) = self.place_of(hwnd).filter(|p| p.at.cx > 0 || p.at.cy > 0) else { return };
        (old.at.cx, old.at.cy) = (0, 0);
        self.place.next += 1;
        self.place.owed.insert(hwnd, Owed { seq: self.place.next, old, fl: 0, awp: 0, by: tid + 1, waits: false });
        self.recount_places();
    }

    /// `owed` is told to `hwnd` on its own thread.
    fn owe_its_thread(&mut self, hwnd: u32, mut owed: Owed) {
        owed.by = ITS_THREAD;
        let queue = self.get_window(hwnd).and_then(|_| self.find_hmq_for_hwnd(hwnd));
        let Some(hmq) = queue else { return };
        self.place.owed.insert(hwnd, owed);
        if !self.queue_sent(hmq, SentMessage { id: None, hwnd, kind: SentKind::Placed }) {
            // As many wait as a queue holds: its thread reads nothing.
            self.place.owed.remove(&hwnd);
        }
    }

    /// What `tid`'s call owes the windows it placed, in order; those of
    /// other threads that it does not wait for are told there.
    pub(super) fn owed_places(&mut self, tid: u32) -> Vec<PlaceNote> {
        let mut mine: Vec<(u64, u32)> = self.place.owed.iter().filter(|(_, o)| o.by == tid + 1).map(|(&h, o)| (o.seq, h)).collect();
        mine.sort_unstable();
        let own = self.thread_queue(tid);
        let (mut notes, mut moved) = (Vec::new(), Vec::new());
        for (_, hwnd) in mine {
            let Some(o) = self.place.owed.remove(&hwnd) else { continue };
            let its = self.get_window(hwnd).map_or(0, |w| w.hmq);
            if its != 0 && Some(its) != own && !o.waits {
                self.owe_its_thread(hwnd, o);
            } else {
                self.place_notes(hwnd, &o, &mut notes, &mut moved);
            }
        }
        self.recount_places();
        notes.extend(moved);
        notes.extend(self.region_notes(own));
        notes
    }

    /// What the windows of queue `own` that asked are to be told of their
    /// visible regions.
    fn region_notes(&mut self, own: Option<u32>) -> Vec<PlaceNote> {
        self.owed_regions(own).into_iter().map(|(hwnd, msg, mp1)| PlaceNote { hwnd, what: PlaceMsg::Region(msg, mp1), waits: false }).collect()
    }

    /// What is owed `hwnd` itself (into `notes`), and the windows that hear
    /// `WM_MOVE` with it (into `moved`, each once).
    fn place_notes(&self, hwnd: u32, o: &Owed, notes: &mut Vec<PlaceNote>, moved: &mut Vec<PlaceNote>) {
        let Some(now) = self.place_of(hwnd) else { return };
        let (old, waits) = (o.old, o.waits);
        let mut fl = o.fl;
        if (now.at.x, now.at.y) != (old.at.x, old.at.y) { fl |= SWP_MOVE; }
        if (now.at.cx, now.at.cy) != (old.at.cx, old.at.cy) { fl |= SWP_SIZE; }
        if now.shown != old.shown { fl |= if now.shown { SWP_SHOW } else { SWP_HIDE }; }
        if fl == 0 && o.awp == 0 { return; }
        let swp = |at: WinRect, fl: u32| Swp { fl, x: at.x, y: at.y, cx: at.cx, cy: at.cy, behind: 0, hwnd };
        let frame = self.is_frame_window(hwnd);
        let what = if self.own_proc(hwnd) != 0 {
            Some(PlaceMsg::Changed { new: swp(now.at, fl), old: swp(old.at, 0), awp: o.awp })
        } else if frame {
            (now.shown != old.shown).then_some(PlaceMsg::Shown(now.shown))
        } else {
            (fl & SWP_SIZE != 0).then_some(PlaceMsg::Sized { old: (old.at.cx, old.at.cy), new: (now.at.cx, now.at.cy) })
        };
        notes.extend(what.map(|what| PlaceNote { hwnd, what, waits }));
        if fl & SWP_MOVE == 0 { return; }
        let mut below = vec![hwnd];
        while let Some(h) = below.pop() {
            let Some(w) = self.get_window(h) else { continue };
            below.extend(w.children.iter().rev());
            let tells = self.own_proc(h) != 0
                && (h == hwnd || self.get_class(&w.class_name).is_some_and(|c| c.style & CS_MOVENOTIFY != 0));
            if tells && !moved.iter().any(|n| n.hwnd == h) { moved.push(PlaceNote { hwnd: h, what: PlaceMsg::Moved, waits }); }
        }
    }

    /// What is owed `hwnd` on its own thread, taken.
    fn placed_notes(&mut self, hwnd: u32) -> Vec<PlaceNote> {
        let own = self.find_hmq_for_hwnd(hwnd);
        if self.place.owed.get(&hwnd).is_none_or(|o| o.by != ITS_THREAD) { return self.region_notes(own); }
        let Some(o) = self.place.owed.remove(&hwnd) else { return self.region_notes(own) };
        let (mut notes, mut moved) = (Vec::new(), Vec::new());
        self.place_notes(hwnd, &o, &mut notes, &mut moved);
        notes.extend(moved);
        notes.extend(self.region_notes(own));
        notes
    }

    /// What `tid`'s call owes is told by each window's own thread instead:
    /// the call waits for a message, or its thread is gone.
    /// Whether anything was owed.
    pub(super) fn defer_places(&mut self, tid: u32) -> bool {
        let mine: Vec<u32> = self.place.owed.iter().filter(|(_, o)| o.by == tid + 1).map(|(&h, _)| h).collect();
        for &h in &mine {
            if let Some(o) = self.place.owed.remove(&h) { self.owe_its_thread(h, o); }
        }
        self.recount_places();
        !mine.is_empty()
    }

    /// Windows are gone: they are told nothing more.
    pub(super) fn places_gone(&mut self, gone: &dyn Fn(&u32) -> bool) {
        self.place.owed.retain(|h, _| !gone(h));
        self.place.before_minimized.retain(|h, _| !gone(h));
        self.place.unplaced.retain(|(h, _)| !gone(h));
        self.place.watched.forget(gone);
        self.recount_places();
    }

    /// Standard frame `frame`, the `n`-th, was made without a place: "with
    /// zero width and depth", for the program to give it one.
    pub(super) fn made_without_place(&mut self, frame: u32, n: usize) {
        self.place.unplaced.push((frame, n));
    }

    /// Thread `tid` with queue `hmq` looks for messages: a frame of its own
    /// that is to be seen and was given no size gets the place the shell
    /// gives one made with `FCF_SHELLPOSITION`. Nobody could ever see or use
    /// it otherwise, and programs built with Warpine's SDK up to 0.8 left
    /// the flag out and were shown (ADR-0243; unverified: Warpine's own).
    pub(super) fn place_unplaced(&mut self, tid: u32, hmq: u32) {
        if self.place.unplaced.is_empty() { return; }
        let ready: Vec<(u32, usize)> = self.place.unplaced.iter().copied()
            .filter(|&(h, _)| self.get_window(h).is_some_and(|w| w.visible && w.hmq == hmq)).collect();
        if ready.is_empty() { return; }
        self.place.unplaced.retain(|u| !ready.contains(u));
        for (frame, n) in ready {
            if self.get_window(frame).is_none_or(|w| w.cx > 0 || w.cy > 0) { continue; }
            let (cx, cy) = (FRAME_DEFAULT_CX, FRAME_DEFAULT_CY);
            let (x, y) = default_frame_pos(n, cx, cy, self.work_area());
            self.put_frame(frame, WinRect { x, y, cx, cy }, None);
        }
        // Told before the message this call returns.
        self.defer_places(tid);
    }

    /// Give frame `frame` place `at` with all that goes with it: its menu
    /// bar, controls and client laid out, its surface sized, its client's
    /// picture kept as `valid` says, the frames it owns moved with it.
    pub fn put_frame(&mut self, frame: u32, at: WinRect, valid: Option<Valid>) {
        self.placing(frame);
        let Some(w) = self.get_window_mut(frame) else { return };
        let old = WinRect { x: w.x, y: w.y, cx: w.cx, cy: w.cy };
        (w.x, w.y, w.cx, w.cy) = (at.x, at.y, at.cx, at.cy);
        self.mark_dirty(frame);
        if (old.cx, old.cy) != (at.cx, at.cy) { self.frame_laid_out(frame, (old.cx, old.cy), valid); }
        self.carry_owned(frame, old, at);
    }

    /// Lay out frame `frame`, whose size was `was`, again, and have its
    /// surface follow; its client's picture is kept as `valid` says.
    pub(super) fn frame_laid_out(&mut self, frame: u32, was: (i32, i32), valid: Option<Valid>) {
        let client = self.frame_msg_target(frame);
        let size = |wm: &Self, h: u32| wm.get_window(h).map_or((0, 0), |w| (w.cx, w.cy));
        let old = if client == frame { was } else { size(self, client) };
        let surface = self.layout_frame(frame);
        let new = size(self, client);
        let kept = self.kept_by(client, old, new, valid);
        if let Some(s) = self.surfaces.get(&frame) {
            s.lock_or_recover().resize_moved(surface.0.max(1) as u32, surface.1.max(1) as u32, kept.dx, kept.dy);
        }
        self.fill_bars_corner(frame);
        if old != new { self.resized(client, old, new, kept); }
    }

    /// Where a frame's two scroll bars meet is nobody's: the frame itself
    /// is seen there.
    pub(super) fn fill_bars_corner(&self, frame: u32) {
        let Some(l) = self.frame_shape(frame).map(|s| super::pm_frame::format_frame(&s)) else { return };
        let (Some(v), Some(h), Some(s)) = (l.vscroll, l.hscroll, self.surfaces.get(&frame)) else { return };
        let color = self.sys_colors.get(SYSCLR_DIALOGBACKGROUND).unwrap_or_default();
        s.lock_or_recover().draw(DrawOp::Box { x1: v.x, y1: h.y, x2: v.x + v.cx - 1, y2: h.y + h.cy - 1, color, fill: true, mix: Mix::Overpaint });
    }

    /// What stays of window `hwnd` that goes from size `old` to `new`: all
    /// of it is painted again with `CS_SIZEREDRAW`, for a dialog, one of
    /// Warpine's own windows and a minimized one.
    pub(super) fn kept_by(&self, hwnd: u32, old: (i32, i32), new: (i32, i32), valid: Option<Valid>) -> Kept {
        let minimized = self.minmax_state(self.client_to_frame(hwnd)) & WS_MINIMIZED != 0;
        let whole = self.size_redraw(hwnd) || minimized || old.0 <= 0 || old.1 <= 0
            || self.place.before_minimized.contains_key(&hwnd);
        kept_of(old, new, if whole { Some(Valid::NONE) } else { valid })
    }

    /// `hwnd` went from size `old` to `new`, `kept` of its picture valid:
    /// its children go with the picture, the rest is painted again.
    pub(super) fn resized(&mut self, hwnd: u32, old: (i32, i32), new: (i32, i32), kept: Kept) {
        let minimized = self.minmax_state(self.client_to_frame(hwnd)) & WS_MINIMIZED != 0;
        let (mut shift, mut size) = ((kept.dx, kept.dy), old);
        if minimized {
            self.place.before_minimized.entry(hwnd).or_insert(old);
        } else if let Some(was) = self.place.before_minimized.remove(&hwnd)
            && !self.size_redraw(hwnd) && was.0 > 0 && was.1 > 0 {
            // From the size its children were placed for.
            let k = kept_of(was, new, None);
            (shift, size) = ((k.dx, k.dy), was);
        }
        if shift != (0, 0) {
            // "Any child windows intersecting the source rectangle": one made
            // where the window does not reach yet stays there. One below it
            // went there with the picture when the window was made smaller,
            // and comes back with it.
            let goes = |w: &super::pm_types::OS2Window| {
                (w.x < size.0 && w.x.saturating_add(w.cx.max(1)) > 0 && w.y < size.1) || w.y.saturating_add(w.cy.max(1)) <= 0
            };
            for c in self.get_window(hwnd).map(|w| w.children.clone()).unwrap_or_default() {
                if !self.get_window(c).is_some_and(goes) { continue; }
                self.placing(c);
                if let Some(w) = self.get_window_mut(c) {
                    let (x, y, ..) = super::pm_create::bound_window_geometry(w.x.saturating_add(shift.0), w.y.saturating_add(shift.1), 0, 0);
                    (w.x, w.y) = (x, y);
                }
            }
        }
        if (kept.dx, kept.dy) != (0, 0) { self.shift_update_region(hwnd, kept.dx, kept.dy); }
        self.invalidate_resized(hwnd, new, kept.kept);
    }

    /// Whether `hwnd` is a frame window, or a dialog, that stands on the
    /// desktop among the others.
    fn is_desktop_frame(&self, hwnd: u32) -> bool {
        self.is_frame_window(hwnd) && !self.is_embedded_dialog(hwnd)
            && self.get_window(hwnd).is_some_and(|w| w.parent == HWND_DESKTOP || w.parent == 0)
    }

    /// Frame `frame` went from `old` to `new`: the frames it or its client
    /// owns go with it, by its top-left corner, and theirs with them. Not one made with
    /// `FCF_NOMOVEWITHOWNER`, nor a minimized one.
    pub(super) fn carry_owned(&mut self, frame: u32, old: WinRect, new: WinRect) {
        let top = |r: WinRect| r.y.saturating_add(r.cy);
        let (dx, dy) = (new.x.saturating_sub(old.x), top(new).saturating_sub(top(old)));
        // (A minimized frame's are hidden with it.)
        if (dx, dy) == (0, 0) || !self.is_desktop_frame(frame) || self.minmax_state(frame) & WS_MINIMIZED != 0 { return; }
        let mut carried = HashSet::from([frame]);
        let mut owners = vec![frame];
        while let Some(o) = owners.pop() {
            let client = self.frame_msg_target(o);
            let owned: Vec<u32> = self.windows().filter(|w| w.owner != 0 && (w.owner == o || w.owner == client))
                .filter(|w| w.frame_flags & FCF_NOMOVEWITHOWNER == 0 && w.style & WS_MINIMIZED == 0)
                .map(|w| w.handle).filter(|&h| self.is_desktop_frame(h)).collect();
            for h in owned {
                if !carried.insert(h) { continue; }
                self.placing(h);
                if let Some(w) = self.get_window_mut(h) {
                    let (x, y, ..) = super::pm_create::bound_window_geometry(w.x.saturating_add(dx), w.y.saturating_add(dy), 0, 0);
                    (w.x, w.y) = (x, y);
                }
                self.mark_dirty(h);
                owners.push(h);
            }
        }
    }

    /// Make the change `swp` asks of its window, as [`Loader::place_windows`]
    /// says, its place bounded. Returns the state change still to be made,
    /// with its target, for a frame that is minimized, maximized or restored.
    pub(super) fn put_window(&mut self, swp: &Swp, awp: u32, valid: Option<Valid>) -> Option<(u32, WinRect)> {
        let Swp { mut fl, behind, hwnd, .. } = *swp;
        let was = self.place_of(hwnd)?.at;
        let (x, y, cx, cy) = super::pm_create::bound_window_geometry(swp.x, swp.y, swp.cx, swp.cy);
        // SWP_MINIMIZE / SWP_MAXIMIZE / SWP_RESTORE of a frame: its place
        // comes from the state change, which is made after the rest, once
        // the client has been asked.
        let minmax = super::pm_minmax::state_change(fl).and_then(|op| {
            let (pos, size) = ((fl & SWP_MOVE != 0).then_some((x, y)), (fl & SWP_SIZE != 0).then_some((cx, cy)));
            self.begin_minmax(hwnd, op, pos, size).map(|t| (op, t))
        });
        if minmax.is_some() { fl &= !(SWP_MOVE | SWP_SIZE); }
        let at = WinRect {
            x: if fl & SWP_MOVE != 0 { x } else { was.x }, y: if fl & SWP_MOVE != 0 { y } else { was.y },
            cx: if fl & SWP_SIZE != 0 { cx } else { was.cx }, cy: if fl & SWP_SIZE != 0 { cy } else { was.cy },
        };
        let redraw = fl & SWP_NOREDRAW == 0;
        // The size it wants, be it none.
        if fl & SWP_SIZE != 0 { self.place.unplaced.retain(|&(h, _)| h != hwnd); }
        if at != was || awp != 0 || fl & (SWP_SHOW | SWP_HIDE | SWP_ZORDER | SWP_ACTIVATE | SWP_DEACTIVATE) != 0 {
            self.placing(hwnd);
            self.placed_as(hwnd, 0, awp);
        }
        if self.is_frame_window(hwnd) {
            if at != was { self.put_frame(hwnd, at, valid); }
        } else if at != was {
            self.put_child(hwnd, was, at, valid, redraw);
        }
        // SWP_ACTIVATE says whether a new frame becomes active. One of a
        // program that has no active frame does without it, or nobody
        // could type into the program's only window (unverified:
        // Warpine's own).
        let mut starts = false;
        if fl & (SWP_SHOW | SWP_HIDE) != 0 {
            self.set_shown(hwnd, fl & SWP_HIDE == 0, redraw);
            starts = fl & SWP_HIDE == 0 && self.first_seen(hwnd) && self.focused_hwnd() == 0;
            self.mark_dirty(hwnd);
            self.frame_visibility_changed(hwnd);
        }
        let on_desktop = self.is_desktop_frame(hwnd);
        if fl & SWP_ZORDER != 0 && behind != 0 {
            if on_desktop {
                match behind {
                    HWND_TOP => self.z_push_top(hwnd),
                    HWND_BOTTOM => self.z_push_bottom(hwnd),
                    behind => self.z_insert_behind(hwnd, behind),
                }
            } else if self.get_window(hwnd).is_some_and(|w| w.parent != HWND_DESKTOP && w.parent != 0) {
                // A child among its siblings (round seven P2).
                self.restack_child(hwnd, behind);
            }
            self.placed_as(hwnd, SWP_ZORDER, 0);
        }
        if on_desktop && (fl & SWP_ACTIVATE != 0 || starts && fl & SWP_DEACTIVATE == 0) {
            // On top of the others unless its place there is given.
            self.activate_frame(hwnd, fl & SWP_ZORDER == 0);
            self.placed_as(hwnd, SWP_ACTIVATE, AWP_ACTIVATE);
        } else if on_desktop && fl & SWP_DEACTIVATE != 0 {
            self.activate_next_frame(hwnd);
            if fl & SWP_ZORDER == 0 { self.z_push_bottom(hwnd); }
            self.placed_as(hwnd, SWP_DEACTIVATE, AWP_DEACTIVATE);
        }
        self.mark_dirty(hwnd);
        minmax
    }

    /// Window `hwnd`, drawn into its frame's picture (no frame), goes from
    /// `was` to `at`: what it uncovers is painted by its parent and the
    /// windows there, and it paints itself where it now is.
    fn put_child(&mut self, hwnd: u32, was: WinRect, at: WinRect, valid: Option<Valid>, redraw: bool) {
        if let Some(w) = self.get_window_mut(hwnd) { (w.x, w.y, w.cx, w.cy) = (at.x, at.y, at.cx, at.cy); }
        let (old, new) = ((was.cx, was.cy), (at.cx, at.cy));
        if old != new {
            // Combination boxes, spin buttons, list boxes and MLEs place their parts.
            self.layout_combo(hwnd);
            self.layout_spin(hwnd);
            self.layout_mle_bars(hwnd);
            self.layout_list_bar(hwnd);
            if self.surfaces.contains_key(&hwnd) { self.resize_surface(hwnd, at.cx, at.cy); }
        }
        let mut kept = match old == new {
            true => Kept { dx: 0, dy: 0, kept: Rectl::new(0, 0, new.0, new.1) },
            false => self.kept_by(hwnd, old, new, valid),
        };
        let parent = self.get_window(hwnd).map_or(0, |w| w.parent);
        let seen = redraw && parent != HWND_DESKTOP && parent != 0 && self.is_window_visible(hwnd);
        let carried = if seen { self.carry_picture(hwnd, was, at, &kept) } else { None };
        kept.kept = carried.unwrap_or(Rectl::new(0, 0, 0, 0));
        if old != new {
            self.resized(hwnd, old, new, kept);
        } else if seen {
            for part in rect_difference(&Rectl::new(0, 0, new.0, new.1), &kept.kept) { self.invalidate(hwnd, Some(part), true); }
        }
        if !seen { return; }
        if carried.is_some() {
            for part in rect_difference(&rect_of(was), &rect_of(at)) { self.uncover(parent, part); }
        } else {
            self.uncover(parent, rect_of(was));
        }
        // What waits to be painted in the parent is painted under it: it
        // paints there after its parent.
        let waiting = self.get_window(parent).and_then(|p| Region::combine(&p.update, &region_of_rect(&rect_of(at)), SetOp::And));
        let waiting = waiting.map_or(rect_of(at), |r| bounds_of(&r));
        if !waiting.is_empty() {
            self.invalidate(hwnd, Some(waiting.offset(at.x.saturating_neg(), at.y.saturating_neg())), true);
        }
    }

    /// What `kept` says stays of the picture of `hwnd` goes along in its
    /// frame's picture. Returns what of the window is right then, in its own
    /// coordinates: only what was seen before and is now. `None` when
    /// another window lies over the one or the other place, for then the
    /// picture there is not all the window's.
    fn carry_picture(&mut self, hwnd: u32, was: WinRect, at: WinRect, kept: &Kept) -> Option<Rectl> {
        if kept.kept.is_empty() || self.is_update_disabled(hwnd) { return None; }
        let (dx, dy) = (at.x.checked_sub(was.x)?.checked_add(kept.dx)?, at.y.checked_sub(was.y)?.checked_add(kept.dy)?);
        // Both in the coordinates of the window at hand, from the parent up
        // to the frame.
        let mut to = kept.kept.offset(at.x, at.y);
        let mut from = to.offset(dx.checked_neg()?, dy.checked_neg()?);
        let (mut below, mut origin) = (hwnd, (at.x, at.y));
        let frame = self.find_frame_for_hwnd(hwnd);
        for _ in 0..MAX_ANCESTORS {
            let over = self.get_window(below)?.parent;
            let w = self.get_window(over)?;
            let own = Rectl::new(0, 0, w.cx, w.cy);
            (from, to) = (from.intersect(&own)?, to.intersect(&own)?);
            let hidden = w.children.iter().filter(|&&c| c != below).filter_map(|&c| self.get_window(c)).any(|c| {
                let r = Rectl::new(c.x, c.y, c.x.saturating_add(c.cx), c.y.saturating_add(c.cy));
                c.visible && (r.intersect(&from).is_some() || r.intersect(&to).is_some())
            });
            if hidden { return None; }
            if over == frame { break; }
            (below, origin) = (over, (origin.0.checked_add(w.x)?, origin.1.checked_add(w.y)?));
            (from, to) = (from.offset(w.x, w.y), to.offset(w.x, w.y));
        }
        let to = from.offset(dx, dy).intersect(&to)?;
        let stays = to.offset(origin.0.checked_neg()?, origin.1.checked_neg()?);
        if (dx, dy) != (0, 0) {
            // (A dialog's picture begins inside its border.)
            let (ax, ay, ..) = self.get_abs_rect_in_frame(hwnd);
            let d = stays.offset(ax, ay);
            self.frame_surface(frame)?.lock_or_recover().scroll(d.x_left, d.y_bottom, d.x_right, d.y_top, dx, dy);
        }
        Some(stays)
    }
}

impl Loader {
    /// `WinSetWindowPos` (`swps` one) and `WinSetMultWindowPos`, checked:
    /// ask the windows, place them in order, then make the state changes
    /// their clients let happen. TRUE.
    ///
    /// "First redundancy checks": a window that is shown, hidden or has the
    /// size already is not asked for it.
    pub(super) fn place_windows(&self, tid: u32, swps: Vec<Swp>, together: bool) -> ApiResult {
        let mut job = PlaceJob { asks: Vec::new(), about: Vec::new(), together, made: None };
        let mut steps = Vec::new();
        {
            let wm = self.shared.window_mgr.lock_or_recover();
            for (i, mut swp) in swps.into_iter().enumerate() {
                (swp.x, swp.y, swp.cx, swp.cy) = super::pm_create::bound_window_geometry(swp.x, swp.y, swp.cx, swp.cy);
                if let Some(now) = wm.place_of(swp.hwnd) {
                    let state = super::pm_minmax::state_change(swp.fl).is_some();
                    if (now.at.cx, now.at.cy) == (swp.cx, swp.cy) && !state { swp.fl &= !SWP_SIZE; }
                    if now.shown { swp.fl &= !SWP_SHOW; } else { swp.fl &= !SWP_HIDE; }
                }
                let pfn = wm.own_proc(swp.hwnd);
                if pfn != 0 && swp.fl & (SWP_MOVE | SWP_SIZE) != 0 && swp.fl & SWP_NOADJUST == 0 {
                    steps.push(CallStep::ask_block(pfn, swp.hwnd, WM_ADJUSTWINDOWPOS, swp_words(&swp).to_vec(), 0));
                    job.about.push(i);
                }
                job.asks.push(PlaceAsk { swp, awp: 0, valid: None });
            }
        }
        if steps.is_empty() { return self.place_measured(tid, job); }
        self.start_place_chain(tid, steps, job, ChainThen::PlaceAdjusted)
    }

    /// `WM_CREATE` has returned to `WinCreateWindow` for `hwnd`:
    /// `WM_ADJUSTWINDOWPOS`, sent "after the `WM_CREATE` message, and before
    /// the window is displayed", with the place it was given. `None` for a
    /// window that is not asked: a standard window's frame.
    pub(super) fn ask_new_window(&self, tid: u32, hwnd: u32) -> Option<Box<CallChain>> {
        let (pfn, swp) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let at = wm.place_of(hwnd)?.at;
            (wm.own_proc(hwnd), Swp { fl: SWP_SIZE | SWP_MOVE, x: at.x, y: at.y, cx: at.cx, cy: at.cy, behind: HWND_TOP, hwnd })
        };
        if pfn == 0 { return None; }
        let step = CallStep::ask_block(pfn, hwnd, WM_ADJUSTWINDOWPOS, swp_words(&swp).to_vec(), 0);
        let job = PlaceJob { asks: vec![PlaceAsk { swp, awp: 0, valid: None }], about: vec![0], together: false, made: Some(hwnd) };
        match self.start_place_chain(tid, vec![step], job, ChainThen::PlaceAdjusted) {
            ApiResult::CallChain(chain) => Some(chain),
            _ => None,
        }
    }

    fn start_place_chain(&self, tid: u32, steps: Vec<CallStep>, job: PlaceJob, then: ChainThen) -> ApiResult {
        let mut chain = CallChain::new(tid, steps, false, then).positional();
        chain.place = Some(Box::new(job));
        chain.keeps_blocks = true;
        self.start_chain(chain)
    }

    /// `WM_ADJUSTWINDOWPOS` was answered: the places as the procedures left
    /// them.
    pub(super) fn place_adjusted(&self, chain: &CallChain) -> ApiResult {
        let Some(mut job) = chain.place.as_deref().cloned() else { return ApiResult::Normal(1) };
        let wm = self.shared.window_mgr.lock_or_recover();
        for ((i, &awp), block) in std::mem::take(&mut job.about).into_iter().zip(&chain.results).zip(&chain.blocks) {
            let Some(ask) = job.asks.get_mut(i) else { continue };
            ask.awp = awp;
            let Some(new) = block.first_chunk::<SWP_WORDS>().map(Swp::from_words) else { continue };
            (ask.swp.x, ask.swp.y, ask.swp.cx, ask.swp.cy) = super::pm_create::bound_window_geometry(new.x, new.y, new.cx, new.cy);
            // "It can change ... the hwndInsertBehind field".
            if new.behind == HWND_TOP || new.behind == HWND_BOTTOM || wm.is_window(new.behind) { ask.swp.behind = new.behind; }
        }
        drop(wm);
        self.place_measured(chain.tid, job)
    }

    /// The places are settled: ask what of the pictures stays.
    fn place_measured(&self, tid: u32, mut job: PlaceJob) -> ApiResult {
        let mut steps = Vec::new();
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            for (i, ask) in job.asks.iter().enumerate() {
                let Some((hwnd, old, new)) = wm.sized_by(&ask.swp) else { continue };
                let mut swp = ask.swp;
                (swp.hwnd, swp.x, swp.y, swp.cx, swp.cy) = (hwnd, new.x, new.y, new.cx, new.cy);
                let words = |r: Rectl| [r.x_left as u32, r.y_bottom as u32, r.x_right as u32, r.y_top as u32];
                let mut block = [words(rect_of(old)), words(rect_of(new))].concat();
                block.extend(swp_words(&swp));
                let pfn = wm.own_proc(hwnd);
                steps.push(CallStep::ask_block(pfn, hwnd, WM_CALCVALIDRECTS, block, 4 * TWO_RECTL_WORDS as u8));
                job.about.push(i);
            }
        }
        if steps.is_empty() { return self.place_apply(tid, &job); }
        self.start_place_chain(tid, steps, job, ChainThen::PlaceMeasured)
    }

    /// `WM_CALCVALIDRECTS` was answered: the windows are placed.
    pub(super) fn place_answered(&self, chain: &CallChain) -> ApiResult {
        let Some(mut job) = chain.place.as_deref().cloned() else { return ApiResult::Normal(1) };
        for ((i, &align), block) in std::mem::take(&mut job.about).into_iter().zip(&chain.results).zip(&chain.blocks) {
            let (Some(ask), Some(w)) = (job.asks.get_mut(i), block.first_chunk::<TWO_RECTL_WORDS>()) else { continue };
            let rect = |at: usize| Rectl::new(w[at] as i32, w[at + 1] as i32, w[at + 2] as i32, w[at + 3] as i32);
            // A USHORT.
            ask.valid = Some(Valid { align: align & 0xFFFF, old: rect(0), new: rect(4) });
        }
        self.place_apply(chain.tid, &job)
    }

    /// Place the windows, then ask the clients about the state changes.
    fn place_apply(&self, tid: u32, job: &PlaceJob) -> ApiResult {
        let mut changes = Vec::new();
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            for ask in &job.asks {
                if let Some((op, target)) = wm.put_window(&ask.swp, ask.awp, ask.valid) { changes.push((ask.swp.hwnd, op, target)); }
            }
            wm.place_waits(tid);
            if let Some(made) = job.made { return ApiResult::Normal(if wm.is_window(made) { made } else { 0 }); }
        }
        match changes[..] {
            [(frame, op, target)] if !job.together => self.send_minmax(frame, op, target, 1),
            _ => self.ask_minmax(tid, changes),
        }
    }

    /// The step that sends `note` now, if its window is still there.
    pub(super) fn place_step(&self, note: PlaceNote) -> Option<CallStep> {
        let PlaceNote { hwnd, what, waits } = note;
        let wm = self.shared.window_mgr.lock_or_recover();
        let pfn = wm.own_proc(hwnd);
        match what {
            PlaceMsg::Changed { new, old, awp } if pfn != 0 => {
                let block = [swp_words(&new), swp_words(&old)].concat();
                Some(CallStep::tell_block(pfn, hwnd, WM_WINDOWPOSCHANGED, block, awp))
            }
            PlaceMsg::Sized { old, new } if pfn == 0 =>
                wm.is_window(hwnd).then(|| CallStep::Builtin { hwnd, msg: WM_SIZE, mp1: pack_size(old), mp2: pack_size(new) }),
            PlaceMsg::Shown(on) => {
                let (pfn, to) = wm.message_route(hwnd, WM_SHOW, u32::from(on));
                (pfn != 0).then(|| CallStep::send(pfn, to, WM_SHOW, u32::from(on), 0))
            }
            PlaceMsg::Region(msg, mp1) => {
                let (pfn, to) = wm.message_route(hwnd, msg, mp1);
                (pfn != 0).then(|| CallStep::send(pfn, to, msg, mp1, 0))
            }
            PlaceMsg::Moved if pfn != 0 => {
                let own = super::interrupt::own_vcpu().and_then(|tid| wm.thread_queue(tid));
                if !waits && wm.find_hmq_for_hwnd(hwnd) != own {
                    wm.post_msg(hwnd, WM_MOVE, 0, 0);
                    return None;
                }
                Some(CallStep::send(pfn, hwnd, WM_MOVE, 0, 0))
            }
            _ => None,
        }
    }

    /// The steps of [`SentKind::Placed`] for `hwnd`, on its thread.
    pub(super) fn placed_steps(&self, hwnd: u32) -> Vec<CallStep> {
        self.shared.window_mgr.lock_or_recover().placed_notes(hwnd).into_iter().map(CallStep::Place).collect()
    }

    /// The default handling of what a window is asked and told about its
    /// place; `None` for another message.
    pub(super) fn place_default(&self, tid: u32, hwnd: u32, msg: u32, mp1: u32) -> Option<ApiResult> {
        match msg {
            WM_CALCVALIDRECTS => Some(ApiResult::Normal(CVR_DEFAULT)),
            WM_WINDOWPOSCHANGED => Some(self.pos_changed_default(tid, hwnd, mp1)),
            _ => None,
        }
    }

    /// `WM_WINDOWPOSCHANGED`'s: `WM_SIZE` and `WM_SHOW` to the window, by
    /// the first `SWP`'s flags.
    fn pos_changed_default(&self, tid: u32, hwnd: u32, mp1: u32) -> ApiResult {
        let at = super::we_exec::message_pointer(1, mp1);
        let (Some(new), Some(old)) = (self.read_swp(at, 0), self.read_swp(at, 1)) else { return ApiResult::Normal(0) };
        let mut steps = Vec::new();
        {
            let wm = self.shared.window_mgr.lock_or_recover();
            if !wm.is_window(hwnd) { return ApiResult::Normal(0); }
            let mut send = |msg: u32, mp1: u32, mp2: u32| {
                let (pfn, to) = wm.message_route(hwnd, msg, mp1);
                steps.push(CallStep::send(pfn, to, msg, mp1, mp2));
            };
            if new.fl & SWP_SIZE != 0 { send(WM_SIZE, pack_size((old.cx, old.cy)), pack_size((new.cx, new.cy))); }
            if new.fl & (SWP_SHOW | SWP_HIDE) != 0 { send(WM_SHOW, u32::from(new.fl & SWP_SHOW != 0), 0); }
        }
        if steps.is_empty() { return ApiResult::Normal(0); }
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(0)))
    }
}

impl WindowManager {
    /// The window whose picture `swp` changes the size of, with its place
    /// before and after (relative to its parent), when it is to be asked
    /// what stays: the client of a standard frame, else the window itself.
    fn sized_by(&mut self, swp: &Swp) -> Option<(u32, WinRect, WinRect)> {
        if swp.fl & SWP_SIZE == 0 || super::pm_minmax::state_change(swp.fl).is_some() { return None; }
        let was = self.place_of(swp.hwnd)?.at;
        let to = WinRect {
            x: if swp.fl & SWP_MOVE != 0 { swp.x } else { was.x }, y: if swp.fl & SWP_MOVE != 0 { swp.y } else { was.y },
            cx: swp.cx, cy: swp.cy,
        };
        let client = self.frame_msg_target(swp.hwnd);
        let (hwnd, old, new) = if client == swp.hwnd {
            if self.is_frame_window(client) { return None; }
            (client, was, to)
        } else {
            let old = self.place_of(client)?.at;
            (client, old, self.client_place_in(swp.hwnd, (to.cx, to.cy))?)
        };
        let asked = (old.cx, old.cy) != (new.cx, new.cy) && old.cx > 0 && old.cy > 0
            && self.own_proc(hwnd) != 0 && !self.size_redraw(hwnd);
        asked.then_some((hwnd, old, new))
    }

    /// Where the client of standard frame `frame` lies when the frame has
    /// size `(cx, cy)`.
    fn client_place_in(&mut self, frame: u32, (cx, cy): (i32, i32)) -> Option<WinRect> {
        let w = self.get_window_mut(frame)?;
        let was = (w.cx, w.cy);
        (w.cx, w.cy) = (cx, cy);
        let place = self.frame_shape(frame).map(|s| super::pm_frame::format_frame(&s).client);
        if let Some(w) = self.get_window_mut(frame) { (w.cx, w.cy) = was; }
        place
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use super::super::pm_hook::ChainEnd;
    use super::super::pm_win::tests::{call_pmwin, call_pmwin_raw, minmax_window, ORD_WIN_SET_WINDOW_POS};
    use super::super::vm_backend::mock::MockVcpu;

    /// `(window, message, mp1, mp2)`.
    type Told = (u32, u32, u32, u32);

    /// What the windows placed so far are still to be told, as they hear it
    /// when they leave `WM_WINDOWPOSCHANGED` to the default handling; taken.
    pub(crate) fn told(wm: &mut WindowManager) -> Vec<Told> {
        let mut hwnds: Vec<(u64, u32)> = wm.place.owed.iter().map(|(&h, o)| (o.seq, h)).collect();
        hwnds.sort_unstable();
        let mut all = Vec::new();
        for (_, h) in hwnds {
            for PlaceNote { hwnd, what, .. } in wm.placed_notes(h) {
                match what {
                    PlaceMsg::Changed { new, old, .. } => {
                        if new.fl & SWP_SIZE != 0 { all.push((hwnd, WM_SIZE, pack_size((old.cx, old.cy)), pack_size((new.cx, new.cy)))); }
                        if new.fl & (SWP_SHOW | SWP_HIDE) != 0 { all.push((hwnd, WM_SHOW, u32::from(new.fl & SWP_SHOW != 0), 0)); }
                    }
                    PlaceMsg::Sized { old, new } => all.push((hwnd, WM_SIZE, pack_size(old), pack_size(new))),
                    PlaceMsg::Shown(on) => all.push((wm.frame_msg_target(hwnd), WM_SHOW, u32::from(on), 0)),
                    PlaceMsg::Moved => all.push((hwnd, WM_MOVE, 0, 0)),
                    PlaceMsg::Region(msg, mp1) => all.push((hwnd, msg, mp1, 0)),
                }
            }
        }
        all
    }

    /// Answer the questions of `result`, a call that places windows, with
    /// `answer(message, window, its block)`; how the call goes on after them.
    pub(crate) fn answered(loader: &Loader, result: ApiResult, mut answer: impl FnMut(u32, u32, &mut Vec<u32>) -> u32) -> ApiResult {
        let mut result = result;
        loop {
            let ApiResult::CallChain(mut chain) = result else { return result };
            if chain.place.is_none() { return ApiResult::CallChain(chain); }
            while let Some(step) = chain.steps.pop_front() {
                let CallStep::Guest { args, mut block, .. } = step else { panic!("{step:?}") };
                let v = answer(args[1], args[0], &mut block);
                chain.block_back = block;
                chain.returned(v, false);
            }
            result = match loader.finish_chain(&chain) {
                ChainEnd::Return(v) => ApiResult::Normal(v),
                ChainEnd::Next(next) => ApiResult::CallChain(next),
                _ => panic!("a call that places windows returns"),
            };
        }
    }

    /// What was placed while a test set its windows up is told: nothing of
    /// it waits.
    pub(crate) fn settled(wm: &mut WindowManager) {
        told(wm);
        for mq in wm.msg_queues.values() { mq.lock_or_recover().sent.retain(|s| s.kind != SentKind::Placed); }
    }

    /// The default handling's answers.
    pub(crate) fn by_default(msg: u32, _: u32, _: &mut Vec<u32>) -> u32 {
        if msg == WM_CALCVALIDRECTS { CVR_DEFAULT } else { 0 }
    }

    fn at(loader: &Loader, hwnd: u32) -> (i32, i32, i32, i32) {
        loader.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap()
    }

    fn take(loader: &Loader) -> Vec<Told> { told(&mut loader.shared.window_mgr.lock_or_recover()) }

    /// A child of `client` with the class of the program, at `(x, y)`.
    fn child(loader: &Loader, client: u32, x: i32, y: i32) -> u32 {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let h = wm.create_window("App".into(), client, hmq);
        let w = wm.get_window_mut(h).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (x, y, 60, 40, true);
        w.pfn_wp = 0x1234;
        h
    }

    /// Review of round 7b: whatever rectangles a procedure gives, no picture
    /// and no child goes where sums of places overflow.
    #[test]
    fn a_child_goes_no_further_than_a_window_can() {
        let far = [i32::MIN, -5, i32::MAX];
        for (from, to) in far.into_iter().flat_map(|a| far.map(|b| (a, b))) {
            let valid = Valid { align: 0, old: Rectl::new(from, from, i32::MAX, i32::MAX), new: Rectl::new(to, to, i32::MAX, i32::MAX) };
            let kept = kept_of((100, 100), (200, 200), Some(valid));
            let l = Loader::new_mock();
            let (frame, client, ..) = minmax_window(&l);
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let child = wm.create_window("WC_STATIC".into(), client, 0);
            { let w = wm.get_window_mut(child).unwrap(); (w.cx, w.cy, w.visible) = (50, 50, true); }
            for _ in 0..3 { wm.resized(client, (100, 100), (200, 200), kept); }
            let w = wm.get_window(child).unwrap();
            assert!(w.x.abs() <= MAX_WINDOW_COORD && w.y.abs() <= MAX_WINDOW_COORD, "{from} to {to}: ({}, {})", w.x, w.y);
            let _ = (wm.is_window_showing(child), wm.is_window_showing(frame));
        }
    }

    /// What of a picture stays, by each answer to `WM_CALCVALIDRECTS`.
    #[test]
    fn what_stays_of_a_picture_follows_the_answer() {
        let kept = |valid| { let k = kept_of((100, 80), (150, 60), valid); (k.dx, k.dy, k.kept) };
        let v = |align| Some(Valid { align, old: Rectl::new(10, 10, 110, 90), new: Rectl::new(10, 10, 160, 70) });
        assert_eq!(kept(None), (0, -20, Rectl::new(0, 0, 100, 60)), "to the top left");
        assert_eq!(kept(v(CVR_ALIGNTOP | CVR_ALIGNRIGHT)), (50, -20, Rectl::new(50, 0, 150, 60)));
        assert_eq!(kept(v(CVR_ALIGNLEFT | 2)), (0, 0, Rectl::new(0, 0, 100, 60)), "to the bottom left");
        assert_eq!(kept(v(CVR_REDRAW | CVR_ALIGNTOP)).2, Rectl::new(0, 0, 0, 0));
        // The rectangles changed: what was in the old one is in the new.
        let moved = Valid { align: 0, old: Rectl::new(10, 10, 40, 40), new: Rectl::new(30, 20, 60, 50) };
        assert_eq!(kept(Some(moved)), (20, 10, Rectl::new(50, 20, 80, 50).offset(-30, -10).offset(10, 10)));
        // Numbers of a program's own do no harm.
        let wild = Valid { align: 0, old: Rectl::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX), new: Rectl::new(i32::MAX, 0, i32::MIN, 5) };
        kept(Some(wild));
    }

    /// WM_ADJUSTWINDOWPOS may give the window another place, and
    /// WM_CALCVALIDRECTS gets the rectangles of the change that is made.
    #[test]
    fn a_window_is_asked_before_it_is_placed() {
        let loader = Loader::new_mock();
        let (_, client) = minmax_window(&loader);
        let kid = child(&loader, client, 10, 20);
        take(&loader);
        let mut asked = Vec::new();
        let r = call_pmwin_raw(&loader, ORD_WIN_SET_WINDOW_POS, &[kid, 0, 30, 40, 100, 90, SWP_SIZE | SWP_MOVE]);
        let r = answered(&loader, r, |msg, hwnd, block| {
            asked.push((msg, hwnd, block.clone()));
            if msg == WM_ADJUSTWINDOWPOS { (block[1], block[4]) = (50, 35); }
            if msg == WM_CALCVALIDRECTS { CVR_DEFAULT } else { 0 }
        });
        assert!(matches!(r, ApiResult::Normal(1)));
        assert_eq!(at(&loader, kid), (35, 40, 100, 50));
        assert_eq!(asked[0], (WM_ADJUSTWINDOWPOS, kid, vec![SWP_SIZE | SWP_MOVE, 90, 100, 40, 30, 0, kid, 0, 0]));
        assert_eq!((asked[1].0, asked.len()), (WM_CALCVALIDRECTS, 2));
        assert_eq!(asked[1].2, [10, 20, 70, 60, 35, 40, 135, 90, SWP_SIZE | SWP_MOVE, 50, 100, 40, 35, 0, kid, 0, 0]);
        assert_eq!(take(&loader), [(kid, WM_SIZE, pack_size((60, 40)), pack_size((100, 50))), (kid, WM_MOVE, 0, 0)]);
        // SWP_NOADJUST, and a size it has: nothing is asked.
        let r = call_pmwin_raw(&loader, ORD_WIN_SET_WINDOW_POS, &[kid, 0, 1, 2, 100, 50, SWP_SIZE | SWP_MOVE | SWP_NOADJUST]);
        assert!(matches!(r, ApiResult::Normal(1)), "{r:?}");
        assert_eq!(at(&loader, kid), (1, 2, 100, 50));
    }

    /// A new frame shown by its place is active when it says so, or when
    /// its program has no other that is.
    #[test]
    fn the_first_frame_shown_is_active() {
        let loader = Loader::new_mock();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let mut frame = || {
            let h = wm.create_window(super::super::pm_frame::FRAME_CLASS.into(), HWND_DESKTOP, 0);
            wm.frame_unseen(h);
            h
        };
        let (first, second, third) = (frame(), frame(), frame());
        for (hwnd, fl, active) in [(first, SWP_SHOW, first), (second, SWP_SHOW, first), (third, SWP_SHOW | SWP_ACTIVATE, third)] {
            wm.put_window(&Swp { fl: fl | SWP_SIZE, cy: 50, cx: 50, y: 0, x: 0, behind: 0, hwnd }, 0, None);
            assert_eq!(wm.focused_hwnd(), active);
        }
    }

    /// A window that comes back to where it was before anybody was told has
    /// nothing to hear; one that is shown and hidden neither.
    #[test]
    fn what_came_to_nothing_is_not_told() {
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let kid = child(&loader, client, 10, 20);
        take(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let was = WinRect { x: 50, y: 60, cx: 640, cy: 480 };
        wm.put_frame(frame, WinRect { cx: 300, ..was }, None);
        wm.put_frame(frame, was, None);
        wm.set_shown(kid, false, true);
        wm.set_shown(kid, true, true);
        assert_eq!(told(&mut wm), []);
        wm.set_shown(kid, false, true);
        assert_eq!(told(&mut wm), [(kid, WM_SHOW, 0, 0)]);
        // A window that is gone hears nothing.
        wm.set_shown(kid, true, true);
        wm.destroy_window(kid);
        assert_eq!((told(&mut wm), wm.place.owed.len()), (vec![], 0));
    }

    /// The children of a window made higher keep to its top edge with its
    /// picture, and those of an icon come back where they were.
    #[test]
    fn children_go_with_the_picture() {
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let kid = child(&loader, client, 10, 20);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 640, 500, SWP_SIZE]);
        assert_eq!(at(&loader, kid), (10, 40, 60, 40));
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            assert!(wm.set_minmax(frame, SWP_MINIMIZE));
            assert!(wm.set_minmax(frame, SWP_RESTORE));
        }
        assert_eq!(at(&loader, kid), (10, 40, 60, 40), "back from an icon");
        loader.shared.window_mgr.lock_or_recover().set_minmax(frame, SWP_MAXIMIZE);
        loader.shared.window_mgr.lock_or_recover().set_minmax(frame, SWP_RESTORE);
        assert_eq!(at(&loader, kid), (10, 40, 60, 40), "and from the whole screen");
        // Made where the window does not reach yet, it stays; pushed out
        // below by a smaller window, it comes back.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let height = wm.get_window(client).unwrap().cy;
            wm.get_window_mut(kid).unwrap().y = height;
            wm.put_frame(frame, WinRect { x: 0, y: 0, cx: 640, cy: 600 }, None);
            assert_eq!(wm.get_window(kid).unwrap().y, height, "outside: it stays");
            wm.get_window_mut(kid).unwrap().y = 40;
            wm.put_frame(frame, WinRect { x: 0, y: 0, cx: 640, cy: 400 }, None);
            assert_eq!(wm.get_window(kid).unwrap().y, -160);
            wm.put_frame(frame, WinRect { x: 0, y: 0, cx: 640, cy: 500 }, None);
            assert_eq!(wm.get_window(kid).unwrap().y, -60);
            wm.put_frame(frame, WinRect { x: 0, y: 0, cx: 640, cy: 600 }, None);
            wm.get_window_mut(kid).unwrap().y = 40;
        }
        // With CS_SIZEREDRAW nothing is kept, and the children stay.
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let (class, pfn) = wm.get_window(client).map(|w| (w.class_name.clone(), w.pfn_wp)).unwrap();
        wm.register_class(class, pfn, super::super::pm_paint_style::CS_SIZEREDRAW);
        wm.put_frame(frame, WinRect { x: 0, y: 0, cx: 640, cy: 480 }, None);
        drop(wm);
        assert_eq!(at(&loader, kid), (10, 40, 60, 40));
    }

    /// A frame made without a place has no size until its program waits for
    /// messages with it still to be seen and still without one; not one
    /// that is hidden, nor one given the size 0.
    #[test]
    fn a_frame_nobody_placed_is_placed_by_the_shell() {
        let loader = Loader::new_mock();
        let (_, client) = minmax_window(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let frames: Vec<u32> = (0..4).map(|n| {
            let h = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.cx, w.cy, w.visible) = (0, 0, n != 1);
            wm.made_without_place(h, n);
            h
        }).collect();
        wm.put_window(&Swp { fl: SWP_SIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd: frames[2] }, 0, None);
        wm.put_window(&Swp { fl: SWP_SIZE, x: 0, y: 0, cx: 70, cy: 50, behind: 0, hwnd: frames[3] }, 0, None);
        let sizes = |wm: &WindowManager| -> Vec<(i32, i32)> { frames.iter().map(|&h| wm.get_window(h).map(|w| (w.cx, w.cy)).unwrap()).collect() };
        wm.place_unplaced(9, hmq + 1);
        assert_eq!(sizes(&wm), [(0, 0), (0, 0), (0, 0), (70, 50)], "another thread's");
        wm.place_unplaced(0, hmq);
        assert_eq!(sizes(&wm), [(FRAME_DEFAULT_CX, FRAME_DEFAULT_CY), (0, 0), (0, 0), (70, 50)]);
        wm.get_window_mut(frames[1]).unwrap().visible = true;
        wm.place_unplaced(0, hmq);
        assert_eq!(sizes(&wm)[1], (FRAME_DEFAULT_CX, FRAME_DEFAULT_CY), "once it is shown");
    }

    /// A frame takes the frames it owns with it by its top-left corner, and
    /// theirs, but not one with FCF_NOMOVEWITHOWNER; owners in a circle
    /// (refused by WinSetOwner) end.
    #[test]
    fn owned_frames_move_with_their_owner() {
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let owned: Vec<u32> = [frame, client, 0, frame].into_iter().map(|owner| {
            let h = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy, w.owner) = (100, 100, 50, 50, owner);
            wm.z_push_top(h);
            h
        }).collect();
        wm.get_window_mut(owned[2]).unwrap().owner = owned[1];
        wm.get_window_mut(owned[3]).unwrap().frame_flags = FCF_NOMOVEWITHOWNER;
        wm.get_window_mut(frame).unwrap().owner = owned[2];
        wm.z_push_top(frame);
        // 5 to the right, its top 20 further up.
        wm.put_frame(frame, WinRect { x: 55, y: 60, cx: 640, cy: 500 }, None);
        let places: Vec<(i32, i32)> = owned.iter().map(|&h| wm.get_window(h).map(|w| (w.x, w.y)).unwrap()).collect();
        assert_eq!(places, [(105, 120), (105, 120), (105, 120), (100, 100)]);
    }
}
