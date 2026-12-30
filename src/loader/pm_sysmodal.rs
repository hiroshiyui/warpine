// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The system-modal window and the switch for physical input:
//! `WinSetSysModalWindow`, `WinQuerySysModalWindow`, `WinEnablePhysInput`,
//! `WinIsPhysInputEnabled` (ADR-0249, decision 3).
//!
//! All keys and pointer input go to the system-modal window, its children
//! and the windows one of them owns. The others are "made noninteractive",
//! not disabled: no message tells them and `WS_DISABLED` stays as it is.
//! A frame made active meanwhile takes the state over; the end of the
//! window ends it. An `MB_SYSTEMMODAL` message box is one too, but keeps
//! the state while it runs, since its caller waits for it, and gives it
//! back to the window that had it.
//!
//! This program's windows are kept back here (`takes_input`), the other
//! programs' by the desktop server, which gives the holder the session's
//! input while its frame is drawn. The server refuses a package's program,
//! and one whose hold the user ended with Ctrl+Alt+Esc: the state is then
//! the program's own only.
//!
//! Warpine's own choices (unverified): a window that is not shown, or whose
//! frame is minimized, holds nothing until it is; `WinSetFocus` to a window
//! outside it fails, to one inside it works; the active window does not
//! change with the state, as no message may tell of it.

use super::constants::{HWND_DESKTOP, HWND_OBJECT, PMERR_INVALID_HWND, WS_MINIMIZED};
use super::mutex_ext::MutexExt;
use super::pm_types::WindowManager;
use super::ApiResult;

/// How many owners and parents of a window are looked at: a program can
/// make a ring of owners.
const MAX_ABOVE: usize = 128;

/// Who holds the system-modal state.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Holder {
    /// The window; 0: nobody.
    hwnd: u32,
    /// An `MB_SYSTEMMODAL` message box, which no activation takes it from.
    is_box: bool,
}

/// The system-modal state of a program's windows.
#[derive(Debug, Default)]
pub struct SystemModal {
    now: Holder,
    /// Who had it when each message box showing now took it.
    before: Vec<Holder>,
    /// The session's system-modal window as the desktop server told it,
    /// this program's or another's; 0: none.
    pub session: u32,
    /// The user ended this program's hold on the session: it asks for none
    /// again, also of a new desktop server.
    pub let_go: bool,
}

impl WindowManager {
    /// The system-modal window: this program's, else another's. (The
    /// server's word of this program's own may be of before its end.)
    pub fn system_modal_window(&self) -> u32 {
        let (own, session) = (self.system_modal.now.hwnd, self.system_modal.session);
        if own != 0 || !self.is_foreign(session) { own } else { session }
    }

    /// This program's system-modal window with its frame, for the desktop
    /// server; zeros for none, and once the user ended its hold.
    pub fn system_modal_held(&self) -> (u32, u32) {
        let hwnd = if self.system_modal.let_go { 0 } else { self.system_modal.now.hwnd };
        (if hwnd == 0 { 0 } else { self.find_frame_for_hwnd(hwnd) }, hwnd)
    }

    /// This program's system-modal window while it keeps input from the
    /// others: it and its frame are shown.
    fn modal_in_force(&self) -> Option<u32> {
        let hwnd = Some(self.system_modal.now.hwnd).filter(|&h| h != 0)?;
        let frame = self.find_frame_for_hwnd(hwnd);
        let shown = |h: u32| self.get_window(h).is_some_and(|w| w.visible);
        let w = self.get_window(frame).filter(|w| w.visible && w.style & WS_MINIMIZED == 0)?;
        (hwnd == frame || shown(hwnd) || self.frame_to_client.get(&frame) == Some(&hwnd) && w.visible).then_some(hwnd)
    }

    /// Whether the user's input may go to `hwnd`: no system-modal window
    /// keeps it, or `hwnd` is that window or belongs to it as a child or an
    /// owned window, over any number of steps.
    pub fn takes_input(&self, hwnd: u32) -> bool {
        let Some(modal) = self.modal_in_force() else { return true };
        let mut above = vec![hwnd];
        for _ in 0..MAX_ABOVE {
            let Some(h) = above.pop() else { return false };
            if h == modal { return true; }
            if let Some(w) = self.get_window(h) {
                above.extend([w.owner, w.parent].into_iter().filter(|&up| up > HWND_OBJECT));
            }
        }
        false
    }

    /// The system-modal window, when it lies outside `frame` and `frame`
    /// does not belong to it: that frame takes no input at all.
    fn modal_against(&self, frame: u32) -> Option<u32> {
        self.modal_in_force().filter(|&m| self.find_frame_for_hwnd(m) != frame && !self.takes_input(frame))
    }

