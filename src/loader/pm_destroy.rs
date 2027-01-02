// SPDX-License-Identifier: GPL-3.0-or-later

//! Window destruction with `WM_DESTROY` (`WinDestroyWindow`, the end of
//! `WinDlgBox`).
//!
//! Following the `WinDestroyWindow` reference, the window is hidden, then
//! `WM_DESTROY` is sent first to the window being destroyed and then to its
//! child windows — each window before its own children — while all of them
//! still exist. Only after the last `WM_DESTROY` has returned are the
//! windows removed ([`WindowManager::destroy_window`]).
//!
//! A frame's `WM_DESTROY` processing (Warpine's frame default) also destroys
//! the windows it owns and the windows owned by its descendants (a dialog
//! owned by the client, an owned frame): they get their `WM_DESTROY` right
//! after the frame's and before its children's (that order is Warpine's
//! choice). An active frame passes activation to the next frame in
//! Z-order, as Alt+Esc would (`WindowManager::activate_next_frame`:
//! `WM_ACTIVATE` to both); with none, no frame is active. If the focus is
//! in the frame, it moves to the frame's parent (none for a frame on the
//! desktop: the next active frame's client).
//!
//! The messages are sent synchronously, like `WinSendMsg`: a window with a
//! guest window procedure is called through a `FrameKind::DestroyWindows`
//! callback frame (`vcpu.rs`), whose return continues the walk
//! ([`Loader::advance_destroy`]); built-in controls and windows without a
//! procedure get Warpine's default handling, which does nothing more.
//!
//! The walk is lazy: a window's children and owned windows are collected
//! after its own `WM_DESTROY` has returned, so a child that the handler
//! destroys itself is simply gone, and every window is visited once per
//! destruction (`DestroyChain::visited`) — owner cycles cannot loop.
//! Re-entrancy: a `WM_DESTROY` handler may call `WinDestroyWindow` on any
//! window. For a window already sent `WM_DESTROY` (itself, its parent, the
//! window being destroyed) the call returns TRUE and does nothing: that
//! window goes when the destruction in progress ends. Destroying another
//! window starts a nested destruction, which passes over windows that had
//! `WM_DESTROY` already (walking on to their children), so no window gets
//! the message twice.

use std::collections::{HashSet, VecDeque};

use super::pm_types::WindowManager;
use super::{ApiResult, Loader, MutexExt};

/// The state of one destruction: which windows still have to be sent
/// `WM_DESTROY`, and which windows are removed at the end.
#[derive(Debug)]
pub(crate) struct DestroyChain {
    /// What the destroying API returns when the chain ends (TRUE for
    /// `WinDestroyWindow`, the dialog result for `WinDlgBox`).
    pub result: u32,
    /// Windows waiting for `WM_DESTROY`; the last one is next.
    pending: Vec<u32>,
    /// The window whose `WM_DESTROY` is being processed: its children and
    /// owned windows are collected when it returns.
    current: u32,
    /// Windows this chain has reached.
    visited: HashSet<u32>,
    /// The roots of the subtrees removed at the end: the window itself and
    /// the windows owned by destroyed frames.
    removals: Vec<u32>,
    /// The windows this chain sent `WM_DESTROY`, in that order.
    sent: Vec<u32>,
    /// The hooks still to call once every `WM_DESTROY` has returned (round
    /// eight P2); `None` before.
    hooks: Option<VecDeque<DestroyHook>>,
    /// The window device context the hook called now is about: 0 for a
    /// destroy-window hook.
    freed_dc: u32,
    /// The thread marked as running hooks while the destroy-window hooks
    /// run, so that what they do calls no hooks again (code review
    /// 2026-12-16).
    hook_tid: Option<u32>,
    /// The window sent `WM_RENDERALLFMTS` and its procedure, whose
    /// `WM_DESTROY` is next (`pm_clipboard.rs`).
    rendering: Option<(u32, u32)>,
}

/// A hook call of a destruction, for window `hwnd`: the device-context
/// hook `proc` for its device context `hdc`, a destroy-window hook when
/// that is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DestroyHook {
    hwnd: u32,
    proc: u32,
    hdc: u32,
}

impl DestroyChain {
    pub(crate) fn new(root: u32, result: u32) -> Self {
        DestroyChain {
            result,
            pending: vec![root],
            current: 0,
            visited: HashSet::new(),
            removals: vec![root],
            sent: Vec::new(),
            hooks: None,
            freed_dc: 0,
            hook_tid: None,
            rendering: None,
        }
    }

    /// The arguments of the call of `proc_addr` for `hwnd` that the chain
    /// makes next: once the hooks are being called, a destroy-window hook's
    /// `(hab, hwnd, ulReserved)` or a device-context hook's `(hab, hdc,
    /// hwnd, FALSE)`, else `WM_RENDERALLFMTS` or `WM_DESTROY` to the window
    /// procedure.
    pub(crate) fn call_args(&self, hwnd: u32) -> Vec<u32> {
        if self.freed_dc != 0 {
            vec![super::constants::MOCK_HAB, self.freed_dc, hwnd, 0]
        } else if self.hooks.is_some() {
            vec![super::constants::MOCK_HAB, hwnd, 0]
        } else if self.rendering.is_some() {
            vec![hwnd, super::constants::WM_RENDERALLFMTS, 0, 0]
        } else {
            vec![hwnd, super::constants::WM_DESTROY, 0, 0]
        }
    }
}

/// How a request to destroy a window starts.
#[derive(Debug)]
pub(crate) enum DestroyStart {
    /// No such window (`PMERR_INVALID_HWND`): FALSE.
    Invalid,
    /// The window belongs to another thread's message queue: FALSE.
    WrongThread,
    /// The window has been sent `WM_DESTROY` already and goes when that
    /// destruction ends: TRUE, nothing more is done.
    InProgress,
    /// Run this chain.
    Start(Box<DestroyChain>),
}

