// SPDX-License-Identifier: GPL-3.0-or-later
//! The focus window and the active frame: the one way they change, and what
//! the windows are told of it (ADR-0249, decision 3).
//!
//! `WinFocusChange`, `WinSetFocus`, `WinSetActiveWindow`, `SWP_ACTIVATE`, a
//! click, the Window List, a new frame or dialog and the end of one all
//! change the same two things. Each says where they go ([`FocusState`],
//! written by nothing outside this module's setters); what the windows are
//! owed is found by comparing that with what they were told last
//! ([`WindowManager::owed_focus`]), when the call that changed it ends. So
//! no change goes untold, two in one call are told as one, and the messages
//! come in the order of the PM Reference's page of `WinFocusChange`:
//!
//! 1. `WM_FOCUSCHANGE` to the window that loses the focus, then to the one
//!    that receives it;
//! 2. `WM_SETFOCUS` to the loser;
//! 3. `WM_SETSELECTION` to the windows losing their selection;
//! 4. `WM_ACTIVATE` to the frame that is active no more, then to the new one;
//! 5. `WM_SETSELECTION` to the window being selected;
//! 6. `WM_SETFOCUS` to the window that has the focus now.
//!
//! They are sent on the thread whose call made the change, before that call
//! returns. To the windows of another thread, only `WinFocusChange` and
//! `WinSetFocus` send them and wait; what any other call brings about (a
//! window made, shown, activated or ended) is posted there, as that thread
//! may be waiting for this one. A change made elsewhere (the GUI thread, the desktop server's
//! word) is posted. A window that was never told of a gain is told of no
//! loss: a procedure that calls `WinSetFocus` while it handles
//! `WM_ACTIVATE` gets no `WM_SETFOCUS` FALSE for the window before (the
//! page of `WM_ACTIVATE`).
//!
//! Warpine's own (unverified):
//! * the frame control does not make messages 2 to 6 from
//!   `WM_FOCUSCHANGE`: they come whatever a procedure does with it;
//! * during the messages `WinQueryFocus` and `WinQueryActiveWindow` answer
//!   what is so after the change;
//! * a frame keeps the window that had the focus, which gets it back when
//!   the frame is active again; with none, the client (or the dialog) has it;
//! * a hidden or disabled frame is not activated by `WinSetFocus` to a
//!   window in it, which then has the focus once the frame is active.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_types::WindowManager;
use super::{ApiResult, Loader};

/// `WM_FOCUSCHANGE`: mp1 the other window, mp2 `usSetFocus` and the `FC_*`
/// flags.
pub const WM_FOCUSCHANGE: u32 = 0x0043;
/// `WM_SETSELECTION`: mp1 whether the window is selected.
pub const WM_SETSELECTION: u32 = 0x0010;

/// `WinFocusChange`'s flags (`pmwin.h`), a message each leaves out. The
/// first two also keep the frames from being raised, as the header gives
/// `FC_NOBRINGTOTOP` and `FC_NOBRINGTOPFIRSTWINDOW` their values.
const FC_NOSETFOCUS: u32 = 0x0001;
const FC_NOLOSEFOCUS: u32 = 0x0002;
const FC_NOSETACTIVE: u32 = 0x0004;
const FC_NOLOSEACTIVE: u32 = 0x0008;
const FC_NOSETSELECTION: u32 = 0x0010;
const FC_NOLOSESELECTION: u32 = 0x0020;
const FC_ALL: u32 = 0x003F;
const FC_NOBRINGTOTOP: u32 = FC_NOSETFOCUS;
const FC_NOBRINGTOPFIRSTWINDOW: u32 = FC_NOLOSEFOCUS;

/// How far a chain of owners and parents is followed (a program can make a
/// ring of owners).
const MAX_OWNER_DEPTH: usize = 64;

/// [`FocusState::moved`]: nothing is owed.
const NOBODY: u32 = 0;
/// [`FocusState::moved`]: a change made in no thread's call.
const ANYONE: u32 = u32::MAX;

/// A window that is to know that it has something, and whether it has been
/// told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Told {
    hwnd: u32,
    got: bool,
}

/// The focus and the activation of a program's windows.
#[derive(Default)]
pub struct FocusState {
    /// The window that receives keyboard input; 0: the active frame's
    /// client or the dialog itself.
    window: u32,
    /// The active frame; 0: none of this program's.
    frame: u32,
    /// Who told the windows last what: the window with the focus, the
    /// active frame, the windows shown as selected.
    told_window: Told,
    told_frame: Told,
    selected: Vec<Told>,
    /// Whose call changed something the windows were not told yet:
    /// [`NOBODY`], [`ANYONE`] or a thread's number + 1. Read without the
    /// window manager's lock at the end of every call.
    moved: Arc<AtomicU32>,
    /// `WinFocusChange`'s flags for the messages owed.
    flags: u32,
    /// What is owed comes of `WinFocusChange` or `WinSetFocus`: sent to
    /// another thread's windows too.
    asked: bool,
    /// The threads whose call is sending the messages of a change, once for
    /// each such call.
    changers: Vec<u32>,
    /// The frames `WinCreateStdWindow` made that are not to be seen yet:
    /// `WinShowWindow` makes one active when it first shows it.
    unseen: Vec<u32>,
}

/// A message a change of the focus owes a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMsg {
    /// `WM_FOCUSCHANGE`: the other window, whether this one gains.
    Change { other: u32, gained: bool, flags: u32 },
    /// `WM_SETFOCUS`: the same.
    Focus { other: u32, gained: bool },
    /// `WM_SETSELECTION`.
    Selection { on: bool },
    /// `WM_ACTIVATE`, for a frame.
    Active { on: bool },
}

/// [`FocusMsg`] `what` owed for window (or frame) `hwnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusNote {
    pub hwnd: u32,
    pub what: FocusMsg,
    /// Sent to another thread's window too, not posted.
    waits: bool,
}

/// The message of a note: window, message, parameters.
type Message = (u32, u32, u32, u32);

impl WindowManager {
    /// The window that receives keyboard input. 0 means "no explicit
    /// focus": keys go to the active frame's client.
    pub fn focus_hwnd(&self) -> u32 { self.focus.window }

    /// The active frame of this program; 0 = none.
    pub fn focused_hwnd(&self) -> u32 { self.focus.frame }