    /// Whether `frame` takes none of the user's input: disabled (the owner
    /// of a modal dialog), or kept back by the system-modal window.
    pub fn frame_inert(&self, frame: u32) -> bool {
        self.frame_disabled(frame) || self.modal_against(frame).is_some()
    }

    /// Whether the system-modal window keeps `frame` from input.
    pub(super) fn kept_from_input(&self, frame: u32) -> bool { self.modal_against(frame).is_some() }

    /// Whether message box `dialog` is the system-modal window, or will be
    /// again after another.
    pub(super) fn system_modal_box(&self, dialog: u32) -> bool {
        let state = &self.system_modal;
        std::iter::once(&state.now).chain(&state.before).any(|h| h.is_box && h.hwnd == dialog)
    }

    /// `frame` is to become active: whether it may. One the system-modal
    /// window keeps back becomes the system-modal window itself, unless a
    /// message box holds the state.
    pub(super) fn admit_active(&mut self, frame: u32) -> bool {
        if frame == 0 || self.modal_against(frame).is_none() { return true; }
        if self.system_modal.now.is_box { return false; }
        self.set_system_modal(frame);
        true
    }

    /// `WinSetSysModalWindow` on `hwnd`; 0 ends the state.
    pub fn set_system_modal(&mut self, hwnd: u32) {
        self.system_modal.before.clear();
        self.hold_system_modal(Holder { hwnd, is_box: false });
    }

    /// The `MB_SYSTEMMODAL` message box `dialog` comes up.
    pub fn begin_system_modal_box(&mut self, dialog: u32) {
        self.system_modal.before.push(self.system_modal.now);
        self.hold_system_modal(Holder { hwnd: dialog, is_box: true });
    }

    /// Window `hwnd` is gone, or the message box it is has ended: with it
    /// the state it held, which goes back to who had it before the box.
    pub fn system_modal_leaves(&mut self, hwnd: u32) {
        self.system_modal.before.retain(|b| b.hwnd != hwnd);
        if hwnd != 0 && self.system_modal.now.hwnd == hwnd {
            let next = self.system_modal.before.pop().unwrap_or_default();
            self.hold_system_modal(next);
        }
    }

    /// Run `change` with the state set aside if `dialog` is the frame that
    /// holds it: its owner becomes active as it closes, which takes nothing
    /// over.
    pub(super) fn without_modal_of<R>(&mut self, dialog: u32, change: impl FnOnce(&mut Self) -> R) -> R {
        let held = self.system_modal.now;
        let set_aside = held.hwnd != 0 && self.find_frame_for_hwnd(held.hwnd) == dialog;
        if set_aside { self.system_modal.now = Holder::default(); }
        let result = change(self);
        if set_aside && self.system_modal.now == Holder::default() { self.system_modal.now = held; }
        result
    }

    fn hold_system_modal(&mut self, holder: Holder) {
        if self.system_modal.now == holder { return; }
        self.system_modal.now = holder;
        let (frame, window) = self.system_modal_held();
        if let Some(tx) = &self.gui_tx {
            let _ = tx.send(crate::gui::GUIMessage::SystemModal { frame, window });
        }
    }
}