impl WindowManager {
    /// Start destroying `hwnd` on behalf of thread `tid` (`None`: an
    /// implicit destruction, which any thread may do), with `result` as the
    /// value returned when it ends.
    pub(crate) fn begin_destroy(&self, hwnd: u32, tid: Option<u32>, result: u32) -> DestroyStart {
        let Some(w) = self.get_window(hwnd) else { return DestroyStart::Invalid };
        if let Some(tid) = tid && w.hmq != 0 && self.thread_queue(tid) != Some(w.hmq) {
            return DestroyStart::WrongThread;
        }
        if self.destroying.contains(&hwnd) {
            return DestroyStart::InProgress;
        }
        DestroyStart::Start(Box::new(DestroyChain::new(hwnd, result)))
    }

    /// The next window of `chain` to be sent `WM_DESTROY`, with the window
    /// procedure to send it to (0: Warpine's default handling), or `None`
    /// when every window has had it. The window is marked as destroying;
    /// the window being destroyed (and each owned window) is hidden first,
    /// and a frame moves the focus out of itself.
    pub(crate) fn destroy_step(&mut self, chain: &mut DestroyChain) -> Option<(u32, u32)> {
        loop {
            let done = std::mem::take(&mut chain.current);
            if done != 0 {
                self.collect_destroy_followers(chain, done);
            }
            let h = chain.pending.pop()?;
            if !chain.visited.insert(h) || !self.is_window(h) {
                continue;
            }
            if self.destroying.contains(&h) {
                // An outer destruction sent it WM_DESTROY already; its
                // children may still be waiting.
                chain.current = h;
                continue;
            }
            self.destroying.insert(h);
            if chain.removals.contains(&h) {
                let seen = self.seen_in_parent(h);
                if let Some(w) = self.get_window_mut(h) { w.visible = false; }
                self.mark_dirty(h);
                if let Some((parent, at)) = seen && !self.destroying.contains(&parent) { self.uncover(parent, at); }
            }
            // The active window passes activation to the next frame, as for
            // Alt+Esc (the WinDestroyWindow reference).
            if self.is_frame(h) && self.focused_hwnd() == h {
                self.activate_next_frame(h);
            }
            if self.is_frame(h) && self.focus_hwnd() != 0 && self.is_same_or_descendant(self.focus_hwnd(), h) {
                let parent = self.get_window(h).map_or(0, |w| w.parent);
                self.set_focus(if self.is_window(parent) { parent } else { self.saved_focus() });
            }
            chain.current = h;
            chain.sent.push(h);
            return Some((h, self.destroy_proc(h)));
        }
    }

    /// Queue what follows `hwnd` after its `WM_DESTROY`: the windows it or
    /// its descendants own ("If hwnd is the owner of other windows, those
    /// are destroyed too"), then its children, in that order.
    fn collect_destroy_followers(&self, chain: &mut DestroyChain, hwnd: u32) {
        let Some(w) = self.get_window(hwnd) else { return };
        let mut next: Vec<u32> = Vec::new();
        // Once for each window that goes with what is below it.
        if chain.removals.contains(&hwnd) {
            for owned in self.owned_outside(hwnd) {
                if !chain.removals.contains(&owned) {
                    chain.removals.push(owned);
                }
                next.push(owned);
            }
        }
        next.extend(w.children.iter().copied());
        chain.pending.extend(next.into_iter().rev());
    }

    /// The windows owned by `frame` or by one of its descendants that lie
    /// outside its subtree, each counted once (an owned window's own
    /// descendants go with it), in handle order.
    fn owned_outside(&self, frame: u32) -> Vec<u32> {
        let mut handles: Vec<u32> = self.window_handles();
        handles.sort_unstable();
        let candidates: Vec<u32> = handles.into_iter().filter(|&h| {
            let owner = self.get_window(h).map_or(0, |w| w.owner);
            owner != 0 && self.is_window(owner)
                && self.is_same_or_descendant(owner, frame)
                && !self.is_same_or_descendant(h, frame)
        }).collect();
        candidates.iter().copied().filter(|&h| {
            let parent = self.get_window(h).map_or(0, |w| w.parent);
            !candidates.iter().any(|&c| c != h && self.is_same_or_descendant(parent, c))
        }).collect()
    }

    /// The procedure `WM_DESTROY` goes to: the window's own, except for a
    /// standard frame that has not been subclassed — Warpine gives a frame
    /// its client's class procedure, but a frame's messages belong to the
    /// frame control, whose default is Warpine's.
    /// Also what a broadcast reaches a frame with (round eight P2).
    pub(crate) fn destroy_proc(&self, hwnd: u32) -> u32 {
        self.own_proc(hwnd)
    }

    /// The procedure of window `hwnd` itself: its `pfn_wp`, but 0 (the
    /// frame control, Warpine's) for a standard frame not subclassed.
    pub(crate) fn own_proc(&self, hwnd: u32) -> u32 {
        let Some(w) = self.get_window(hwnd) else { return 0 };
        if self.frame_to_client.contains_key(&hwnd)
            && self.get_class(&w.class_name).is_some_and(|c| c.pfn_wp == w.pfn_wp) {
            return 0;
        }
        w.pfn_wp
    }

    /// The procedure a built-in control was subclassed with, if it was
    /// (round nine P3).
    pub(crate) fn subclass_proc(&self, hwnd: u32) -> Option<u32> {
        let w = self.get_window(hwnd)?;
        (w.pfn_wp != 0 && WindowManager::has_hosts_procedure(&w.class_name)).then_some(w.pfn_wp)
    }

