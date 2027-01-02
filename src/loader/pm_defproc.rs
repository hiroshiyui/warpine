// SPDX-License-Identifier: GPL-3.0-or-later
//! `WinDefWindowProc`: what a window does with a message its procedure
//! leaves to PM.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::ApiResult;

impl super::Loader {
    /// `WinDefWindowProc`: the default handling of a message. It is also the
    /// procedure of a standard frame, which has none of its own until it is
    /// subclassed (`WrpBuiltinWindowProc`, pm_window.rs).
    pub(crate) fn def_window_proc(&self, vcpu_id: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        // A window's text through WM_SETWINDOWPARAMS / WM_QUERYWINDOWPARAMS:
        // none kept for a program's class (ADR-0209).
        if let Some(r) = self.window_params_plain_default(hwnd, msg, mp1) { return ApiResult::Normal(r); }
        // The input method's messages (im32.rs).
        if let Some(r) = self.im_message(hwnd, msg, mp1, mp2) { return ApiResult::Normal(r); }
        // What it answers about itself (pm_asked.rs).
        if let Some(r) = self.asked_message(hwnd, msg, mp1) { return ApiResult::Normal(r); }
        // A DDEINIT from another program nobody takes up (pm_dde.rs).
        self.dde_default(msg, mp2);
        // DM_DROPHELP: the DRAGINFO's string handles deleted and the
        // DRAGINFO freed, 0 (the PM Reference's default processing).
        if msg == super::pm_drag::DM_DROPHELP {
            self.drop_help_default(mp1);
            return ApiResult::Normal(0);
        }
        // WM_PICKUP: TRUE; DM_DROPNOTIFY: 0 (the PM Reference's default
        // processing, ADR-0045 addendum).
        if msg == super::pm_lazydrag::WM_PICKUP { return ApiResult::Normal(1); }
        if msg == super::pm_lazydrag::DM_DROPNOTIFY { return ApiResult::Normal(0); }
        // A window of DrgAcceptDroppedFiles leaving its drops to the
        // default procedure: Warpine takes them (pm_drag.rs).
        if let Some(r) = self.accepted_files_message(vcpu_id, hwnd, msg, mp1) { return r; }
        // A drop, or a rendering, nobody takes up: what it holds goes.
        if msg == super::pm_drag::DM_DROP {
            self.drop_taken(mp1);
            return ApiResult::Normal(0);
        }
        if msg == super::pm_drag::DM_RENDERCOMPLETE { return self.render_complete_default(vcpu_id, mp1); }
        // "The default window procedure sends the message to the owner
        // window if it exists" (WM_CHAR): a key a control does not use
        // reaches its dialog, and what is done with the buttons the window
        // that owns the one under the pointer (ADR-0068, 0249).
        // Tab in a window around embedded dialogs moves between its
        // controls and theirs (ADR-0069); Alt+Up in a notebook's page goes
        // to the notebook.
        if msg == WM_CHAR && (self.tab_around_embedded_dialogs(hwnd, mp1, mp2) || self.page_key_to_notebook(hwnd, mp1, mp2)) {
            return ApiResult::Normal(1);
        }
        if let Some(r) = self.accel_default(vcpu_id, hwnd, msg, mp1) { return r; }
        if msg == super::pm_focus::WM_FOCUSCHANGE { return self.focus_change_default(vcpu_id, hwnd, mp1, mp2); }
        if msg == WM_CHAR || goes_to_the_owner(msg) { return self.send_to_owner(vcpu_id, hwnd, msg, mp1, mp2); }
        // A frame's tracking with the pointer and its limits (ADR-0089
        // phase 2, pm_track.rs).
        if matches!(msg, WM_TRACKFRAME | WM_QUERYTRACKINFO) && self.shared.window_mgr.lock_or_recover().is_frame_window(hwnd) {
            return match msg {
                WM_TRACKFRAME => self.frame_track(vcpu_id, hwnd, mp1),
                _ => ApiResult::Normal(self.frame_query_track_info(hwnd, mp1, mp2)),
            };
        }
        if let Some(r) = self.place_default(vcpu_id, hwnd, msg, mp1) { return r; }
        // Frame formatting messages of frame windows (pm_frame.rs).
        if let Some(r) = self.frame_default_message(hwnd, msg, mp1, mp2) {
            return ApiResult::Normal(r);
        }
        // A window takes no drop unless its procedure says so.
        if msg == super::pm_drag::DM_DRAGOVER {
            return ApiResult::Normal(super::pm_drag::DOR_NEVERDROP);
        }
        match msg {
            // The system menu and keyboard move / size (pm_sysmenu.rs).
            WM_SYSCOMMAND if self.frame_syscommand(hwnd, mp1 & 0xFFFF, mp2) => {}
            // The next window, and help (pm_syscommand.rs).
            WM_SYSCOMMAND if let Some(r) = self.outward_syscommand(vcpu_id, hwnd, mp1 & 0xFFFF, mp2) => return r,
            // F10 / Alt: keyboard menu mode on the menu bar (pm_menubar.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_APPMENU => self.app_menu(hwnd),
            // The window list and its items (pm_switch.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_TASKMANAGER => self.show_window_list(vcpu_id, hwnd),
            WM_SYSCOMMAND if self.window_list_pick(vcpu_id, mp1 & 0xFFFF) => {}
            // A frame sends WM_CLOSE on to its client when it has one
            // (PM Reference, "WM_CLOSE (in Frame Controls)"); otherwise,
            // and for any other window, WM_QUIT is posted.
            WM_CLOSE => {
                let client = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    if wm.is_frame(hwnd) { wm.frame_to_client.get(&hwnd).copied().filter(|&c| c != hwnd && wm.is_window(c)) }
                    else { None }
                };
                if let Some(client) = client {
                    return self.win_send_msg(vcpu_id, client, WM_CLOSE, mp1.into(), mp2.into()); // values, by the message
                }
                self.post_wm_quit(hwnd);
            }
            // Help: the help hooks of a frame (pm_message.rs).
            WM_HELP => return self.help_hook(vcpu_id, hwnd, mp1, mp2),
            // The pointer the control proposed.
            WM_CONTROLPOINTER => return ApiResult::Normal(mp2),
            // "Set rc to TRUE": the menu posts the chosen item's command.
            WM_MENUSELECT => return ApiResult::Normal(1),
            // "The default window procedure sets the pointer shape":
            // the arrow (pm_pointer.rs).
            WM_MOUSEMOVE => {
                self.default_mouse_pointer(hwnd, mp1);
                // Over an open pull-down of the frame's menu bar, the
                // pointer highlights its rows (pm_menubar.rs), as clicks
                // there go to the menu (WM_BUTTON1DOWN below).
                let open_menu = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    let frame = wm.client_to_frame(hwnd);
                    let menu = wm.get_window(hwnd).map(|w| w.menu_hwnd).filter(|&m| m != 0)
                        .or_else(|| wm.get_window(frame).map(|w| w.menu_hwnd)).unwrap_or(0);
                    wm.get_window(menu).filter(|m| m.control_state.get(&super::pm_menubar::OPEN_ITEM_KEY).is_some_and(|&o| o != 0)).map(|_| menu)
                };
                if let Some(menu) = open_menu {
                    self.dispatch_builtin_control(menu, WM_MOUSEMOVE, self.menu_point(menu, mp1), 0);
                }
            }
            // A disabled window takes no pointer input (pm_input.rs).
            super::pm_input::WM_HITTEST => {
                let disabled = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
                    .is_some_and(|w| w.style & WS_DISABLED != 0);
                return ApiResult::Normal(if disabled { super::pm_input::HT_ERROR as u32 } else { 0 });
            }
            // As WinBeginPaint + WinEndPaint would: the window is valid.
            // (Its children keep their own update rectangles.)
            WM_PAINT | super::pm_language::WM_PPAINT => { self.shared.window_mgr.lock_or_recover().begin_paint(hwnd); }
            // Frame controls changed: show the frame's current menu, a
            // standard frame's or a dialog's (one given an FID_MENU child
            // by WinLoadMenu or WinSetParent).
            WM_UPDATEFRAME => {
                let is_frame = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.frame_to_client.contains_key(&hwnd) || wm.is_dialog(hwnd)
                };
                if is_frame && mp1 & FCF_MENU != 0 {
                    self.update_frame_menu(hwnd);
                }
                // The title bar, system menu and min / max controls (pm_frame.rs).
                if is_frame { self.update_frame_title_controls(hwnd, mp1); }
                return ApiResult::Normal(is_frame as u32);
            }
            // The system command Close (system menu, Alt+F4) asks the
            // window to close.
            // ... unless Close is disabled in its system menu (pm_menuitems.rs).
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_CLOSE => {
                if !self.shared.window_mgr.lock_or_recover().close_disabled(hwnd) {
                    self.post_to_window(hwnd, WM_CLOSE, 0, 0);
                }
            }
            // Hide (the hide button): the frame becomes invisible
            // (PM Reference, WM_SYSCOMMAND: "Sets the visibility
            // state of the frame window to off").
            // Alt+F11 hides only a frame whose system menu offers Hide (a
            // hide button), as the menu's item is greyed otherwise.
            WM_SYSCOMMAND if mp1 & 0xFFFF == SC_HIDE => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let frame = wm.client_to_frame(hwnd);
                let keyed = mp2 & 0xFFFF == CMDSRC_ACCELERATOR;
                let offered = wm.get_window(frame).is_some_and(|w| w.frame_flags & FCF_HIDEBUTTON != 0);
                if wm.is_frame(frame) && (!keyed || offered) { wm.hide_frame(frame); }
            }
            // Minimize, maximize, restore: done by frames with
            // minimize / maximize buttons (FID_MINMAX), else nothing.
            WM_SYSCOMMAND => {
                if let Some(op) = super::pm_minmax::syscommand_state(mp1 & 0xFFFF) {
                    let prepared = {
                        let mut wm = self.shared.window_mgr.lock_or_recover();
                        let frame = wm.client_to_frame(hwnd);
                        if wm.has_minmax_buttons(frame) {
                            wm.begin_minmax(frame, op, None, None).map(|t| (frame, t))
                        } else { None }
                    };
                    if let Some((frame, target)) = prepared {
                        return self.send_minmax(frame, op, target, 0);
                    }
                }
            }
            WM_BUTTON1DOWN | WM_BUTTON1DBLCLK => {
                // If this frame has a menu, delegate mouse events to the menu
                // control handler so it can handle menu-bar clicks and dropdown
                // item selection.
                //
                // The input queue (pm_input.rs) delivers a frame's pointer messages to
                // its client (frame_to_client),
                // so WM_BUTTON1DOWN arrives with hwnd = client_hwnd.  We must also
                // check the frame window (via client_to_frame) for menu_hwnd.
                // The menu and its bar's bottom edge in the frame.
                let (menu_hwnd, menu_y1) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    // First try hwnd directly, then its frame ancestor.
                    let mut mh = wm.get_window(hwnd).map(|w| w.menu_hwnd).unwrap_or(0);
                    let mut frame_h = hwnd;
                    if mh == 0 {
                        frame_h = wm.client_to_frame(hwnd);
                        if frame_h != hwnd {
                            mh = wm.get_window(frame_h).map(|w| w.menu_hwnd).unwrap_or(0);
                        }
                    }
                    let cy = wm.get_window(frame_h).map(|w| w.cy).unwrap_or(0);
                    // The frame's own bars, which its fonts size (round eight P1).
                    (mh, cy - wm.frame_title_h(frame_h) - wm.frame_menu_h(frame_h))
                };
                // The second press of a double click acts as a press.
                if menu_hwnd != 0 {
                    let click_y = ((mp1 >> 16) & 0xFFFF) as i32;
                    // Check if click is in the menu bar or open dropdown.
                    // The menu bar lies below the title bar; the dropdown
                    // further below: any click at or above the menu bar's
                    // bottom edge is forwarded.
                    // Only intercept clicks that are at or above menu_y1 (in bar),
                    // or check if there's an open dropdown covering the click area.
                    let open_item = {
                        let wm = self.shared.window_mgr.lock_or_recover();
                        wm.get_window(menu_hwnd)
                            .and_then(|w| w.control_state.get(&super::pm_menubar::OPEN_ITEM_KEY)).copied().unwrap_or(0)
                    };
                    if click_y >= menu_y1 || open_item > 0 {
                        return self.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, self.menu_point(menu_hwnd, mp1), 0);
                    }
                }
                if msg == WM_BUTTON1DBLCLK { return self.send_to_owner(vcpu_id, hwnd, msg, mp1, mp2); }
            }
            _ => {}
        }
        ApiResult::Normal(0)
    }

    /// The frame control's procedure for the standard frame `frame`: what
    /// it does not process goes to its client; `WM_UPDATEFRAME` and
    /// `WM_FORMATFRAME` go there first, and an answer other than 0 says
    /// that the client did it.
    pub(super) fn frame_procedure(&self, tid: u32, frame: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let to_client = super::pm_destroy::frame_passes_on(msg, mp1);
        let asks = matches!(msg, WM_UPDATEFRAME | WM_FORMATFRAME);
        if to_client || asks {
            let (client, pfn) = {
                let wm = self.shared.window_mgr.lock_or_recover();
                let client = wm.frame_to_client.get(&frame).copied().filter(|&c| c != frame && wm.is_window(c)).unwrap_or(0);
                (client, wm.get_window(client).map_or(0, |w| w.pfn_wp))
            };
            // (As they came: a pointer into the area whole.)
            let [whole1, whole2] = [(1, mp1), (2, mp2)].map(|(k, mp)| self.mparam_of(super::we_exec::message_pointer(k, mp)));
            if to_client && client != 0 { return passed_on(|| self.win_send_msg(tid, client, msg, whole1, whole2)); }
            if asks && pfn != 0 {
                let mut step = CallStep::send(pfn, client, msg, whole1 as u32, whole2 as u32);
                if let CallStep::Guest { wide, .. } = &mut step { *wide = Some([whole1, whole2]); }
                return self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::FrameAsked { frame, msg, mp1: whole1, mp2: whole2 }));
            }
        }
        self.def_window_proc(tid, frame, msg, mp1, mp2)
    }

    /// The client of `frame` answered `answer` to [`Self::frame_procedure`].
    pub(super) fn frame_asked_done(&self, tid: u32, frame: u32, msg: u32, (mp1, mp2): (u64, u64), answer: u32) -> ApiResult {
        if answer != 0 { return ApiResult::Normal(answer); }
        self.with_builtin_message(frame, msg, mp1, mp2, |mp1, mp2| self.def_window_proc(tid, frame, msg, mp1, mp2))
            .unwrap_or(ApiResult::Normal(0))
    }

    /// The point `mp1` of a message to a frame's client, relative to its
    /// menu bar `menu`.
    fn menu_point(&self, menu: u32, mp1: u32) -> u32 {
        let (x, y, _, _) = self.shared.window_mgr.lock_or_recover().get_abs_rect_in_frame(menu);
        super::pm_input::pack_point(i32::from(mp1 as i16) - x, i32::from((mp1 >> 16) as i16) - y)
    }

    /// Send `msg`, which window `hwnd` left to the default, to its owner if
    /// it has one; FALSE without.
    pub(super) fn send_to_owner(&self, vcpu_id: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let owner = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map(|w| w.owner).filter(|&o| o != hwnd && wm.is_window(o))
        };
        // (Passed on as they came: a pointer into the area whole.)
        let whole = |k: usize, mp: u32| self.mparam_of(super::we_exec::message_pointer(k, mp));
        match owner {
            Some(owner) if owner != 0 => passed_on(|| self.win_send_msg(vcpu_id, owner, msg, whole(1, mp1), whole(2, mp2))),
            _ => ApiResult::Normal(0),
        }
    }
}