    /// The word of [`Loader::focus_owed_to`], shared with it.
    pub fn focus_moved(&self) -> Arc<AtomicU32> { Arc::clone(&self.focus.moved) }

    pub(super) fn put_focus(&mut self, hwnd: u32) {
        if self.focus.window == hwnd { return; }
        self.focus.window = hwnd;
        self.note_focus_moved();
    }

    pub(super) fn put_active(&mut self, frame: u32) {
        if self.focus.frame == frame || !self.admit_active(frame) { return; }
        self.focus.frame = frame;
        self.note_focus_moved();
    }

    fn note_focus_moved(&mut self) {
        match super::interrupt::own_vcpu() {
            Some(tid) => self.focus.moved.store(tid + 1, Ordering::Relaxed),
            None => { let _ = self.focus.moved.compare_exchange(NOBODY, ANYONE, Ordering::Relaxed, Ordering::Relaxed); }
        }
    }

    /// The state as a test begins with it: nothing owed.
    #[cfg(test)]
    pub fn start_active(&mut self, frame: u32) {
        self.focus.frame = frame;
        self.start_told();
    }
    #[cfg(test)]
    pub fn start_focus(&mut self, hwnd: u32) {
        self.focus.window = hwnd;
        self.start_told();
    }
    #[cfg(test)]
    fn start_told(&mut self) {
        let told = |hwnd: u32| Told { hwnd, got: hwnd != 0 };
        self.focus.told_window = told(self.focus_receiver());
        self.focus.told_frame = told(self.focus.frame);
        self.focus.selected = Some(self.focus.told_window).into_iter().filter(|t| t.got).collect();
        self.focus.moved.store(NOBODY, Ordering::Relaxed);
    }

    /// The window that has the focus as the messages tell it: the focus
    /// window, unless it lies in another frame than the active one; else
    /// the active frame's client, or the dialog.
    fn focus_receiver(&self) -> u32 {
        let (window, active) = (self.focus.window, self.focus.frame);
        if window != 0 && self.get_window(window).is_some() {
            let frame = self.find_frame_for_hwnd(window);
            if active == 0 || frame == active || !self.is_frame(frame) { return window; }
        }
        if active == 0 || self.get_window(active).is_none() { 0 } else { self.frame_msg_target(active) }
    }

    /// What the windows are owed since they were told last, in the order to
    /// send it, which counts as told from now on. The owners of built-in
    /// controls are notified (`EN_SETFOCUS` ...).
    pub(super) fn owed_focus(&mut self) -> Vec<FocusNote> {
        self.focus.moved.store(NOBODY, Ordering::Relaxed);
        let flags = std::mem::take(&mut self.focus.flags);
        let waits = std::mem::take(&mut self.focus.asked);
        let (lost, gained) = (self.focus.told_window, self.focus_receiver());
        let (inactive, active) = (self.focus.told_frame, self.focus.frame);
        let mut notes = Vec::new();
        let mut owe = |hwnd: u32, what: FocusMsg| notes.push(FocusNote { hwnd, what, waits });

        let moved = lost.hwnd != gained;
        if moved {
            self.focus.told_window = Told { hwnd: gained, got: false };
            self.notify_focus(lost.hwnd, false);
            self.notify_focus(gained, true);
            if lost.got { owe(lost.hwnd, FocusMsg::Change { other: gained, gained: false, flags }); }
            if gained != 0 { owe(gained, FocusMsg::Change { other: lost.hwnd, gained: true, flags }); }
            if lost.got && flags & FC_NOLOSEFOCUS == 0 { owe(lost.hwnd, FocusMsg::Focus { other: gained, gained: false }); }
            let (keep, leave): (Vec<_>, Vec<_>) = std::mem::take(&mut self.focus.selected).into_iter()
                .partition(|t| t.hwnd == gained || self.keeps_selection(t.hwnd, gained));
            self.focus.selected = keep;
            for t in leave {
                if t.got && flags & FC_NOLOSESELECTION == 0 { owe(t.hwnd, FocusMsg::Selection { on: false }); }
            }
        }
        if inactive.hwnd != active {
            self.focus.told_frame = Told { hwnd: active, got: false };
            if inactive.got && flags & FC_NOLOSEACTIVE == 0 { owe(inactive.hwnd, FocusMsg::Active { on: false }); }
            if active != 0 {
                if flags & FC_NOSETACTIVE == 0 { owe(active, FocusMsg::Active { on: true }); }
                else { self.focus.told_frame.got = true; }
            }
        }
        if moved && gained != 0 {
            if !self.focus.selected.iter().any(|t| t.hwnd == gained) {
                let quiet = flags & FC_NOSETSELECTION != 0;
                self.focus.selected.push(Told { hwnd: gained, got: quiet });
                if !quiet { owe(gained, FocusMsg::Selection { on: true }); }
            }
            if flags & FC_NOSETFOCUS == 0 { owe(gained, FocusMsg::Focus { other: lost.hwnd, gained: true }); }
            else { self.focus.told_window.got = true; }
        }
        notes
    }

    /// Whether `hwnd` stays selected while `focus`, a window of another
    /// frame, has the focus: it, or its frame, owns the window or a window it
    /// lies in, as a dialog's owner does ("to keep it if, for example, the same application
    /// displays a dialog box", `WM_SETSELECTION`).
    fn keeps_selection(&self, hwnd: u32, focus: u32) -> bool {
        let frame = self.find_frame_for_hwnd(hwnd);
        if focus == 0 || self.find_frame_for_hwnd(focus) == frame { return false; }
        let mut h = focus;
        for _ in 0..MAX_OWNER_DEPTH {
            let Some(w) = self.get_window(h) else { return false };
            if w.owner != 0 && (w.owner == hwnd || self.find_frame_for_hwnd(w.owner) == frame) { return true; }
            h = if w.owner != 0 { w.owner } else { w.parent };
        }
        false
    }