    /// Where message `msg` (`mp1` its first parameter) to window `hwnd`
    /// goes, as `(procedure, window)`: a standard frame not subclassed
    /// takes it in its frame control (procedure 0, Warpine's), which
    /// passes the messages it hands on to its client there (round nine
    /// P2: they went to the client's class procedure with the frame's
    /// handle); any other window, its own procedure.
    pub(crate) fn message_route(&self, hwnd: u32, msg: u32, mp1: u32) -> (u32, u32) {
        let own = self.own_proc(hwnd);
        if own != 0 || !self.frame_to_client.contains_key(&hwnd) || !frame_passes_on(msg, mp1) {
            return (own, hwnd);
        }
        match self.frame_to_client.get(&hwnd).copied().filter(|&c| c != hwnd && self.is_window(c)) {
            Some(client) => (self.get_window(client).map_or(0, |w| w.pfn_wp), client),
            None => (0, hwnd),
        }
    }

    /// The destroy-window hooks (`HK_DESTROYWINDOW`) for the windows
    /// `chain` sent `WM_DESTROY`, in that order, each its queue's hooks
    /// (round eight P2: "sent after the WM_DESTROY message has been sent and
    /// just before the window becomes invalid", the PM Reference), then the
    /// device-context hooks for the window device contexts that go with
    /// them.
    fn destroy_hooks(&mut self, chain: &mut DestroyChain) -> VecDeque<DestroyHook> {
        let mut calls = VecDeque::new();
        // The windows' thread: none while it already runs hooks.
        let hmq = chain.sent.iter().find_map(|&h| self.get_window(h).map(|w| w.hmq));
        let tid = hmq.and_then(|q| self.tid_to_hmq.iter().find(|(_, m)| **m == q).map(|(t, _)| *t));
        if tid.is_some_and(|t| self.hooks.in_hook(t)) { return calls; }
        for &h in &chain.sent {
            let Some(w) = self.get_window(h) else { continue };
            for p in self.hooks.procs(w.hmq, super::pm_hook::HK_DESTROYWINDOW) {
                calls.push_back(DestroyHook { hwnd: h, proc: p, hdc: 0 });
            }
        }
        for &h in &chain.sent {
            let (Some(w), Some(hdc)) = (self.get_window(h), self.window_dc(h)) else { continue };
            for p in self.hooks.procs(w.hmq, super::pm_hook::HK_WINDOWDC) {
                calls.push_back(DestroyHook { hwnd: h, proc: p, hdc });
            }
        }
        if let Some(t) = tid && !calls.is_empty() {
            self.hooks.enter_hook(t);
            chain.hook_tid = Some(t);
        }
        calls
    }

    /// The device context `WinOpenWindowDC` made for window `hwnd`.
    pub(super) fn window_dc(&self, hwnd: u32) -> Option<u32> {
        self.dcs.iter().find(|&(_, &dc)| dc == super::pm_types::DeviceContext::Window(hwnd)).map(|(&h, _)| h)
    }

    /// The next hook of `chain` still registered (one a
    /// hook released before its turn is not called); the thread's hook
    /// mark taken off when none is left.
    fn next_destroy_hook(&mut self, chain: &mut DestroyChain) -> Option<(u32, u32)> {
        while let Some(DestroyHook { hwnd, proc, hdc }) = chain.hooks.as_mut().and_then(VecDeque::pop_front) {
            let kind = if hdc != 0 { super::pm_hook::HK_WINDOWDC } else { super::pm_hook::HK_DESTROYWINDOW };
            if hdc != 0 && !self.dcs.contains_key(&hdc) { continue; }
            let hmq = self.get_window(hwnd).map(|w| w.hmq);
            if hmq.is_some_and(|q| self.hooks.procs(q, kind).contains(&proc)) {
                chain.freed_dc = hdc;
                return Some((hwnd, proc));
            }
        }
        chain.freed_dc = 0;
        if let Some(t) = chain.hook_tid.take() { self.hooks.leave_hook(t); }
        None
    }

    /// End `chain`: remove the destroyed windows. Returns the frames that
    /// survive but lost their menu bar with them.
    pub(crate) fn destroy_finish(&mut self, chain: &DestroyChain) -> Vec<u32> {
        let removed = |wm: &Self, h: u32| chain.removals.iter().any(|&r| wm.is_same_or_descendant(h, r));
        let bare: Vec<u32> = self.frame_to_client.keys().copied()
            .filter(|&f| !removed(self, f))
            .filter(|&f| self.get_window(f).is_some_and(|w| w.menu_hwnd != 0 && removed(self, w.menu_hwnd)))
            .collect();
        for &r in &chain.removals {
            self.destroy_window(r);
        }
        bare
    }
}

impl Loader {
    /// WinDestroyWindow (PMWIN 728) on thread `tid`.
    /// Discard a window just made whose WM_CREATE answered TRUE
    /// (WinCreateWindow's window, WinCreateStdWindow's frame, a dialog
    /// template's item): removed with its descendants, no window procedure
    /// called (Warpine's choice: the Reference says only that the window
    /// is discarded).
    pub(crate) fn discard_created_window(&self, hwnd: u32) {
        let start = self.shared.window_mgr.lock_or_recover().begin_destroy(hwnd, None, 0);
        if let DestroyStart::Start(chain) = start { self.destroy_without_calls(chain); }
    }

    pub(crate) fn win_destroy_window(&self, tid: u32, hwnd: u32) -> ApiResult {
        let start = self.shared.window_mgr.lock_or_recover().begin_destroy(hwnd, Some(tid), 1);
        match start {
            DestroyStart::Invalid => self.pm_fail(tid, super::constants::PMERR_INVALID_HWND),
            // Only the window's own thread destroys it (unverified code).
            DestroyStart::WrongThread => self.pm_fail(tid, super::constants::PMERR_INVALID_HWND),
            DestroyStart::InProgress => ApiResult::Normal(1),
            DestroyStart::Start(chain) => self.run_destroy(chain),
        }
    }

    /// Destroy dialog `dialog` at the end of `WinDlgBox`, returning
    /// `result` to its caller when done.
    pub(crate) fn destroy_dialog(&self, dialog: u32, result: u32) -> ApiResult {
        let start = self.shared.window_mgr.lock_or_recover().begin_destroy(dialog, None, result);
        match start {
            DestroyStart::Start(chain) => self.run_destroy(chain),
            _ => ApiResult::Normal(result),
        }
    }