impl super::Loader {
    /// WinSetSysModalWindow(HWND hwndDesktop, HWND hwnd) -> BOOL
    pub(super) fn win_set_sys_modal_window(&self, tid: u32, desktop: u32, hwnd: u32) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, true) else { return ApiResult::Normal(0) };
        // Another program's window is its own program's to say.
        if matches!(hwnd, HWND_DESKTOP | HWND_OBJECT) || (hwnd != 0 && wm.get_window(hwnd).is_none()) {
            drop(wm);
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        }
        wm.set_system_modal(hwnd);
        ApiResult::Normal(1)
    }

    /// WinQuerySysModalWindow(HWND hwndDesktop) -> HWND
    pub(super) fn win_query_sys_modal_window(&self, tid: u32, desktop: u32) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        ApiResult::Normal(self.shared.window_mgr.lock_or_recover().system_modal_window())
    }

    /// WinEnablePhysInput(HWND hwndDesktop, BOOL fEnable) -> BOOL: the state
    /// before. For this program's windows only, as a program that ended
    /// without enabling it again would leave the desktop dead.
    pub(super) fn win_enable_phys_input(&self, tid: u32, desktop: u32, enable: bool) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        ApiResult::Normal(u32::from(!std::mem::replace(&mut wm.key_state.phys_input_off, !enable)))
    }

    /// WinIsPhysInputEnabled(HWND hwndDesktop) -> BOOL
    pub(super) fn win_is_phys_input_enabled(&self, tid: u32, desktop: u32) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        ApiResult::Normal(u32::from(!self.shared.window_mgr.lock_or_recover().key_state.phys_input_off))
    }
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::pm_input::InputEvent;
    use super::*;

    /// Two standard frames with clients on the left and right half of the
    /// desktop, the first active.
    fn two_frames(wm: &mut WindowManager) -> [(u32, u32); 2] {
        let hmq = wm.create_mq(850);
        wm.tid_to_hmq.insert(1, hmq);
        let frames = [0, 300].map(|x| {
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.visible, w.cx, w.cy) = (true, 200, 200);
            }
            wm.get_window_mut(frame).unwrap().x = x;
            wm.z_push_top(frame);
            (frame, client)
        });
        wm.start_active(frames[0].0);
        frames
    }

    fn child(wm: &mut WindowManager, parent: u32, owner: u32) -> u32 {
        let h = wm.create_window("WC_BUTTON".into(), parent, 0);
        let w = wm.get_window_mut(h).unwrap();
        (w.visible, w.owner, w.cx, w.cy) = (true, owner, 50, 50);
        h
    }

    #[test]
    fn input_goes_to_the_modal_window_and_what_belongs_to_it() {
        let mut wm = WindowManager::new();
        let [(a, _), (b, b_client)] = two_frames(&mut wm);
        let hit = |wm: &WindowManager, x: i32| wm.pointer_target(WM_BUTTON1DOWN, x, 100).map(|t| t.frame);
        assert_eq!((hit(&wm, 100), hit(&wm, 400)), (Some(a), Some(b)));
        wm.set_system_modal(b);
        assert_eq!((hit(&wm, 100), hit(&wm, 400)), (None, Some(b)));
        assert_eq!(wm.key_target(), b, "though the other frame is active");
        assert!(wm.frame_inert(a) && !wm.frame_disabled(a), "not disabled");
        assert!(wm.takes_input(b_client));
        // What a window of it owns belongs to it, and that one's children.
        let popup = wm.create_window("App".into(), HWND_DESKTOP, 0);
        wm.get_window_mut(popup).unwrap().owner = b_client;
        let button = child(&mut wm, popup, popup);
        assert!(wm.takes_input(button) && !wm.takes_input(a));
        // A ring of owners ends.
        let (r1, r2) = (child(&mut wm, a, 0), child(&mut wm, a, 0));
        wm.get_window_mut(r1).unwrap().owner = r2;
        wm.get_window_mut(r2).unwrap().owner = r1;
        assert!(!wm.takes_input(r1));
        // Hidden, it holds nothing.
        wm.get_window_mut(b).unwrap().visible = false;
        assert_eq!((hit(&wm, 100), wm.key_target()), (Some(a), a));
        assert_eq!(wm.system_modal_window(), b, "but it is the system-modal window");
    }

    #[test]
    fn a_modal_child_leaves_its_frame_out() {
        let mut wm = WindowManager::new();
        let [(a, client), _] = two_frames(&mut wm);
        let inside = child(&mut wm, client, client);
        wm.set_system_modal(inside);
        assert!(!wm.takes_input(client) && !wm.takes_input(a));
        assert!(!wm.frame_inert(a), "its frame is looked at for it");
        assert_eq!(wm.pointer_target(WM_BUTTON1DOWN, 20, 20).map(|t| t.hwnd), Some(inside));
        assert_eq!(wm.pointer_target(WM_BUTTON1DOWN, 150, 150), None, "beside it");
    }

    #[test]
    fn a_window_made_active_takes_over_and_the_end_of_the_window_ends_it() {
        let mut wm = WindowManager::new();
        let [(a, _), (b, _)] = two_frames(&mut wm);
        wm.set_system_modal(a);
        assert!(wm.set_active_window(b));
        assert_eq!((wm.system_modal_window(), wm.focused_hwnd()), (b, b));
        wm.destroy_window(b);
        assert_eq!((wm.system_modal_window(), wm.focused_hwnd()), (0, a), "and nothing was taken over by the next one");
        wm.set_system_modal(a);
        wm.set_system_modal(0);
        assert!(wm.takes_input(a));
    }

    /// A message box is waited for: nothing takes the state from it, and
    /// who had it before has it again.
    #[test]
    fn a_message_box_keeps_the_state_and_gives_it_back() {
        let mut wm = WindowManager::new();
        let [(a, _), (b, _)] = two_frames(&mut wm);
        wm.set_system_modal(a);
        wm.begin_system_modal_box(b);
        assert!(!wm.set_active_window(a));
        assert_eq!((wm.system_modal_window(), wm.focused_hwnd()), (b, a));
        wm.system_modal_leaves(b);
        assert_eq!(wm.system_modal_window(), a);
        // Gone meanwhile: nobody has it.
        wm.begin_system_modal_box(b);
        wm.system_modal_leaves(a);
        wm.system_modal_leaves(b);
        assert_eq!(wm.system_modal_window(), 0);
    }

    #[test]
    fn a_capture_outside_the_modal_window_counts_for_nothing() {
        let mut wm = WindowManager::new();
        let [(a, _), (b, _)] = two_frames(&mut wm);
        wm.set_capture(a);
        wm.set_system_modal(b);
        assert_eq!(wm.pointer_target(WM_MOUSEMOVE, 400, 100).map(|t| t.frame), Some(b));
        assert_eq!(wm.pointer_target(WM_MOUSEMOVE, 100, 100), None);
    }

    #[test]
    fn the_desktop_is_told_and_the_calls_answer() {
        let l = super::super::Loader::new_mock();
        let (tx, rx) = crate::gui::create_gui_channel();
        let [(a, client), _] = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            two_frames(&mut wm)
        };
        let told = || rx.try_iter().filter_map(|m| match m {
            crate::gui::GUIMessage::SystemModal { frame, window } => Some((frame, window)),
            _ => None,
        }).collect::<Vec<_>>();
        let value = |r: ApiResult| match r { ApiResult::Normal(v) => v, _ => panic!("a value") };
        assert_eq!(value(l.win_set_sys_modal_window(1, HWND_DESKTOP, client)), 1);
        assert_eq!(value(l.win_query_sys_modal_window(1, HWND_DESKTOP)), client);
        assert_eq!(told(), [(a, client)]);
        for bad in [HWND_DESKTOP, HWND_OBJECT, 0xBAD] {
            assert_eq!(value(l.win_set_sys_modal_window(1, HWND_DESKTOP, bad)), 0);
            assert_eq!(l.shared.pm_errors.take(1) & 0xFFFF, PMERR_INVALID_HWND);
        }
        assert_eq!(value(l.win_set_sys_modal_window(1, HWND_DESKTOP, 0)), 1);
        assert_eq!(told(), [(0, 0)]);
        // Once the user ended the hold the server is not asked again.
        l.shared.window_mgr.lock_or_recover().system_modal.let_go = true;
        assert_eq!(value(l.win_set_sys_modal_window(1, HWND_DESKTOP, client)), 1);
        assert_eq!(value(l.win_query_sys_modal_window(1, HWND_DESKTOP)), client);
        assert!(told().iter().all(|&t| t == (0, 0)));
        l.win_set_sys_modal_window(1, HWND_DESKTOP, 0);
        // The session's, another program's.
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.handle_slot = Some(0);
            wm.system_modal.session = 0x20_1000;
        }
        assert_eq!(value(l.win_query_sys_modal_window(1, HWND_DESKTOP)), 0x20_1000);
        // The server's word of this program's own, which has ended.
        l.shared.window_mgr.lock_or_recover().system_modal.session = 0x10_1000;
        assert_eq!(value(l.win_query_sys_modal_window(1, HWND_DESKTOP)), 0);
    }

    #[test]
    fn physical_input_is_not_queued_while_it_is_off() {
        let l = super::super::Loader::new_mock();
        let value = |r: ApiResult| match r { ApiResult::Normal(v) => v, _ => panic!("a value") };
        two_frames(&mut l.shared.window_mgr.lock_or_recover());
        let press = InputEvent::Pointer { msg: WM_BUTTON1DOWN, x: 50, y: 50, mp2: 0 };
        assert_eq!(value(l.win_enable_phys_input(1, HWND_DESKTOP, false)), 1, "it was on");
        assert_eq!(value(l.win_is_phys_input_enabled(1, HWND_DESKTOP)), 0);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.post_input(press.clone());
            assert_eq!(wm.pending_input(), 0);
            wm.post_played_input(press);
            assert_eq!(wm.pending_input(), 1, "what a hook plays is not physical");
        }
        assert_eq!(value(l.win_enable_phys_input(1, HWND_DESKTOP, true)), 0);
        assert_eq!(value(l.win_is_phys_input_enabled(1, HWND_DESKTOP)), 1);
    }
}