    /// The window that takes `WM_FOCUSCHANGE` for `hwnd`: itself, or for a
    /// built-in one, whose default hands it on "to the owner or parent, if
    /// it exists and is not the desktop", the first above it with a
    /// procedure. A frame's own handling ends it.
    fn focus_change_taker(&self, hwnd: u32) -> Option<u32> {
        let mut h = hwnd;
        for _ in 0..MAX_OWNER_DEPTH {
            let w = self.get_window(h)?;
            if self.own_proc(h) != 0 { return Some(h); }
            if self.is_frame(h) { return None; }
            h = if w.owner != 0 { w.owner } else { w.parent };
        }
        None
    }

    /// The message of `note` if it still holds now that it is its turn: a
    /// gain that a later change took back is told to nobody.
    fn focus_message(&mut self, note: FocusNote) -> Option<Message> {
        let FocusNote { hwnd, what, .. } = note;
        self.get_window(hwnd)?;
        match what {
            FocusMsg::Change { other, gained, flags } => {
                if gained && self.focus.told_window.hwnd != hwnd { return None; }
                Some((self.focus_change_taker(hwnd)?, WM_FOCUSCHANGE, other, u32::from(gained) | flags << 16))
            }
            FocusMsg::Focus { other, gained } => {
                if gained {
                    if self.focus.told_window != (Told { hwnd, got: false }) { return None; }
                    self.focus.told_window.got = true;
                }
                Some((hwnd, WM_SETFOCUS, other, u32::from(gained)))
            }
            FocusMsg::Selection { on } => {
                if on { self.focus.selected.iter_mut().find(|t| t.hwnd == hwnd && !t.got)?.got = true; }
                Some((hwnd, WM_SETSELECTION, u32::from(on), 0))
            }
            FocusMsg::Active { on } => {
                if on {
                    if self.focus.told_frame != (Told { hwnd, got: false }) { return None; }
                    self.focus.told_frame.got = true;
                }
                Some((self.frame_msg_target(hwnd), WM_ACTIVATE, u32::from(on), hwnd))
            }
        }
    }

    /// Post what the windows are owed; whether there was anything.
    pub fn post_owed_focus(&mut self) -> bool {
        let mut any = false;
        for note in self.owed_focus() {
            if let Some((hwnd, msg, mp1, mp2)) = self.focus_message(note)
                && (self.own_proc(hwnd) != 0 || msg == WM_ACTIVATE) {
                self.post_msg(hwnd, msg, mp1, mp2);
                any = true;
            }
        }
        any
    }

    /// The end of a change: in no thread's call, as on the GUI thread,
    /// posted now; else the call's end sends it.
    fn tell_focus(&mut self) {
        if super::interrupt::own_vcpu().is_none() { self.post_owed_focus(); }
    }

    /// Tell the owner of control `hwnd` that it gained (`gained`) or lost
    /// the focus: `EN_SETFOCUS` / `EN_KILLFOCUS` for an entry field,
    /// `MLN_*` for an MLE, `LN_*` for a list box, `SLN_*` for a slider,
    /// `VN_*` for a value set (mp2 = the control), `CSN_SETFOCUS` for a
    /// circular slider (mp2 = TRUE / FALSE). Other
    /// windows have no such notification.
    fn notify_focus(&mut self, hwnd: u32, gained: bool) {
        let Some(class) = self.get_window(hwnd).map(|w| w.class_name.as_str()) else { return };
        // A circular slider has one notification, with TRUE or FALSE
        // (pm_circslider.rs).
        if class == super::pm_circslider::CLASS_CIRCSLIDER {
            self.notify_owner_of_focus(hwnd, CSN_SETFOCUS, gained as u32);
            return;
        }
        let code = match (class, gained) {
            ("WC_ENTRYFIELD", true) => EN_SETFOCUS,
            ("WC_ENTRYFIELD", false) => EN_KILLFOCUS,
            ("WC_MLE", true) => MLN_SETFOCUS,
            ("WC_MLE", false) => MLN_KILLFOCUS,
            ("WC_LISTBOX", true) => LN_SETFOCUS,
            ("WC_LISTBOX", false) => LN_KILLFOCUS,
            ("WC_SLIDER", true) => SLN_SETFOCUS,
            ("WC_SLIDER", false) => SLN_KILLFOCUS,
            ("WC_VALUESET", true) => VN_SETFOCUS,
            ("WC_VALUESET", false) => VN_KILLFOCUS,
            ("WC_CONTAINER", true) => super::pm_container::CN_SETFOCUS,
            ("WC_CONTAINER", false) => super::pm_container::CN_KILLFOCUS,
            _ => return,
        };
        self.notify_owner_of_focus(hwnd, code, hwnd);
    }

    /// Make `hwnd` the focus window (0 = none) without activating its
    /// frame. Returns the previous focus window.
    pub fn set_focus(&mut self, hwnd: u32) -> u32 {
        let hwnd = self.focus_window_for(hwnd);
        let old = self.focus.window;
        self.put_focus(hwnd);
        self.save_focus(old);
        // A control taking the focus shows its caret at once.
        if let Some(w) = self.get_window_mut(hwnd) { w.caret_off = false; }
        self.tell_focus();
        old
    }

    /// [`Self::set_focus`] with the windows that show the focus painted
    /// again: both, for a change no control's own handling follows up.
    fn move_focus(&mut self, hwnd: u32) {
        let old = self.focus.window;
        self.put_focus(self.focus_window_for(hwnd));
        self.save_focus(old);
        let new = self.focus.window;
        if let Some(w) = self.get_window_mut(new) { w.caret_off = false; }
        if old != new {
            for h in [old, new] {
                if self.get_window(h).is_some_and(|w| w.class_name.starts_with("WC_")) { self.invalidate_window_only(h); }
            }
        }
    }

    /// The focus has left `before`: when it went to another frame, the one
    /// of `before` remembers it for [`Self::saved_focus`].
    fn save_focus(&mut self, before: u32) {
        let frame = self.find_frame_for_hwnd(before);
        if frame != self.find_frame_for_hwnd(self.focus.window) && let Some(f) = self.get_window_mut(frame) { f.focus_saved = before; }
    }

    /// The window of the active frame that had the focus when it left that
    /// frame, if it can be typed into now; else 0.
    pub fn saved_focus(&self) -> u32 {
        let frame = self.focus.frame;
        let saved = self.get_window(frame).map_or(0, |f| f.focus_saved);
        let takes = self.get_window(saved).is_some_and(|w| w.visible && w.style & WS_DISABLED == 0);
        if takes && self.find_frame_for_hwnd(saved) == frame && !self.frame_disabled(frame) { saved } else { 0 }
    }