    /// Run `chain` on the host until a guest window procedure has to be
    /// called (`ApiResult::DestroyWindows`) or it has ended
    /// (`ApiResult::Normal` with its result).
    pub(crate) fn run_destroy(&self, mut chain: Box<DestroyChain>) -> ApiResult {
        match self.advance_destroy(&mut chain) {
            Some((hwnd, wnd_proc)) => ApiResult::DestroyWindows { chain, hwnd, wnd_proc },
            None => ApiResult::Normal(chain.result),
        }
    }

    /// A destruction an exception left, in a `WM_DESTROY` or a
    /// destroy-window hook (ADR-0207 addendum 2026-12-18, the third), or
    /// whose thread ended in one: the rest of it is carried out with no
    /// procedure called. The windows not yet reached are walked as the
    /// chain walks them (hidden, the focus moved out, the windows owned by
    /// a frame collected), the hooks not yet called are skipped and the
    /// thread leaves its hooks, and the windows are removed as at the
    /// chain's end. The destroying API's result goes nowhere.
    pub(crate) fn destroy_left(&self, chain: Box<DestroyChain>) {
        log::warn!("WinDestroyWindow: an exception left a WM_DESTROY or a destroy-window hook; the windows go without more calls");
        self.destroy_without_calls(chain);
    }

    /// A modal dialog whose loop an exception left (ADR-0207 addendum of
    /// round thirty-one), or whose thread ended in it: ended as a
    /// dismissed one (off the screen, the windows it disabled enabled
    /// again), and destroyed with no procedure called when its call
    /// destroys it (`WinDlgBox`, a message box, a standard dialog) or it
    /// was still being made (`created`: no caller has its handle).
    pub(crate) fn dialog_left(&self, dialog: u32, created: bool) {
        let start = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.is_window(dialog) { return; }
            let (_, destroy) = wm.end_modal_dialog(dialog);
            if !(destroy || created) { return; }
            wm.begin_destroy(dialog, None, 0)
        };
        log::warn!("dialog {dialog:#x}: an exception left its loop or its creation; it goes without more calls");
        if let DestroyStart::Start(chain) = start { self.destroy_without_calls(chain); }
    }

    /// Remove `chain`'s windows as at its end, calling no procedure and
    /// no hook.
    fn destroy_without_calls(&self, mut chain: Box<DestroyChain>) {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            while wm.destroy_step(&mut chain).is_some() {}
            if let Some(t) = chain.hook_tid.take() { wm.hooks.leave_hook(t); }
        }
        chain.hooks = Some(VecDeque::new());
        let next = self.advance_destroy(&mut chain);
        debug_assert!(next.is_none(), "no call is left to make");
    }

    /// Continue `chain` after the last `WM_DESTROY` returned: windows with
    /// Warpine's default handling are passed on the spot; the next one with
    /// a guest procedure is returned. `None` = all were sent and the
    /// windows have been removed.
    pub(crate) fn advance_destroy(&self, chain: &mut DestroyChain) -> Option<(u32, u32)> {
        if let Some(next) = chain.rendering.take() { return Some(next); }
        loop {
            let step = self.shared.window_mgr.lock_or_recover().destroy_step(chain);
            match step {
                Some((hwnd, 0)) => {
                    log::debug!("WM_DESTROY hwnd={hwnd:#x} (default handling)");
                }
                Some((hwnd, wnd_proc)) => {
                    // The clipboard's owner gives what it promised first.
                    if self.clip_owes(hwnd) { chain.rendering = Some((hwnd, wnd_proc)); }
                    log::debug!("WM_DESTROY hwnd={hwnd:#x} → 0x{wnd_proc:08X}");
                    return Some((hwnd, wnd_proc));
                }
                None => break,
            }
        }
        // Then the destroy-window hooks, while the windows still exist.
        if chain.hooks.is_none() {
            let hooks = self.shared.window_mgr.lock_or_recover().destroy_hooks(chain);
            chain.hooks = Some(hooks);
        }
        let next = self.shared.window_mgr.lock_or_recover().next_destroy_hook(chain);
        if let Some((hwnd, hook)) = next {
            log::debug!("destruction hook hwnd={hwnd:#x} → 0x{hook:08X}");
            return Some((hwnd, hook));
        }
        let bare = self.shared.window_mgr.lock_or_recover().destroy_finish(chain);
        // Destroyed windows no longer wait for their first show (ADR-0208):
        // a later window given a reused handle is a new one.
        self.forget_destroyed_user_presparams_windows();
        self.free_pending_guest_blocks();
        for frame in bare {
            if self.shared.window_mgr.lock_or_recover().is_window(frame) {
                self.attach_menu_to_frame(frame, 0);
            }
        }
        None
    }
}