/// How many built-in windows pass one message on to the next, each a call
/// on the host's stack: frames within frames, owners of owners.
const MAX_PASSED_ON: u32 = 32;

/// What `send`, by which a built-in window passes a message on, gives; 0
/// past [`MAX_PASSED_ON`] of them within each other.
fn passed_on(send: impl FnOnce() -> ApiResult) -> ApiResult {
    thread_local!(static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    let depth = DEPTH.get();
    if depth >= MAX_PASSED_ON { return ApiResult::Normal(0); }
    DEPTH.set(depth + 1);
    let r = send();
    DEPTH.set(depth);
    r
}

/// Whether the default for `msg` is to send it to the window's owner: what
/// is done with the buttons and what is asked for with it (`gui/gestures.rs`).
/// Not a move or a press; a double click of button 1 may be the menu bar's
/// and goes there first.
fn goes_to_the_owner(msg: u32) -> bool {
    super::pm_input::is_pointer_message(msg)
        && !matches!(msg, WM_MOUSEMOVE | WM_BUTTON1DOWN | WM_BUTTON2DOWN | WM_BUTTON3DOWN | WM_BUTTON1DBLCLK)
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{ORD_WIN_DEF_WINDOW_PROC, ORD_WIN_SET_WINDOW_POS, call_pmwin,
        call_pmwin_raw, drain_queue, minmax_window, window_with_entry};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    /// Review of round 7b: frames that are each other's clients pass a
    /// message on so often and no further; a call on the host's stack for
    /// each would end the process.
    #[test]
    fn frames_within_frames_pass_a_message_on_so_far() {
        use super::super::constants::*;
        let l = Loader::new_mock();
        let outermost = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frames: Vec<u32> = (0..5000).map(|_| wm.create_window(super::super::pm_frame::FRAME_CLASS.into(), HWND_DESKTOP, hmq)).collect();
            for pair in frames.windows(2) {
                wm.frame_to_client.insert(pair[0], pair[1]);
                wm.get_window_mut(pair[0]).unwrap().owner = pair[1];
            }
            frames[0]
        };
        const ORD_WIN_SEND_MSG: u32 = 920;
        for msg in [WM_USER, WM_BUTTON2CLICK] {
            assert!(matches!(call_pmwin_raw(&l, ORD_WIN_SEND_MSG, &[outermost, msg, 0, 0]), ApiResult::Normal(0)), "{msg:#x}");
        }
    }

    /// WinDefWindowProc turns the system command Close into WM_CLOSE.
    #[test]
    fn test_win_def_window_proc_sc_close_posts_wm_close() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (_, client, _, _) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MINIMIZE, 0]);
        assert!(mq.lock_or_recover().messages.is_empty());
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_CLOSE, CMDSRC_ACCELERATOR]);
        let msgs: Vec<_> = mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg)).collect();
        assert_eq!(msgs, vec![(client, WM_CLOSE)]);
    }

    /// A frame passes WM_CLOSE to its client (PM Reference, "WM_CLOSE (in
    /// Frame Controls)"); a window without one posts WM_QUIT.
    #[test]
    fn test_a_frame_sends_wm_close_to_its_client() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client, _, _) = window_with_entry(&loader);
        let hmq = loader.shared.window_mgr.lock_or_recover().find_hmq_for_hwnd(client).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        mq.lock_or_recover().messages.clear();
        let mut vcpu = MockVcpu::new();
        // The client's procedure is called with it; nothing is posted.
        let r = call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_CLOSE, 0, 0]);
        assert!(matches!(r, ApiResult::Callback { wnd_proc: 0x1234, hwnd, msg: WM_CLOSE, .. } if hwnd == client), "{r:?}");
        assert!(mq.lock_or_recover().messages.is_empty());
        loader.shared.window_mgr.lock_or_recover().frame_to_client.remove(&frame);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_CLOSE, 0, 0]);
        let msgs: Vec<_> = mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg)).collect();
        assert_eq!(msgs, vec![(frame, WM_QUIT)], "no client: WM_QUIT");
    }

    /// WinDefWindowProc carries out SC_MAXIMIZE / SC_MINIMIZE / SC_RESTORE
    /// for a frame with minimize / maximize buttons, asking the client with
    /// WM_MINMAXFRAME first; without the buttons nothing happens.
    #[test]
    fn test_win_def_window_proc_minmax_system_commands() {
        use super::super::constants::*;
        use super::super::pm_minmax::WinRect;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let state = || loader.shared.window_mgr.lock_or_recover().minmax_state(frame);
        let ApiResult::MinMaxFrame { wnd_proc, client: to, frame: f, op, target, ret } =
            call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MAXIMIZE, CMDSRC_MENU])
        else { panic!("WM_MINMAXFRAME expected") };
        assert_eq!((wnd_proc, to, f, op, ret), (0x1234, client, frame, SWP_MAXIMIZE, 0));
        let (dw, dh) = desktop_size();
        assert_eq!(target, WinRect { x: -2, y: -2, cx: dw as i32 + 4, cy: dh as i32 + 4 });
        // Not changed yet: the client may refuse.
        assert_eq!(state(), 0);
        loader.shared.window_mgr.lock_or_recover().finish_minmax(frame, op, target);
        assert_eq!(state(), WS_MAXIMIZED);
        // Already maximized: nothing to do.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MAXIMIZE, 0]),
                         ApiResult::Normal(0)));
        let ApiResult::MinMaxFrame { op, target, .. } =
            call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_RESTORE, 0])
        else { panic!("WM_MINMAXFRAME expected") };
        assert_eq!((op, target), (SWP_RESTORE, WinRect { x: 50, y: 60, cx: 640, cy: 480 }));
        // Without minimize / maximize buttons the commands are ignored.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR;
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MINIMIZE, 0]),
                         ApiResult::Normal(0)));
        // WM_MINMAXFRAME itself: the default answer is FALSE.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_MINMAXFRAME, 0, 0]),
                         ApiResult::Normal(0)));
    }

    /// WinDefWindowProc(WM_SYSCOMMAND(SC_HIDE)) hides the frame; the frame
    /// below it becomes active (WM_ACTIVATE FALSE, then TRUE). WinShowWindow
    /// shows it again without activating it.
    #[test]
    fn test_win_def_window_proc_sc_hide_hides_the_frame() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let (f2, c2) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let f2 = wm.create_window("App".into(), 0, hmq);
            let c2 = wm.create_window("App".into(), f2, hmq);
            wm.frame_to_client.insert(f2, c2);
            wm.z_push_bottom(f2);
            for h in [frame, f2] { wm.get_window_mut(h).unwrap().visible = true; }
            wm.get_window_mut(frame).unwrap().frame_flags |= FCF_HIDEBUTTON;
            (f2, c2)
        };
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_HIDE, CMDSRC_MENU]);
        let wm = || loader.shared.window_mgr.lock_or_recover();
        assert!(!wm().get_window(frame).unwrap().visible);
        assert_eq!(wm().focused_hwnd(), f2);
        assert_eq!(wm().z_order.last(), Some(&f2));
        let mut told = drain_queue(&loader);
        told.retain(|m| m.1 == WM_ACTIVATE);
        assert_eq!(told, vec![(client, WM_ACTIVATE, 0, frame), (c2, WM_ACTIVATE, 1, f2)]);
        // WinShowWindow(TRUE): visible again, f2 stays active.
        call_pmwin(&loader, &mut vcpu, 883, &[frame, 1]);
        assert!(wm().get_window(frame).unwrap().visible);
        assert_eq!(wm().focused_hwnd(), f2);
        // WinShowWindow(FALSE) on the active frame passes activation on too.
        call_pmwin(&loader, &mut vcpu, 883, &[f2, 0]);
        assert_eq!(wm().focused_hwnd(), frame);
        // Hiding a frame that is not active changes no activation.
        drain_queue(&loader);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[f2, 0, 0, 0, 0, 0, SWP_SHOW]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[c2, WM_SYSCOMMAND, SC_HIDE, 0]);
        assert_eq!(wm().focused_hwnd(), frame);
        assert!(drain_queue(&loader).is_empty());
        // Alt+F11 (CMDSRC_ACCELERATOR) hides only a frame with a hide
        // button: f2 has none, frame has one.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[f2, 0, 0, 0, 0, 0, SWP_SHOW]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[c2, WM_SYSCOMMAND, SC_HIDE, CMDSRC_ACCELERATOR]);
        assert!(wm().get_window(f2).unwrap().visible, "no hide button: Alt+F11 does nothing");
        call_pmwin(&loader, &mut vcpu, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_HIDE, CMDSRC_ACCELERATOR]);
        assert!(!wm().get_window(frame).unwrap().visible, "a hide button: Alt+F11 hides");
    }
}