    /// The user took the focus from the window of `frame` that had it: it
    /// does not come back to it with the frame.
    pub(super) fn drop_focus_of(&mut self, frame: u32) {
        self.set_focus(0);
        if let Some(f) = self.get_window_mut(frame) { f.focus_saved = 0; }
    }

    /// A new dialog's first focus, on `focus` (0: where it is). The windows
    /// are told of it and of the activation once the dialog's procedure has
    /// had `WM_INITDLG` ([`Self::held_focus_due`]), or when that moves the
    /// focus itself.
    pub fn focus_new_dialog(&mut self, focus: u32) {
        if focus != 0 {
            let before = self.focus.window;
            self.put_focus(focus);
            self.save_focus(before);
        }
        self.hold_focus();
    }

    /// The windows are told of the changes made so far when
    /// [`Self::held_focus_due`] says so, or with the next change.
    pub(super) fn hold_focus(&mut self) { self.focus.moved.store(NOBODY, Ordering::Relaxed); }

    /// A new window has had `WM_CREATE`, or a dialog `WM_INITDLG`: the end
    /// of `tid`'s call tells the windows of the activation and the focus.
    pub(super) fn held_focus_due(&mut self, tid: u32) { self.focus.moved.store(tid + 1, Ordering::Relaxed); }

    /// A dialog is closed ([`Self::close_dialog`]): the focus it had goes to
    /// the frame active now ([`Self::saved_focus`]).
    pub fn give_focus_back(&mut self) {
        if self.focus.window == 0 { self.put_focus(self.saved_focus()); }
        self.tell_focus();
    }

    /// Make `frame` the active frame, on top of the others when `raise`:
    /// the window of it that had the focus last has it again.
    ///
    /// The next report of the active frame to the desktop server is a new
    /// one even when `frame` was already active here, since the server may
    /// have given activation to another program since this program's last
    /// report (ADR-0108).
    pub fn activate_frame(&mut self, frame: u32, raise: bool) {
        let before = self.focus.frame;
        self.claim_activation(frame);
        if self.focus.frame != frame { return; }
        if raise { self.z_push_top(frame); }
        if before != frame { self.focus_follows(); }
    }

    /// The focus goes into the frame active now, unless it is there.
    pub(super) fn focus_follows(&mut self) {
        if self.focus.window == 0 || self.find_frame_for_hwnd(self.focus.window) != self.focus.frame {
            self.move_focus(self.saved_focus());
        }
        self.tell_focus();
    }

    /// The active frame is active no more, and no other of this program's
    /// is: the focus leaves it too.
    pub fn deactivate(&mut self) {
        self.put_active(0);
        self.move_focus(0);
        self.tell_focus();
    }

    /// `WinSetActiveWindow(HWND_DESKTOP, hwnd)` on a valid window: its frame
    /// (a client's, else the window itself: a standard frame or a dialog on
    /// the desktop) becomes the active window and goes on top; false when
    /// it is no frame.
    ///
    /// Round seven P2 (Warpine's own, unverified): a disabled frame is not
    /// activated (FALSE), as it takes no input; a minimized one is, and
    /// takes the keyboard focus itself, its client being hidden.
    pub fn set_active_window(&mut self, hwnd: u32) -> bool {
        let candidate = self.client_to_frame(hwnd);
        let frame = if self.is_frame(candidate) { candidate } else { hwnd };
        let Some(style) = self.get_window(frame).filter(|_| self.is_frame(frame)).map(|w| w.style) else {
            return false;
        };
        if style & WS_DISABLED != 0 { return false; }
        // A system-modal message box keeps it.
        if !self.admit_active(frame) { return false; }
        self.activate_frame(frame, true);
        if style & WS_MINIMIZED != 0 { self.set_focus(frame); }
        true
    }

    /// `WinFocusChange` to `hwnd`, a window or 0 for none: the frame it lies
    /// in is made active.
    pub fn change_focus(&mut self, hwnd: u32, flags: u32) {
        let frame = self.find_frame_for_hwnd(hwnd);
        // A dialog's that is not to be seen yet, in its WM_INITDLG for one:
        // the window has the focus from the moment the dialog is shown.
        if self.focus.unseen.contains(&frame) {
            let to = self.focus_window_for(hwnd);
            if let Some(f) = self.get_window_mut(frame) { f.focus_saved = to; }
            return;
        }
        let shown = self.get_window(frame).is_some_and(|w| w.visible);
        if hwnd != 0 && shown && self.is_frame(frame) && !self.frame_disabled(frame) && self.focus.frame != frame {
            self.claim_activation(frame);
            if flags & (FC_NOBRINGTOTOP | FC_NOBRINGTOPFIRSTWINDOW) == 0 { self.z_push_top(frame); }
        }
        self.move_focus(hwnd);
        // Nothing moved: the flags are not the next change's.
        if self.focus.moved.load(Ordering::Relaxed) != NOBODY { (self.focus.flags, self.focus.asked) = (flags, true); }
        self.tell_focus();
    }

    /// Whether another thread's call is changing the focus, so that one of
    /// `tid` cannot. One that handles a message of that change is part of it.
    fn focus_change_elsewhere(&self, tid: u32) -> bool {
        self.focus.changers.iter().any(|&t| t != tid) && !self.focus.changers.contains(&tid) && !self.hooks.in_send(tid)
    }