/// Whether the frame control passes message `msg` (`mp1` its first
/// parameter) on to its client (PM Reference, "Frame Control Window
/// Messages": `WM_COMMAND` and `WM_CLOSE` to the client, and
/// `WM_INITMENU`, `WM_MENUSELECT`, `WM_DRAWITEM` and `WM_MEASUREITEM` of
/// the action bar, `FID_MENU`). Warpine passes on too what its frame
/// controls and the Shell send the frame for the program to answer
/// (unverified): their notifications (`WM_CONTROL`, `WM_HELP`, the scroll
/// bars', `WM_CONTROLPOINTER`, `WM_MENUEND`) and `WM_SAVEAPPLICATION`;
/// `WM_MENUSELECT` whichever menu sent it, DDE's messages, and the help
/// manager's (`HM_*`, as in the example of `DdfInitialize`).
///
/// So everything but what is a frame's own: what the frame procedure
/// handles, and what is about one window (its making and end, its place,
/// painting and focus). `WM_CHAR` and what is done with the buttons stay
/// too: their default goes to the owner, which for a client is the frame.
pub(crate) fn frame_passes_on(msg: u32, mp1: u32) -> bool {
    use super::constants::*;
    use super::im32::{WM_IMECONTROL, WM_IMENOTIFY, WM_IMEREQUEST};
    use super::pm_focus::WM_SETSELECTION;
    use super::pm_presparam::WM_PRESPARAMCHANGED;
    match msg {
        // The system menu's own are the frame's (mp1, the menu's ID).
        WM_INITMENU | WM_DRAWITEM | WM_MEASUREITEM => mp1 & 0xFFFF != FID_SYSMENU,
        super::pm_place::WM_SHOW => true,
        0..=WM_SETSELECTION | WM_SYSCOMMAND | WM_PAINT | WM_PRESPARAMCHANGED | WM_QUIT
        | WM_QUERYDLGCODE | WM_INITDLG | WM_MATCHMNEMONIC => false,
        FRAME_MESSAGES_FIRST..=FRAME_MESSAGES_LAST => false,
        // What a window is asked about itself.
        WM_QUERYCONVERTPOS | WM_QUERYCTLTYPE => false,
        WM_CHAR | WM_IMECONTROL | WM_IMEREQUEST | WM_IMENOTIFY => false,
        m if super::pm_input::is_pointer_message(m) || m == super::pm_lazydrag::WM_PICKUP => false,
        // A drag's and Warpine's own. (The help manager's go on: the
        // example of `DdfInitialize` names a frame to it and answers in
        // the client.)
        DRAG_MESSAGES_FIRST..=DRAG_MESSAGES_LAST | OWN_MESSAGES_FIRST..=OWN_MESSAGES_LAST => false,
        _ => true,
    }
}

/// The frame control's own messages: `WM_FLASHWINDOW` to
/// `WM_SETHELPINFO`.
const FRAME_MESSAGES_FIRST: u32 = 0x0040;
const FRAME_MESSAGES_LAST: u32 = 0x005C;
use super::pm_asked::{WM_QUERYCONVERTPOS, WM_QUERYCTLTYPE};
/// `DM_*` (`<pmstddlg.h>`).
const DRAG_MESSAGES_FIRST: u32 = 0x0310;
const DRAG_MESSAGES_LAST: u32 = 0x032F;
/// Warpine's own (`WM_WRP*`).
const OWN_MESSAGES_FIRST: u32 = 0x0FB0;
const OWN_MESSAGES_LAST: u32 = 0x0FBF;

#[cfg(test)]
mod tests {
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::pm_win::tests::{call_pmwin, window_with_entry, write_stack};
    use super::*;
    use crate::loader::constants::*;
    use crate::loader::pm_types::{DeviceContext, PsOrigin};

    const PROC: u32 = 0x1234;

    /// Run `chain` as the guest would, returning at once from every
    /// `WM_DESTROY`, and calling `during(hwnd)` inside each handler.
    fn drive(loader: &Loader, first: ApiResult, mut during: impl FnMut(u32)) -> (Vec<u32>, u32) {
        let mut sent = Vec::new();
        let mut r = first;
        loop {
            match r {
                ApiResult::Normal(v) => return (sent, v),
                ApiResult::DestroyWindows { mut chain, hwnd, wnd_proc } => {
                    assert_ne!(wnd_proc, 0);
                    sent.push(hwnd);
                    during(hwnd);
                    r = match loader.advance_destroy(&mut chain) {
                        Some((hwnd, wnd_proc)) => ApiResult::DestroyWindows { chain, hwnd, wnd_proc },
                        None => ApiResult::Normal(chain.result),
                    };
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    /// A window closed by `WinDestroyWindow`, not dismissed: the frame that
    /// is active then has the focus where it was.
    #[test]
    fn a_destroyed_window_gives_the_focus_back() {
        let loader = Loader::new_mock();
        let (frame, client, ..) = tree(&loader);
        let (dialog, field) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let field = wm.create_window("WC_ENTRYFIELD".to_string(), client, hmq);
            let dialog = wm.create_window("WC_FRAME".to_string(), HWND_DESKTOP, hmq);
            let inside = wm.create_window("App".to_string(), dialog, hmq);
            wm.frame_to_client.insert(dialog, inside);
            wm.z_push_top(dialog);
            for h in [frame, client, field, dialog, inside] { wm.get_window_mut(h).unwrap().visible = true; }
            wm.start_focus(field);
            wm.start_active(dialog);
            wm.set_focus(inside);
            (dialog, field)
        };
        let first = loader.win_destroy_window(0, dialog);
        drive(&loader, first, |_| {});
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!((wm.focused_hwnd(), wm.focus_hwnd()), (frame, field));
    }

    /// Round nine P2: a frame not subclassed takes its messages in its
    /// frame control, which passes the documented ones on to its client;
    /// a subclassed frame takes them all in its subclass.
    #[test]
    fn a_frame_takes_its_messages_in_its_frame_control() {
        let loader = Loader::new_mock();
        let (frame, client, ..) = tree(&loader);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.message_route(frame, WM_USER, 0), (PROC, client), "not the frame's to process");
        assert_eq!(wm.message_route(frame, WM_TIMER, 0), (PROC, client));
        for own in [WM_ACTIVATE, WM_PAINT, WM_CHAR, WM_BUTTON1DOWN, WM_FORMATFRAME, crate::loader::bus_api::WM_WRPBUS,
                    WM_QUERYCTLTYPE, WM_QUERYCONVERTPOS, crate::loader::pm_asked::WM_QUERYHELPINFO, crate::loader::pm_asked::WM_SETHELPINFO,
                    crate::loader::pm_nextmenu::WM_NEXTMENU] {
            assert_eq!(wm.message_route(frame, own, 0), (0, frame), "{own:#x} is the frame control's");
        }
        assert_eq!(wm.message_route(frame, WM_SYSCOMMAND, 0), (0, frame));
        assert_eq!(wm.message_route(frame, WM_COMMAND, 7), (PROC, client), "passed on to the client");
        for help in [HM_QUERY_DDF_DATA, HM_QUERY_KEYS_HELP, HM_ERROR, HM_NOTIFY] {
            assert_eq!(wm.message_route(frame, help, 0), (PROC, client), "{help:#x}: the help manager's");
        }
        assert_eq!(wm.message_route(frame, WM_INITMENU, FID_MENU), (PROC, client), "the action bar's");
        assert_eq!(wm.message_route(frame, WM_INITMENU, FID_SYSMENU), (0, frame), "the system menu's");
        assert_eq!(wm.message_route(frame, super::super::pm_dde::WM_DDE_INITIATE, 0), (PROC, client));
        assert_eq!(wm.message_route(client, WM_USER, 0), (PROC, client), "any other window: its own");
        drop(wm);
        const SUBCLASS: u32 = 0x5600;
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.get_window_mut(frame).unwrap().pfn_wp = SUBCLASS;
        assert_eq!(wm.message_route(frame, WM_USER, 0), (SUBCLASS, frame));
        assert_eq!(wm.message_route(frame, WM_COMMAND, 7), (SUBCLASS, frame), "the subclass passes it on itself");
    }

    /// Frame + client (class "App" with a procedure) with two children of
    /// the class, a WC_BUTTON grandchild under the first, all on thread 0.
    fn tree(loader: &Loader) -> (u32, u32, u32, u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("App".into(), PROC, 0);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        wm.get_window_mut(frame).unwrap().visible = true;
        wm.z_push_top(frame);
        wm.start_active(frame);
        let a = wm.create_window("App".into(), client, hmq);
        let b = wm.create_window("App".into(), client, hmq);
        let button = wm.create_window("WC_BUTTON".into(), a, hmq);
        (frame, client, a, b, button)
    }

    /// The destroy-window hooks are called after the last `WM_DESTROY`,
    /// once per window sent it and in that order, with `(hab, hwnd, 0)`,
    /// while every window still exists (round eight P2).
    #[test]
    fn destroy_window_hooks_follow_the_last_wm_destroy_before_the_windows_go() {
        use crate::loader::pm_hook::HK_DESTROYWINDOW;
        const HOOK: u32 = 0x7700;
        let loader = Loader::new_mock();
        let (frame, client, a, b, button) = tree(&loader);
        assert!(loader.shared.window_mgr.lock_or_recover().hooks.set(0, HK_DESTROYWINDOW, HOOK));
        let mut r = loader.win_destroy_window(0, client);
        let (mut destroys, mut hooks) = (Vec::new(), Vec::new());
        loop {
            match r {
                ApiResult::Normal(v) => { assert_eq!(v, 1); break; }
                ApiResult::DestroyWindows { mut chain, hwnd, wnd_proc } => {
                    let args = chain.call_args(hwnd);
                    if wnd_proc == HOOK {
                        assert_eq!(args, [MOCK_HAB, hwnd, 0]);
                        let wm = loader.shared.window_mgr.lock_or_recover();
                        for w in [client, a, b, button] { assert!(wm.is_window(w), "{w:#x} exists in the hook"); }
                        hooks.push(hwnd);
                    } else {
                        assert!(hooks.is_empty(), "every WM_DESTROY before the hooks");
                        assert_eq!(args, [hwnd, WM_DESTROY, 0, 0]);
                        destroys.push(hwnd);
                    }
                    r = match loader.advance_destroy(&mut chain) {
                        Some((hwnd, wnd_proc)) => ApiResult::DestroyWindows { chain, hwnd, wnd_proc },
                        None => ApiResult::Normal(chain.result),
                    };
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(destroys, [client, a, b], "the button has no procedure");
        assert_eq!(hooks, [client, a, button, b], "a hook per window sent WM_DESTROY, in that order");
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.is_window(frame) && !wm.is_window(client) && !wm.is_window(button));
    }

    /// `HK_WINDOWDC`: TRUE when `WinOpenWindowDC` makes a window's device
    /// context, once, and FALSE when the window's destruction frees it,
    /// after the destroy-window hooks, while both still exist.
    #[test]
    fn device_context_hooks_hear_of_a_window_dc_made_and_freed() {
        use crate::loader::pm_hook::{CallStep, HK_DESTROYWINDOW, HK_WINDOWDC};
        use crate::loader::vm_backend::mock::MockVcpu;
        const HOOK: u32 = 0x7700;
        const DC_HOOK: u32 = 0x7800;
        let l = Loader::new_mock();
        let (_, client, a, _, _) = tree(&l);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            assert!(wm.hooks.set(0, HK_DESTROYWINDOW, HOOK) && wm.hooks.set(0, HK_WINDOWDC, DC_HOOK));
        }
        let open = || {
            let mut vcpu = MockVcpu::new();
            vcpu.regs.rsp = 0x1000;
            l.guest_write::<u32>(0x1004, a).unwrap();
            l.handle_pmwin_call(&mut vcpu, 0, 794)
        };
        let ApiResult::CallChain(mut c) = open() else { panic!("the hook is called") };
        let Some(CallStep::Guest { proc_addr: DC_HOOK, args, .. }) = c.steps.pop_front() else { panic!("{c:?}") };
        let hdc = args[1];
        assert_eq!(args, [MOCK_HAB, hdc, a, 1]);
        assert!(hdc != 0 && l.shared.window_mgr.lock_or_recover().window_dc(a) == Some(hdc));
        c.returned(0, false);
        assert_eq!(l.finish_chain(&c), crate::loader::pm_hook::ChainEnd::Return(hdc), "whatever the hook answers");
        assert!(matches!(open(), ApiResult::Normal(h) if h == hdc), "made once");
        let mut seen = Vec::new();
        let mut r = l.win_destroy_window(0, client);
        while let ApiResult::DestroyWindows { mut chain, hwnd, wnd_proc } = r {
            if wnd_proc == HOOK || wnd_proc == DC_HOOK { seen.push((wnd_proc, chain.call_args(hwnd))); }
            if wnd_proc == DC_HOOK { assert_eq!(l.shared.window_mgr.lock_or_recover().window_dc(a), Some(hdc)); }
            r = match l.advance_destroy(&mut chain) {
                Some((hwnd, wnd_proc)) => ApiResult::DestroyWindows { chain, hwnd, wnd_proc },
                None => ApiResult::Normal(chain.result),
            };
        }
        assert_eq!(seen.iter().filter(|(p, _)| *p == DC_HOOK).count(), 1);
        assert_eq!(seen.last(), Some(&(DC_HOOK, vec![MOCK_HAB, hdc, a, 0])));
        assert!(!l.shared.window_mgr.lock_or_recover().dcs.contains_key(&hdc));
    }

    #[test]
    fn wm_destroy_goes_to_the_window_then_its_children_while_they_exist() {
        let loader = Loader::new_mock();
        let (frame, client, a, b, button) = tree(&loader);
        let start = loader.win_destroy_window(0, frame);
        let (sent, result) = drive(&loader, start, |h| {
            let wm = loader.shared.window_mgr.lock_or_recover();
            for w in [frame, client, a, b, button] {
                assert!(wm.is_window(w), "{w:#x} exists during WM_DESTROY of {h:#x}");
            }
            assert!(!wm.get_window(frame).unwrap().visible, "hidden first");
            assert_eq!(wm.query_window(client, QW_PARENT), frame);
        });
        // The frame itself has Warpine's default handling; the button too.
        assert_eq!(sent, vec![client, a, b]);
        assert_eq!(result, 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        for w in [frame, client, a, b, button] {
            assert!(!wm.is_window(w));
        }
        assert!(wm.destroying.is_empty());
        assert!(!wm.z_order.contains(&frame));
    }

    #[test]
    fn destroying_a_child_unlinks_it_and_unknown_handles_fail() {
        let loader = Loader::new_mock();
        let (_, client, a, b, button) = tree(&loader);
        let (sent, result) = drive(&loader, loader.win_destroy_window(0, a), |_| {});
        assert_eq!((sent, result), (vec![a], 1));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(button) && wm.is_window(b));
        assert_eq!(wm.get_window(client).unwrap().children, vec![b]);
        drop(wm);
        assert!(matches!(loader.win_destroy_window(0, a), ApiResult::Normal(0)), "already destroyed");
        assert!(matches!(loader.win_destroy_window(0, HWND_DESKTOP), ApiResult::Normal(0)));
    }

    #[test]
    fn another_threads_window_cannot_be_destroyed() {
        let loader = Loader::new_mock();
        let (frame, ..) = tree(&loader);
        assert!(matches!(loader.win_destroy_window(5, frame), ApiResult::Normal(0)), "thread without a queue");
        let other = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let q = wm.create_mq(437);
            wm.tid_to_hmq.insert(5, q);
            q
        };
        assert!(matches!(loader.win_destroy_window(5, frame), ApiResult::Normal(0)), "queue {other:#x} is not the frame's");
        assert!(loader.shared.window_mgr.lock_or_recover().is_window(frame));
    }

    #[test]
    fn a_frame_destroys_the_windows_it_and_its_children_own() {
        let loader = Loader::new_mock();
        let (frame, client, a, b, _) = tree(&loader);
        let (owned_frame, owned_client, dialog, dlg_child) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let c = wm.create_window("App".into(), f, hmq);
            wm.frame_to_client.insert(f, c);
            wm.get_window_mut(f).unwrap().owner = frame;
            wm.z_push_top(f);
            // A dialog owned by the client, with a control it owns too.
            let d = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(d).unwrap().owner = client;
            wm.get_window_mut(d).unwrap().pfn_wp = PROC;
            let dc = wm.create_window("App".into(), d, hmq);
            wm.get_window_mut(dc).unwrap().owner = d;
            (f, c, d, dc)
        };
        let (sent, _) = drive(&loader, loader.win_destroy_window(0, frame), |h| {
            if h == dialog {
                assert!(!loader.shared.window_mgr.lock_or_recover().get_window(dialog).unwrap().visible);
            }
        });
        // Owned windows (handle order) right after the frame, then children.
        assert_eq!(sent, vec![owned_client, dialog, dlg_child, client, a, b]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        for w in [owned_frame, owned_client, dialog, dlg_child] {
            assert!(!wm.is_window(w));
        }
        assert!(wm.z_order.is_empty());
    }

    #[test]
    fn owner_cycles_end() {
        let loader = Loader::new_mock();
        let (frame, ..) = tree(&loader);
        let other = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let c = wm.create_window("App".into(), f, hmq);
            wm.frame_to_client.insert(f, c);
            wm.get_window_mut(f).unwrap().owner = frame;
            wm.get_window_mut(frame).unwrap().owner = f;
            f
        };
        let (sent, result) = drive(&loader, loader.win_destroy_window(0, frame), |_| {});
        assert_eq!(result, 1);
        assert_eq!(sent.len(), sent.iter().collect::<HashSet<_>>().len(), "once each");
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(frame) && !wm.is_window(other));
    }