    /// Thread `tid` ended: what its call owed is anyone's to tell.
    pub(super) fn focus_thread_gone(&mut self, tid: u32) {
        self.focus.changers.retain(|&t| t != tid);
        let _ = self.focus.moved.compare_exchange(tid + 1, ANYONE, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// Windows are gone: they are told nothing more.
    pub(super) fn focus_windows_gone(&mut self) {
        for h in [self.focus.told_window.hwnd, self.focus.told_frame.hwnd] {
            if h == 0 || self.get_window(h).is_some() { continue; }
            if self.focus.told_window.hwnd == h { self.focus.told_window = Told::default(); }
            if self.focus.told_frame.hwnd == h { self.focus.told_frame = Told::default(); }
            self.note_focus_moved();
        }
        let mut selected = std::mem::take(&mut self.focus.selected);
        selected.retain(|t| self.get_window(t.hwnd).is_some());
        self.focus.selected = selected;
        let mut unseen = std::mem::take(&mut self.focus.unseen);
        unseen.retain(|&h| self.get_window(h).is_some());
        self.focus.unseen = unseen;
    }

    /// Frame `frame` is new and not to be seen yet.
    pub(super) fn frame_unseen(&mut self, frame: u32) { self.focus.unseen.push(frame); }

    /// Frame `frame` is shown: whether for the first time.
    pub(super) fn first_seen(&mut self, frame: u32) -> bool {
        let at = self.focus.unseen.iter().position(|&h| h == frame);
        at.map(|i| self.focus.unseen.swap_remove(i)).is_some()
    }

    /// `tid`'s call begins (`on`) or ends sending a change's messages.
    pub(super) fn focus_changer(&mut self, tid: u32, on: bool) {
        if on { self.focus.changers.push(tid); }
        else if let Some(at) = self.focus.changers.iter().rposition(|&t| t == tid) { self.focus.changers.remove(at); }
    }
}

impl Loader {
    /// `WinFocusChange(hwndDesktop, hwndNewFocus, flFocusChange)` (746), and
    /// `WinSetFocus` with no flags: the focus moves to `hwnd`, and before
    /// the call returns TRUE the windows are told, another thread's window on
    /// that thread (`pm_send.rs`). NULLHANDLE and a desktop window mean no
    /// window ("no window on that desktop receives the focus",
    /// `WinSetFocus`).
    pub(super) fn win_focus_change(&self, tid: u32, hwnd: u32, flags: u32) -> ApiResult {
        // check only: looked up again under the lock the focus changes under.
        if !self.pm_check_hwnd(tid, hwnd, true) { return ApiResult::Normal(0); }
        if flags & !FC_ALL != 0 { return self.pm_fail(tid, PMERR_INVALID_FLAG); }
        let hwnd = if hwnd == HWND_DESKTOP { 0 } else { hwnd };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let error = if hwnd != 0 && wm.get_window(hwnd).is_none() { PMERR_INVALID_HWND }
                    else if wm.focus_change_elsewhere(tid) || (hwnd != 0 && !wm.takes_input(hwnd)) { PMERR_CANNOT_SET_FOCUS }
                    else { 0 };
        if error != 0 {
            drop(wm);
            return self.pm_fail(tid, error);
        }
        wm.change_focus(hwnd, flags);
        ApiResult::Normal(1)
    }

    /// Whether thread `tid`'s call is to tell windows something: of a change
    /// of the focus, its own or one made in no call, of their places, or of
    /// their controls.
    fn owes(&self, tid: u32) -> bool {
        self.focus_owed_to(tid) || self.shared.places_to_tell.load(Ordering::Relaxed) != 0
            || self.shared.notices_to_send.load(Ordering::Relaxed) != 0
    }

    /// Whether thread `tid` is to tell the windows of a change of the focus:
    /// its own call's, or one made in no call.
    fn focus_owed_to(&self, tid: u32) -> bool {
        let by = self.shared.focus_moved.load(Ordering::Relaxed);
        by != NOBODY && (by == ANYONE || by == tid + 1)
    }

    /// A chain that tells the windows what they are owed and ends as `then`;
    /// `None` when nothing is owed.
    pub(crate) fn owed_chain(&self, tid: u32, then: impl FnOnce() -> ChainThen) -> Option<Box<CallChain>> {
        if !self.owes(tid) { return None; }
        let (places, focus, notices) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            (wm.owed_places(tid), if self.focus_owed_to(tid) { wm.owed_focus() } else { Vec::new() }, wm.owed_notices(tid))
        };
        if places.is_empty() && focus.is_empty() && notices.is_empty() { return None; }
        let changes_focus = !focus.is_empty();
        let steps = places.into_iter().map(CallStep::Place).chain(focus.into_iter().map(CallStep::Focus))
            .chain(notices.into_iter().map(CallStep::Notice)).collect();
        let mut chain = CallChain::new(tid, steps, false, then());
        chain.changes_focus = changes_focus;
        // What an owner is to draw is drawn before the call returns.
        chain.owner_calls = true;
        match self.start_chain(chain) {
            ApiResult::CallChain(c) => Some(c),
            _ => None,
        }
    }

    /// The API call of thread `tid` returns `result`: what it owes for the
    /// places and the focus it changed is sent first. A chain of calls does that at
    /// its end ([`Self::owed_after_chain`]), as a window's making, ending or
    /// minimizing and a modal loop do; before another result it is posted. `whole` is what the program gets for a value.
    pub(crate) fn send_owed(&self, tid: u32, result: ApiResult, whole: impl FnOnce(u32) -> u64) -> ApiResult {
        if !self.owes(tid) && !matches!(result, ApiResult::WmCreateCallback { .. }) { return result; }
        match result {
            ApiResult::Normal(v) => match self.owed_chain(tid, || ChainThen::ReturnWide(whole(v))) {
                Some(chain) => ApiResult::CallChain(chain),
                None => ApiResult::Normal(v),
            },
            // A new window's: told once WM_CREATE has returned.
            ApiResult::WmCreateCallback { hwnd, h_frame, .. } => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if self.focus_owed_to(tid) { wm.hold_focus(); }
                for h in [hwnd, h_frame] { wm.place_is_new(h); }
                if hwnd != h_frame { wm.first_size(tid, hwnd); }
                result
            }
            // Told as these end (`vcpu.rs`, `tell_owed` and the modal loop).
            ApiResult::CallChain(_) | ApiResult::DestroyWindows { .. } | ApiResult::MinMaxFrame { .. } | ApiResult::DlgRunLoop { .. } => result,
            other => {
                self.defer_owed_of(tid);
                other
            }
        }
    }