    #[test]
    fn destroying_again_from_wm_destroy_is_ignored_and_nested_ones_send_once() {
        let loader = Loader::new_mock();
        let (frame, client, a, b, button) = tree(&loader);
        // The client destroys itself, the frame, and child `b` at once.
        let (sent, result) = drive(&loader, loader.win_destroy_window(0, frame), |h| {
            if h != client { return; }
            for w in [client, frame] {
                assert!(matches!(loader.win_destroy_window(0, w), ApiResult::Normal(1)), "in progress: TRUE");
            }
            let (nested, r) = drive(&loader, loader.win_destroy_window(0, b), |_| {});
            assert_eq!((nested, r), (vec![b], 1));
            assert!(!loader.shared.window_mgr.lock_or_recover().is_window(b), "removed at once");
        });
        assert_eq!((sent, result), (vec![client, a], 1), "b had it from the nested call");
        assert!(!loader.shared.window_mgr.lock_or_recover().is_window(button));

        // A child's handler destroying an ancestor not yet being destroyed:
        // the nested destruction finishes the rest; each window once.
        let (frame, client, a, b, _) = tree(&loader);
        let (sent, result) = drive(&loader, loader.win_destroy_window(0, client), |h| {
            if h == a {
                let (nested, _) = drive(&loader, loader.win_destroy_window(0, frame), |_| {});
                assert_eq!(nested, vec![b], "client and a had it");
            }
        });
        assert_eq!((sent, result), (vec![client, a], 1));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(frame) && wm.destroying.is_empty());
    }

    /// WinDestroyWindow of the active frame: the next frame in Z-order
    /// becomes active (WM_ACTIVATE TRUE to its client); with none left, no
    /// frame is active, not the destroyed one.
    #[test]
    fn destroying_the_active_frame_activates_the_next() {
        use super::super::constants::WM_ACTIVATE;
        let loader = Loader::new_mock();
        let (frame, _, _, _, _) = tree(&loader);
        let (other, other_client, hmq) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let other = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let other_client = wm.create_window("App".into(), other, hmq);
            wm.frame_to_client.insert(other, other_client);
            wm.get_window_mut(other).unwrap().visible = true;
            wm.z_push_top(other);
            wm.z_push_top(frame);
            (other, other_client, hmq)
        };
        drive(&loader, loader.win_destroy_window(0, frame), |_| {});
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.focused_hwnd(), other, "the next frame is active");
        let q = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_ACTIVATE).map(|m| (m.hwnd, m.mp1, m.mp2)).collect::<Vec<_>>();
        assert!(q.contains(&(other_client, 1, other)), "{q:?}");
        drop(wm);
        drive(&loader, loader.win_destroy_window(0, other), |_| {});
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focused_hwnd(), 0, "none left: no active frame");
    }

    #[test]
    fn the_focus_leaves_a_destroyed_frame_and_its_presentation_spaces_go() {
        let loader = Loader::new_mock();
        let (frame, client, a, _, button) = tree(&loader);
        let (cached, created, hdc) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.set_focus(button);
            let cached = wm.create_ps(client);
            wm.ps_map.get_mut(&cached).unwrap().origin = PsOrigin::Cached;
            let hdc = wm.open_dc(DeviceContext::Window(a));
            let created = wm.create_ps(a);
            wm.ps_map.get_mut(&created).unwrap().hdc = hdc;
            (cached, created, hdc)
        };
        let (_, _) = drive(&loader, loader.win_destroy_window(0, frame), |_| {
            assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), 0,
                "the frame's parent is the desktop: no focus window");
        });
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.ps_map.contains_key(&cached), "WinGetPS space released");
        let ps = wm.ps_map.get(&created).expect("GpiCreatePS space stays");
        assert_eq!((ps.hwnd, ps.hdc), (0, 0), "disassociated");
        assert!(!wm.dcs.contains_key(&hdc));
    }

    #[test]
    fn a_dialog_ended_by_win_dlg_box_gets_wm_destroy() {
        let loader = Loader::new_mock();
        let (_, client, ..) = tree(&loader);
        let (dialog, ok) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            let d = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, hmq);
            let w = wm.get_window_mut(d).unwrap();
            (w.owner, w.pfn_wp) = (client, PROC);
            let ok = wm.create_window("WC_BUTTON".into(), d, hmq);
            wm.begin_modal_dialog(d, true);
            let w = wm.get_window_mut(d).unwrap();
            (w.dialog_dismissed, w.dialog_result) = (true, 7);
            (d, ok)
        };
        let (result, destroy) = loader.shared.window_mgr.lock_or_recover().end_modal_dialog(dialog);
        assert_eq!((result, destroy), (7, true));
        let (sent, result) = drive(&loader, loader.destroy_dialog(dialog, result), |_| {});
        assert_eq!((sent, result), (vec![dialog], 7));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.is_window(dialog) && !wm.is_window(ok));
        drop(wm);
        assert!(matches!(loader.destroy_dialog(dialog, 3), ApiResult::Normal(3)), "gone already");
    }

    #[test]
    fn a_subclassed_frame_gets_wm_destroy() {
        let loader = Loader::new_mock();
        let (frame, client, a, b, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0x5678;
        let (sent, _) = drive(&loader, loader.win_destroy_window(0, frame), |_| {});
        assert_eq!(sent, vec![frame, client, a, b]);
    }

    /// WinDestroyWindow sends WM_DESTROY to the client (the frame and the
    /// entry field have Warpine's default handling), then removes the
    /// windows; WinIsWindow then reports FALSE.
    #[test]
    fn test_win_destroy_window_and_is_window() {
        let loader = Loader::new_mock();
        let (frame, client, _, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, entry]), 1);
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[frame]);
        let ApiResult::DestroyWindows { mut chain, hwnd, wnd_proc } = loader.handle_pmwin_call(&mut vcpu, 0, 728)
            else { panic!("WM_DESTROY goes to the client's procedure") };
        assert_eq!((hwnd, wnd_proc), (client, 0x1234));
        assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, entry]), 1, "still there during WM_DESTROY");
        assert_eq!(loader.advance_destroy(&mut chain), None);
        assert_eq!(chain.result, 1);
        for h in [frame, client, entry] {
            assert_eq!(call_pmwin(&loader, &mut vcpu, 772, &[0, h]), 0);
        }
        assert_eq!(call_pmwin(&loader, &mut vcpu, 728, &[frame]), 0, "already destroyed");
    }
}