    /// What follows `chain`, which ended as `end` and changed the focus (or
    /// the call it belongs to did): the windows told, then that end.
    pub(crate) fn owed_after_chain(&self, chain: &CallChain, end: &ChainEnd) -> Option<Box<CallChain>> {
        if !self.owes(chain.tid) || matches!(chain.then, ChainThen::StartProcess) { return None; }
        let then = match *end {
            ChainEnd::Return(v) => ChainThen::ReturnWide(self.whole_result(chain, v)),
            ChainEnd::Rerun(ordinal) => ChainThen::Again { ordinal },
            // A modal loop tells them before it reads the next message.
            _ => return None,
        };
        let mut next = self.owed_chain(chain.tid, || match then {
            // What the call goes on with waits for its turn.
            ChainThen::Again { ordinal } => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let (remote, sem) = (wm.remote_sends.take_resume(chain.tid), wm.own_sends.take_resumed(chain.tid));
                if remote || sem { ChainThen::Resume { ordinal, remote, sem } } else { then }
            }
            _ => then,
        })?;
        next.we_args = chain.we_args;
        next.stand_ins = chain.stand_ins.clone();
        Some(next)
    }

    /// The step that sends `note` now, if it still holds and its window has
    /// a procedure: Warpine's own controls were told with the change.
    pub(super) fn focus_step(&self, note: FocusNote) -> Option<CallStep> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (hwnd, msg, mp1, mp2) = wm.focus_message(note)?;
        let pfn = wm.own_proc(hwnd);
        if pfn == 0 { return None; }
        let queue = wm.find_hmq_for_hwnd(hwnd);
        let own = super::interrupt::own_vcpu().and_then(|tid| wm.thread_queue(tid));
        if queue.is_none() || (!note.waits && queue != own) {
            // Another thread's, or no queue to send to (a window being made
            // or gone).
            wm.post_msg(hwnd, msg, mp1, mp2);
            return None;
        }
        Some(CallStep::send(pfn, hwnd, msg, mp1, mp2))
    }

    /// Thread `tid` is about to wait for a message, or looks for one: what
    /// is owed is posted, so that it does not wait on it.
    /// Whether anything was.
    pub(super) fn defer_owed_of(&self, tid: u32) -> bool {
        if !self.owes(tid) { return false; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let places = wm.defer_places(tid);
        let notices = wm.defer_notices(tid);
        (self.focus_owed_to(tid) && wm.post_owed_focus()) || places || notices
    }

    /// The default handling of `WM_FOCUSCHANGE`: "sends this message to the
    /// owner or parent, if it exists and is not the desktop".
    pub(super) fn focus_change_default(&self, tid: u32, hwnd: u32, mp1: u32, mp2: u32) -> ApiResult {
        let next = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let above = wm.get_window(hwnd).map_or(0, |w| if w.owner != 0 { w.owner } else { w.parent });
            if wm.is_frame(hwnd) || !wm.is_window(above) { None } else { wm.focus_change_taker(above) }
        };
        match next.filter(|&h| h != hwnd) {
            Some(h) => self.win_send_msg(tid, h, WM_FOCUSCHANGE, mp1.into(), mp2.into()),
            None => ApiResult::Normal(0),
        }
    }

    /// Make `hwnd` the focus window (0 = none), the control that lost the
    /// focus and the one that gained it painted. Returns the previous one.
    pub(crate) fn set_focus_window(&self, hwnd: u32) -> u32 {
        let old = self.shared.window_mgr.lock_or_recover().set_focus(hwnd);
        if old != hwnd {
            self.repaint_control(old);
            self.repaint_control(hwnd);
        }
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::interrupt::{begin_call, end_call};
    use crate::loader::threads::MAIN_TID;

    /// The vCPU of thread 1.
    const TID: u32 = 0;
    const PROC: u32 = 0x5000;
    const OK: ApiResult = ApiResult::Normal(1);

    /// Two standard frames of thread 1, each with a client that has a
    /// procedure and a child of it with one; the first is active.
    struct Two { loader: Loader, hmq: u32, frame: [u32; 2], client: [u32; 2], child: [u32; 2] }

    fn two() -> Two {
        let loader = Loader::new_mock();
        let (mut frame, mut client, mut child) = ([0; 2], [0; 2], [0; 2]);
        let hmq;
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.register_class("App".into(), PROC, 0);
            hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            for i in 0..2 {
                let f = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, 0);
                let c = wm.create_window("App".into(), f, 0);
                let k = wm.create_window("App".into(), c, 0);
                wm.frame_to_client.insert(f, c);
                for h in [f, c, k] {
                    let w = wm.get_window_mut(h).unwrap();
                    (w.visible, w.hmq) = (true, hmq);
                    if h != f { w.pfn_wp = PROC; }
                }
                wm.z_push_top(f);
                (frame[i], client[i], child[i]) = (f, c, k);
            }
            wm.start_active(frame[0]);
        }
        Two { loader, hmq, frame, client, child }
    }

    impl Two {
        /// What `call` of thread 1 has its windows told, in order, and its
        /// value.
        fn told(&self, call: impl FnOnce(&Loader) -> ApiResult) -> (Vec<Message>, u32) {
            begin_call(MAIN_TID, false);
            let result = call(&self.loader);
            let result = self.loader.send_owed(TID, result, u64::from);
            let told = match result {
                ApiResult::Normal(v) => (Vec::new(), v),
                ApiResult::CallChain(c) => {
                    assert!(c.changes_focus);
                    let sent = c.steps.iter().filter_map(|s| match s {
                        CallStep::Focus(note) => match self.loader.focus_step(*note)? {
                            CallStep::Guest { args, .. } => Some((args[0], args[1], args[2], args[3])),
                            other => panic!("{other:?}"),
                        },
                        other => panic!("{other:?}"),
                    }).collect();
                    let ChainEnd::Return(v) = self.loader.finish_chain(&c) else { panic!("the call returns") };
                    (sent, v)
                }
                other => panic!("{other:?}"),
            };
            end_call();
            told
        }

        fn posted(&self) -> Vec<Message> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let mut mq = mq.lock_or_recover();
            mq.messages.drain(..).filter(|m| [WM_ACTIVATE, WM_SETFOCUS, WM_FOCUSCHANGE, WM_SETSELECTION].contains(&m.msg))
                .map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
        }
    }

    /// The page's order, whichever call made the change, with the frame of
    /// each side named in its WM_ACTIVATE.
    #[test]
    fn the_windows_are_told_in_the_pages_order() {
        for way in 0..3 {
            let t = two();
            let ([f0, f1], [c0, c1], [_, k1]) = (t.frame, t.client, t.child);
            let gains = if way == 0 { k1 } else { c1 };
            let told = t.told(|l| match way {
                0 => l.win_focus_change(TID, k1, 0),
                1 => ApiResult::Normal(l.shared.window_mgr.lock_or_recover().set_active_window(f1).into()),
                _ => { l.shared.window_mgr.lock_or_recover().activate_frame(f1, true); OK }
            });
            assert_eq!(told, (vec![
                (c0, WM_FOCUSCHANGE, gains, 0), (gains, WM_FOCUSCHANGE, c0, 1),
                (c0, WM_SETFOCUS, gains, 0), (c0, WM_SETSELECTION, 0, 0),
                (c0, WM_ACTIVATE, 0, f0), (c1, WM_ACTIVATE, 1, f1),
                (gains, WM_SETSELECTION, 1, 0), (gains, WM_SETFOCUS, c0, 1)], 1), "way {way}");
            assert!(t.posted().is_empty(), "nothing posted as well");
            let wm = t.loader.shared.window_mgr.lock_or_recover();
            assert_eq!((wm.focused_hwnd(), wm.z_order.last().copied()), (f1, Some(f1)));
        }
    }

    /// Each flag leaves its message out, and nothing else but the raising.
    #[test]
    fn each_flag_leaves_its_message_out() {
        for (flag, out) in [(FC_NOSETFOCUS, 7), (FC_NOLOSEFOCUS, 2), (FC_NOSETACTIVE, 5),
                            (FC_NOLOSEACTIVE, 4), (FC_NOSETSELECTION, 6), (FC_NOLOSESELECTION, 3)] {
            let (all, t) = (two(), two());
            let (mut expected, _) = all.told(|l| l.win_focus_change(TID, all.child[1], 0));
            expected.remove(out);
            for m in &mut expected[..2] { m.3 |= flag << 16; }
            let (told, _) = t.told(|l| l.win_focus_change(TID, t.child[1], flag));
            assert_eq!(told, expected, "flag {flag:#x}");
            let raised = t.loader.shared.window_mgr.lock_or_recover().z_order.last() == Some(&t.frame[1]);
            assert!(raised, "the second frame was on top already");
        }
        let t = two();
        let to_first = |l: &Loader, flag| l.win_focus_change(TID, t.child[0], flag);
        t.loader.shared.window_mgr.lock_or_recover().start_active(t.frame[1]);
        t.told(|l| to_first(l, FC_NOBRINGTOTOP));
        assert_eq!(t.loader.shared.window_mgr.lock_or_recover().z_order.last(), Some(&t.frame[1]), "not raised");
        assert!(matches!(to_first(&t.loader, FC_ALL + 1), ApiResult::Normal(0)));
        assert_eq!(t.loader.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_FLAG);
    }

    /// Two changes in one call are told as one, a change and back as none,
    /// and a change made in no call is posted at once.
    #[test]
    fn a_call_tells_what_came_of_it() {
        let t = two();
        let both = |to: u32| {
            let mut wm = t.loader.shared.window_mgr.lock_or_recover();
            wm.set_active_window(t.frame[1]);
            wm.set_active_window(to);
            OK
        };
        assert_eq!(t.told(|_| both(t.frame[0])), (vec![], 1));
        assert_eq!(t.told(|_| both(t.frame[1])).0.len(), 8);
        assert_eq!(t.told(|_| OK), (vec![], 1), "told once");
        t.loader.shared.window_mgr.lock_or_recover().set_active_window(t.frame[0]);
        assert_eq!(t.posted().iter().map(|m| m.1).collect::<Vec<_>>(),
                   [WM_FOCUSCHANGE, WM_FOCUSCHANGE, WM_SETFOCUS, WM_SETSELECTION, WM_ACTIVATE, WM_ACTIVATE, WM_SETSELECTION, WM_SETFOCUS]);
    }

    /// A procedure that moves the focus while it is told of the activation:
    /// the window it was to go to hears of neither a gain nor a loss.
    #[test]
    fn a_change_taken_back_is_told_to_nobody() {
        let t = two();
        begin_call(MAIN_TID, false);
        let result = t.loader.win_focus_change(TID, t.client[1], 0);
        let ApiResult::CallChain(c) = t.loader.send_owed(TID, result, u64::from) else { panic!() };
        let steps: Vec<_> = c.steps.iter().cloned().collect();
        let step = |i: usize| { let CallStep::Focus(n) = steps[i] else { panic!() }; t.loader.focus_step(n) };
        for i in 0..6 { assert!(step(i).is_some(), "step {i}"); }
        end_call();
        // In the frame's WM_ACTIVATE.
        let (inner, _) = t.told(|l| l.win_focus_change(TID, t.child[1], 0));
        assert_eq!(inner.iter().filter(|m| m.1 != WM_FOCUSCHANGE).copied().collect::<Vec<_>>(),
                   [(t.child[1], WM_SETSELECTION, 1, 0), (t.child[1], WM_SETFOCUS, t.client[1], 1)]);
        begin_call(MAIN_TID, false);
        assert!(step(6).is_none() && step(7).is_none(), "the client is told of no gain");
        end_call();
    }

    /// A frame gives the focus back to the window of it that had it; a
    /// hidden or disabled frame is not activated by it.
    #[test]
    fn a_frame_keeps_its_focus_window() {
        let t = two();
        t.told(|l| l.win_focus_change(TID, t.child[0], 0));
        t.told(|l| l.win_focus_change(TID, t.client[1], 0));
        let (told, _) = t.told(|l| ApiResult::Normal(l.shared.window_mgr.lock_or_recover().set_active_window(t.frame[0]).into()));
        assert_eq!(told.last(), Some(&(t.child[0], WM_SETFOCUS, t.client[1], 1)));
        for spoil in [true, false] {
            let t = two();
            if let Some(w) = t.loader.shared.window_mgr.lock_or_recover().get_window_mut(t.frame[1]) {
                if spoil { w.visible = false; } else { w.style |= WS_DISABLED; }
            }
            t.told(|l| l.win_focus_change(TID, t.child[1], 0));
            assert_eq!(t.loader.shared.window_mgr.lock_or_recover().focused_hwnd(), t.frame[0]);
        }
    }

    /// The desktop server's word that another program is active takes the
    /// focus as well, and the frame's window has it again afterwards.
    #[test]
    fn a_program_that_is_active_no_more_loses_the_focus() {
        let t = two();
        let ([f0, _], [c0, _], [k0, _]) = (t.frame, t.client, t.child);
        t.told(|l| l.win_focus_change(TID, k0, 0));
        t.loader.shared.window_mgr.lock_or_recover().deactivate();
        assert_eq!(t.posted(), [(k0, WM_FOCUSCHANGE, 0, 0), (k0, WM_SETFOCUS, 0, 0), (k0, WM_SETSELECTION, 0, 0), (c0, WM_ACTIVATE, 0, f0)]);
        t.loader.shared.window_mgr.lock_or_recover().activate_frame(f0, true);
        assert_eq!(t.posted().last(), Some(&(k0, WM_SETFOCUS, 0, 1)));
    }

    /// While one thread tells the windows, another cannot change the focus,
    /// unless it handles one of the messages.
    #[test]
    fn a_change_under_way_refuses_another_thread() {
        const OTHER: u32 = 5;
        let t = two();
        let to = |l: &Loader| l.win_focus_change(OTHER, t.client[0], 0);
        t.loader.shared.window_mgr.lock_or_recover().focus_changer(TID, true);
        assert!(matches!(to(&t.loader), ApiResult::Normal(0)));
        assert_eq!(t.loader.shared.pm_errors.take(OTHER) & 0xFFFF, PMERR_CANNOT_SET_FOCUS);
        t.loader.shared.window_mgr.lock_or_recover().hooks.enter_send(OTHER);
        assert!(matches!(to(&t.loader), ApiResult::Normal(1)));
        t.loader.shared.window_mgr.lock_or_recover().hooks.leave_send(OTHER);
        t.loader.shared.window_mgr.lock_or_recover().forget_thread(TID);
        assert!(matches!(to(&t.loader), ApiResult::Normal(1)), "its thread ended");
    }

    /// To another thread's windows a change is posted, unless the program
    /// asked for the focus: that thread may be waiting for this one.
    #[test]
    fn another_thread_is_not_waited_for() {
        for asked in [false, true] {
            let t = two();
            let (theirs, ours) = (t.frame[0], t.frame[1]);
            {
                let mut wm = t.loader.shared.window_mgr.lock_or_recover();
                let q = wm.create_mq(437);
                wm.tid_to_hmq.insert(5, t.hmq);
                wm.tid_to_hmq.insert(TID, q);
                for h in [ours, t.client[1], t.child[1]] { wm.get_window_mut(h).unwrap().hmq = q; }
            }
            let (sent, _) = t.told(|l| {
                if asked { return l.win_focus_change(TID, t.client[1], 0); }
                ApiResult::Normal(l.shared.window_mgr.lock_or_recover().set_active_window(ours).into())
            });
            let posted = t.posted();
            let lost = |m: &Message| m.0 == t.client[0];
            assert_eq!((sent.iter().filter(|m| lost(m)).count(), posted.len()), if asked { (4, 0) } else { (0, 4) });
            assert_eq!(sent.iter().filter(|m| !lost(m)).count(), 4);
            assert_eq!(posted.last().map(|m| (m.1, m.3)), (!asked).then_some((WM_ACTIVATE, theirs)));
        }
    }

    /// A call that changes nothing leaves nothing for the next change: that
    /// one is posted to another thread all the same, and told whole.
    #[test]
    fn a_call_that_changes_nothing_is_forgotten() {
        for flags in [0, FC_NOSETFOCUS | FC_NOSETACTIVE] {
            let t = two();
            {
                let mut wm = t.loader.shared.window_mgr.lock_or_recover();
                let q = wm.create_mq(437);
                wm.tid_to_hmq.insert(5, t.hmq);
                wm.tid_to_hmq.insert(TID, q);
                for h in [t.frame[1], t.client[1], t.child[1]] { wm.get_window_mut(h).unwrap().hmq = q; }
            }
            let has_it = t.loader.shared.window_mgr.lock_or_recover().focus_receiver();
            assert!(t.told(|l| l.win_focus_change(TID, has_it, flags)).0.is_empty() && t.posted().is_empty());
            let (sent, _) = t.told(|l| ApiResult::Normal(l.shared.window_mgr.lock_or_recover().set_active_window(t.frame[1]).into()));
            assert_eq!((sent.len(), t.posted().len()), (4, 4));
        }
    }

    /// A window destroyed with the focus is told nothing, and those that
    /// follow it hear of their gain.
    #[test]
    fn a_destroyed_window_is_told_nothing() {
        let t = two();
        t.told(|l| l.win_focus_change(TID, t.child[0], 0));
        let (told, _) = t.told(|l| { l.shared.window_mgr.lock_or_recover().destroy_window(t.child[0]); OK });
        let c = t.client[0];
        assert_eq!(told, vec![(c, WM_FOCUSCHANGE, 0, 1), (c, WM_SETSELECTION, 1, 0), (c, WM_SETFOCUS, 0, 1)]);
    }

    /// A modal dialog that goes gives the activation to its owner's frame,
    /// not to the frame below that is not disabled by it.
    #[test]
    fn a_dialog_that_goes_activates_its_owner() {
        let t = two();
        let mut wm = t.loader.shared.window_mgr.lock_or_recover();
        wm.start_active(t.frame[1]);
        let dialog = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, t.hmq);
        let w = wm.get_window_mut(dialog).unwrap();
        (w.visible, w.owner) = (true, t.client[1]);
        wm.z_push_top(dialog);
        wm.put_active(dialog);
        wm.begin_modal_dialog(dialog, true);
        wm.end_modal_dialog(dialog);
        assert_eq!((wm.focused_hwnd(), wm.z_order.last().copied()), (t.frame[1], Some(t.frame[1])));
    }

    /// Only this module writes the state.
    #[test]
    fn the_state_changes_in_one_place() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for name in std::fs::read_dir(src.join("loader")).unwrap().flatten().map(|e| e.path()) {
            if name.extension().is_none_or(|e| e != "rs") || name.ends_with("pm_focus.rs") { continue; }
            let text = std::fs::read_to_string(&name).unwrap();
            assert!(!text.contains(".focus.window") && !text.contains(".focus.frame"), "{}", name.display());
        }
    }
}
