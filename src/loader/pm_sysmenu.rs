// SPDX-License-Identifier: GPL-3.0-or-later

//! The frame's system menu, keyboard move / size, and pop-up menus.
//!
//! `WM_SYSCOMMAND` (PM Reference, frame control processing): `SC_SYSMENU`
//! "sends MM_STARTMENUMODE to the FID_SYSMENU control", `SC_MOVE` /
//! `SC_SIZE` "send WM_TRACKFRAME to the frame window", whose frame control
//! processing tracks the frame with `WinTrackRect`. Warpine has no
//! `FID_SYSMENU` window: the system menu is a pop-up drawn by the renderer
//! (`gui/system_menu.rs`, `gui/popup_menu.rs`) and the keyboard tracking
//! runs on the GUI thread (`gui/frame_track.rs`), so `WinDefWindowProc` /
//! `WinDefDlgProc` hand both to the GUI thread (`GUIMessage::SystemMenu` /
//! `GUIMessage::TrackFrame`). The renderer posts the item chosen in the
//! menu as `WM_SYSCOMMAND(SC_*, MPFROM2SHORT(CMDSRC_MENU, fPointer))`, which
//! the client may handle itself or pass on to `WinDefWindowProc`.
//!
//! `WinPopupMenu` shows the top-level items of a menu window at a point of
//! its parent window and returns at once ("the function returns as soon as
//! the menu is invoked"); a chosen item is posted to the owner as
//! `WM_COMMAND` (`WM_SYSCOMMAND` for `MIS_SYSCOMMAND`, `WM_HELP` for
//! `MIS_HELP`) with `CMDSRC_MENU`.
//!
//! Unverified (no source): `(x, y)` of `WinPopupMenu` as the menu's
//! bottom-left corner; `PU_POSITIONONITEM` centring the item's row on
//! `y`; the menu kept on the desktop with or without `PU_HCONSTRAIN` /
//! `PU_VCONSTRAIN`; no `WM_INITMENU` / `WM_MENUSELECT` / `WM_MENUEND` to
//! the owner (only `WM_INITMENU` for `FID_MENU` is documented to reach the
//! client); a keyboard move or size (`SC_MOVE` / `SC_SIZE`) of a frame
//! with the built-in procedure is tracked on the GUI thread without
//! `WM_TRACKFRAME`; a subclassed frame's is posted `WM_TRACKFRAME`
//! (`TF_SETPOINTERPOS` with `TF_MOVE`, or for a size no edges, which the
//! first arrow or the pointer's motion picks, round seven P4), as its
//! pointer moves and sizes are (ADR-0089 phase 2, round six).

use super::constants::{
    FCF_SYSMENU, HWND_DESKTOP, PU_MOUSEBUTTON1, PU_MOUSEBUTTON1DOWN, PU_MOUSEBUTTON2DOWN, PU_MOUSEBUTTON3DOWN, PU_MOUSEBUTTON2,
    PU_MOUSEBUTTON3, PMERR_INVALID_HWND, PU_POSITIONONITEM, PU_SELECTITEM, SC_MOVE, SC_SIZE,
    SC_SYSMENU, TF_MOVE, TF_SETPOINTERPOS, WS_MAXIMIZED, WS_MINIMIZED, frame_border_width,
};
use super::mutex_ext::MutexExt;
use super::{ApiResult, Loader};
use super::pm_owner::{OwnerCall, OwnerCallKind};
use crate::gui::message::PopupRequest;
use crate::gui::system_menu::can_track;
use crate::gui::GUIMessage;

/// The mouse buttons `PU_MOUSEBUTTON1`–`3` in `fs` let work a pop-up menu,
/// as bits (button 1 is bit 0); button 1 alone when `fs` names none.
pub fn popup_buttons(fs: u32) -> u8 {
    let bits = [(PU_MOUSEBUTTON1, 1), (PU_MOUSEBUTTON2, 2), (PU_MOUSEBUTTON3, 4)].iter()
        .filter(|(flag, _)| fs & flag != 0).fold(0u8, |acc, (_, bit)| acc | bit) | button_down(fs);
    if bits == 0 { 1 } else { bits }
}

/// The button `fs` says is held as the menu opens (`PU_MOUSEBUTTON1DOWN`–
/// `3DOWN`, one field of two bits), as such a bit; 0 for none. Its release
/// chooses, so it works the menu too.
fn button_down(fs: u32) -> u8 {
    match fs & PU_MOUSEBUTTON3DOWN {
        PU_MOUSEBUTTON1DOWN => 1,
        PU_MOUSEBUTTON2DOWN => 2,
        PU_MOUSEBUTTON3DOWN => 4,
        _ => 0,
    }
}

impl Loader {
    /// The part of `WM_SYSCOMMAND` default processing that needs the GUI
    /// thread, for a frame client or dialog `hwnd`: `SC_SYSMENU` opens the
    /// system menu of a frame that has one (`FCF_SYSMENU`), `SC_MOVE` /
    /// `SC_SIZE` start a keyboard move / size when the frame's state and
    /// sizing border allow it. `mp2` is `MPFROM2SHORT(source, fPointer)`.
    /// Returns whether `cmd` was one of them.
    pub(super) fn frame_syscommand(&self, hwnd: u32, cmd: u32, mp2: u32) -> bool {
        if !matches!(cmd, SC_SYSMENU | SC_MOVE | SC_SIZE) { return false; }
        let wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.client_to_frame(hwnd);
        let (Some(w), Some(tx)) = (wm.get_window(frame), wm.gui_tx.as_ref()) else { return true };
        if !wm.is_frame(frame) { return true; }
        let state = w.style & (WS_MINIMIZED | WS_MAXIMIZED);
        let msg = match cmd {
            SC_SYSMENU if w.frame_flags & FCF_SYSMENU != 0 => {
                GUIMessage::SystemMenu { frame, keyboard: mp2 >> 16 == 0 }
            }
            SC_MOVE | SC_SIZE if can_track(w.frame_flags, state, cmd == SC_SIZE) && !w.immovable => {
                // A subclassed frame tracks itself (WM_TRACKFRAME, then
                // WM_QUERYTRACKINFO through its own procedure), with the
                // keys on its thread (round six).
                if wm.asks_chrome_hit_test(frame) {
                    // A size names no edges: the first arrow (or the
                    // pointer's motion) picks them, as the built-in
                    // frame's does (round seven P4).
                    let fs = TF_SETPOINTERPOS | if cmd == SC_SIZE { 0 } else { TF_MOVE };
                    wm.post_track_frame(frame, fs, (w.x, w.y));
                    return true;
                }
                GUIMessage::TrackFrame { frame, size: cmd == SC_SIZE }
            }
            _ => return true,
        };
        let _ = tx.send(msg);
        true
    }

    /// `WinPopupMenu(hwndParent, hwndOwner, hwndMenu, x, y, idItem, fs)`:
    /// show the menu window `hwnd_menu` (`WinLoadMenu` / `WinCreateMenu`)
    /// with `(x, y)` in `parent`'s coordinates. FALSE for a window that is
    /// not a menu or has no items, or without a PM desktop.
    ///
    /// The menu's owner becomes `owner`, which gets `WM_INITMENU(id, menu)`
    /// first (an owner call, when the call returns), so it can change the
    /// items; the menu is shown after that, with the items as they are then
    /// ([`show_pending_popup`](Self::show_pending_popup)).
    pub(super) fn win_popup_menu(&self, vcpu_id: u32, args: [u32; 7]) -> ApiResult {
        let [parent, owner, hwnd_menu, x, y, id_item, fs] = args;
        // Checked and acted on under one guard (ADR-0191 rule 2; code
        // review, round five: the action took the lock again).
        let Some(mut wm) = self.checked_hwnds(vcpu_id, &[(owner, false), (hwnd_menu, false)]) else { return ApiResult::Normal(0) };
        let origin = if parent == HWND_DESKTOP || parent == 0 {
            Some((0, 0))
        } else {
            let frame = wm.find_frame_for_hwnd(parent);
            wm.get_window(frame).filter(|_| wm.is_frame(frame)).map(|f| {
                // A window's position within its frame's surface, which
                // starts inside the frame's left border.
                let (px, py, _, _) = wm.get_abs_rect_in_frame(parent);
                (f.x + frame_border_width(f.frame_flags) + px, f.y + py)
            })
        };
        let Some((ox, oy)) = origin else {
            drop(wm);
            return self.pm_fail(vcpu_id, PMERR_INVALID_HWND);
        };
        let Some((items, default)) = wm.popup_items(hwnd_menu) else { return ApiResult::Normal(0) };
        let item = (fs & (PU_POSITIONONITEM | PU_SELECTITEM) != 0).then_some(id_item & 0xFFFF);
        if wm.gui_tx.is_none() { return ApiResult::Normal(0); }
        let cjk = wm.queue_codepage(owner).map_or(crate::gui::font::CjkRegion::Auto, crate::gui::font::CjkRegion::from_codepage);
        let face = crate::gui::font::FontSpec { cjk, ..wm.popup_menu_face(hwnd_menu) };
        let request = PopupRequest {
            owner, menu: hwnd_menu, items: Vec::new(), face, x: ox.saturating_add(x as i32), y: oy.saturating_add(y as i32),
            position_on_item: fs & PU_POSITIONONITEM != 0, item, default,
            buttons: popup_buttons(fs), button_down: button_down(fs) != 0, drops_down: false,
        };
        let id = wm.get_window(hwnd_menu).map_or(0, |m| m.id) as u16;
        let before = wm.get_window(hwnd_menu).map_or(0, |m| m.owner);
        if let Some(m) = wm.get_window_mut(hwnd_menu) { m.owner = owner; }
        // An owner that is not reached any more gets no menu either. One
        // that waits to be shown is shown as asked for now.
        let drawn = super::pm_menubar::list_owner_calls(&items);
        let mut waits = |kind| {
            let call = OwnerCall { control: hwnd_menu, kind };
            wm.owner_calls.contains(&call) || wm.queue_owner_call(call)
        };
        if !waits(OwnerCallKind::MenuInit { id }) || drawn.into_iter().any(|kind| !waits(kind)) || !waits(OwnerCallKind::ShowPopup) {
            if let Some(m) = wm.get_window_mut(hwnd_menu) { m.owner = before; }
            return ApiResult::Normal(0);
        }
        wm.pending_popups.insert(hwnd_menu, request);
        ApiResult::Normal(1)
    }

    /// Show the pop-up menu `WinPopupMenu` left waiting for menu `menu`,
    /// its items read again (its owner's `WM_INITMENU` may have changed
    /// them).
    /// The items of pop-up menu `menu` as they are now, sent to the GUI,
    /// whose open menu of it takes them (round five P6).
    pub(super) fn refresh_open_popup(&self, menu: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let root = wm.menu_root(menu);
        wm.take_menu_pictures(root);
        let Some((items, default)) = wm.popup_items(menu) else { return };
        if let Some(tx) = wm.gui_tx.as_ref() {
            let _ = tx.send(GUIMessage::PopupItems { menu, items, default });
        }
    }

    pub(super) fn show_pending_popup(&self, menu: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // Items that came at WM_INITMENU are measured and drawn first.
        if wm.pending_popups.contains_key(&menu) && wm.not_measured(menu) {
            let drawn = wm.menu_list(menu).map(|l| super::pm_menubar::list_owner_calls(l)).unwrap_or_default();
            let all = drawn.into_iter().chain([OwnerCallKind::ShowPopup])
                .all(|kind| wm.queue_owner_call(OwnerCall { control: menu, kind }));
            if all { return; }
        }
        let root = wm.menu_root(menu);
        wm.take_menu_pictures(root);
        let Some(mut request) = wm.pending_popups.remove(&menu) else { return };
        if let Some((items, default)) = wm.popup_items(menu) {
            request.items = items;
            request.default = default;
        }
        if let Some(tx) = wm.gui_tx.as_ref() {
            let _ = tx.send(GUIMessage::PopupMenu(request));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_types::MenuItem;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};
    use crate::gui::{create_gui_channel, GUIMessage, GUIReceiver};

    const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
    const ORD_WIN_POPUP_MENU: u32 = 937;
    const STD: u32 = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON;

    fn call(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    /// A frame with `flags` at (100, 50), 300 × 200, and its client, with a
    /// GUI channel: (frame, client, receiver).
    fn frame(loader: &Loader, flags: u32) -> (u32, u32, GUIReceiver) {
        let (tx, rx) = create_gui_channel();
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.gui_tx = Some(tx);
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("App".into(), 0x1234, 0);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let f = wm.get_window_mut(frame).unwrap();
        (f.x, f.y, f.cx, f.cy, f.frame_flags) = (100, 50, 300, 200, flags);
        (frame, client, rx)
    }

    /// Make the owner calls waiting (the owners here have no procedure, so
    /// only the pop-up menu's showing does anything); their kinds in order.
    fn run_owner_calls(loader: &Loader) -> Vec<super::super::pm_owner::OwnerCallKind> {
        let calls = std::mem::take(&mut loader.shared.window_mgr.lock_or_recover().owner_calls);
        for c in &calls { loader.owner_call_setup(c); }
        calls.into_iter().map(|c| c.kind).collect()
    }

    fn messages(rx: &GUIReceiver) -> Vec<String> {
        rx.try_iter().map(|m| match m {
            GUIMessage::SystemMenu { frame, keyboard } => format!("menu {frame} {keyboard}"),
            GUIMessage::TrackFrame { frame, size } => format!("track {frame} {size}"),
            GUIMessage::PopupMenu(r) => format!("popup {} {} {} {:?}", r.owner, r.x, r.y, r.item),
            _ => "other".into(),
        }).collect()
    }

    #[test]
    fn sc_sysmenu_opens_the_frames_system_menu() {
        let loader = Loader::new_mock();
        let (frame, client, rx) = frame(&loader, STD);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SYSMENU, CMDSRC_ACCELERATOR]);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SYSMENU, CMDSRC_OTHER | 1 << 16]);
        assert_eq!(messages(&rx), vec![format!("menu {frame} true"), format!("menu {frame} false")]);
        // A frame without a system menu opens none.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR;
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SYSMENU, 0]);
        assert!(messages(&rx).is_empty());
    }

    #[test]
    fn sc_move_and_sc_size_start_keyboard_tracking_when_allowed() {
        let loader = Loader::new_mock();
        let (frame, client, rx) = frame(&loader, STD);
        // A frame with its built-in procedure: the GUI thread tracks it.
        let pfn = std::mem::take(&mut loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MOVE, CMDSRC_ACCELERATOR]);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SIZE, CMDSRC_MENU]);
        assert_eq!(messages(&rx), vec![format!("track {frame} false"), format!("track {frame} true")]);
        // A subclassed one is posted WM_TRACKFRAME instead (round six).
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = pfn;
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MOVE, CMDSRC_ACCELERATOR]);
        assert!(messages(&rx).is_empty(), "not the GUI thread's");
        let posted: Vec<(u32, u32, u32)> = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
            let msgs: Vec<(u32, u32, u32)> = mq.lock_or_recover().messages.drain(..).map(|m| (m.hwnd, m.msg, m.mp1)).collect();
            msgs
        };
        assert!(posted.contains(&(frame, WM_TRACKFRAME, TF_SETPOINTERPOS | TF_MOVE)), "{posted:?}");
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0;
        // Maximized: neither.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().style |= WS_MAXIMIZED;
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MOVE, 0]);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SIZE, 0]);
        assert!(messages(&rx).is_empty());
        // No sizing border: Move only.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let f = wm.get_window_mut(frame).unwrap();
            f.style &= !WS_MAXIMIZED;
            f.frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
        }
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_SIZE, 0]);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_SYSCOMMAND, SC_MOVE, 0]);
        assert_eq!(messages(&rx), vec![format!("track {frame} false")]);
    }

    #[test]
    fn dialogs_open_their_system_menu_through_win_def_dlg_proc() {
        use super::super::pm_types::WindowManager;
        let loader = Loader::new_mock();
        let (_, _, rx) = frame(&loader, STD);
        let dlg = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(dlg).unwrap().frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER;
            dlg
        };
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_SYSMENU, CMDSRC_ACCELERATOR);
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_SIZE, CMDSRC_ACCELERATOR);
        loader.def_dlg_proc(dlg, WM_SYSCOMMAND, SC_MOVE, CMDSRC_ACCELERATOR);
        assert_eq!(messages(&rx), vec![format!("menu {dlg} true"), format!("track {dlg} false")],
                   "a dialog border is no sizing border");
    }

    #[test]
    fn popup_menu_shows_a_menus_items_at_a_point_of_its_parent() {
        let loader = Loader::new_mock();
        let (frame, client, rx) = frame(&loader, STD);
        let menu = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(menu).unwrap().menu_items = vec![
                MenuItem { id: 7, style: 0, attr: 0, text: "~Open".into(), children: vec![], ..Default::default() },
                MenuItem { id: 8, style: 0, attr: 0, text: "~Save".into(), children: vec![], ..Default::default() },
            ];
            menu
        };
        let border = frame_border_width(STD) as u32;
        use super::super::pm_owner::OwnerCallKind;
        assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[client, client, menu, 10, 20, 8, PU_SELECTITEM | PU_KEYBOARD]), 1);
        assert!(messages(&rx).is_empty(), "shown only after WM_INITMENU");
        assert_eq!(run_owner_calls(&loader), vec![OwnerCallKind::MenuInit { id: 0 }, OwnerCallKind::ShowPopup]);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(menu).unwrap().owner, client, "the owner set");
        assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[HWND_DESKTOP, client, menu, 500, 400, 0, PU_NONE]), 1);
        // What the owner changes in WM_INITMENU shows.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().menu_items[0].attr = MIA_DISABLED;
        run_owner_calls(&loader);
        assert_eq!(messages(&rx), vec![
            format!("popup {client} {} 70 Some(8)", 110 + border),
            format!("popup {client} 500 400 None"),
        ]);
        // Asked for again before it is shown: shown once, where asked last.
        for at in [1, 2] { assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[HWND_DESKTOP, client, menu, at, at, 0, PU_NONE]), 1); }
        run_owner_calls(&loader);
        assert_eq!(messages(&rx), vec![format!("popup {client} 2 2 None")]);
        let _ = frame;
        assert_eq!(loader.shared.window_mgr.lock_or_recover().pending_popups.len(), 0);
        // Not a menu (no items): FALSE.
        assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[client, client, client, 0, 0, 0, 0]), 0);
        assert!(messages(&rx).is_empty());
        // Round five P6: after an open cascade's WM_INITMENU the GUI gets
        // the items as the owner left them.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().menu_items[1].text = "~Save as".into();
        loader.shared.window_mgr.lock_or_recover().queue_owner_call(
            super::super::pm_owner::OwnerCall { control: menu, kind: OwnerCallKind::RefreshPopup });
        assert_eq!(run_owner_calls(&loader), vec![OwnerCallKind::RefreshPopup]);
        let got: Vec<String> = rx.try_iter().filter_map(|m| match m {
            GUIMessage::PopupItems { menu: m, items, .. } if m == menu => Some(items[1].text.clone()),
            _ => None,
        }).collect();
        assert_eq!(got, vec!["~Save as".to_string()]);
    }

    /// A pop-up menu asked for at any position has one (api_abuse).
    #[test]
    fn a_popup_menu_at_any_position_is_shown() {
        let loader = Loader::new_mock();
        let (_, client, rx) = frame(&loader, STD);
        let menu = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(menu).unwrap().menu_items = vec![
                MenuItem { id: 7, style: 0, attr: 0, text: "~Open".into(), children: vec![], ..Default::default() }];
            menu
        };
        for at in [i32::MAX, i32::MIN] {
            assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[client, client, menu, at as u32, at as u32, 7, PU_NONE]), 1);
            run_owner_calls(&loader);
            assert_eq!(messages(&rx).len(), 1);
        }
    }

    /// `PU_MOUSEBUTTON1`–`3` choose the buttons that work a pop-up menu,
    /// button 1 when none is given; `PU_MOUSEBUTTON1DOWN` travels too.
    #[test]
    fn popup_mouse_button_flags() {
        assert_eq!(super::popup_buttons(PU_NONE), 1);
        assert_eq!(super::popup_buttons(PU_MOUSEBUTTON2), 2);
        assert_eq!(super::popup_buttons(PU_MOUSEBUTTON1 | PU_MOUSEBUTTON3), 5);
        assert_eq!(super::popup_buttons(PU_KEYBOARD | PU_SELECTITEM), 1);
        // The one held as the menu opens works it: its release chooses.
        assert_eq!(super::popup_buttons(PU_MOUSEBUTTON2DOWN), 2);
        assert_eq!(super::popup_buttons(PU_MOUSEBUTTON3DOWN | PU_MOUSEBUTTON1), 5);
    }

    /// A conditional cascade menu's pop-up carries its submenus, its
    /// default item (marked) and the default for the renderer to choose.
    #[test]
    fn popup_menu_carries_cascades_and_the_conditional_default() {
        let loader = Loader::new_mock();
        let (_frame, client, rx) = frame(&loader, STD);
        let item = |id, text: &str| MenuItem { id, style: 0, attr: 0, text: text.into(), children: vec![], ..Default::default() };
        let menu = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, hmq);
            let w = wm.get_window_mut(menu).unwrap();
            w.menu_items = vec![MenuItem { style: MIS_SUBMENU, children: vec![item(30, "~Icon"), item(31, "~Tree")], ..item(14, "~View") }];
            w.style |= MS_CONDITIONALCASCADE;
            menu
        };
        loader.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap()
            .control_state.insert(super::super::pm_menuitems::DEFAULT_ITEM_KEY, 31);
        assert_eq!(call(&loader, ORD_WIN_POPUP_MENU, &[HWND_DESKTOP, client, menu, 5, 5, 0, PU_NONE]), 1);
        run_owner_calls(&loader);
        let req = rx.try_iter().find_map(|m| match m { GUIMessage::PopupMenu(r) => Some(r), _ => None }).unwrap();
        assert_eq!(req.default, Some(31));
        let tree = &req.items[0].children[1];
        assert_ne!(tree.attr & MIA_CHECKED, 0, "the default shows its check mark");
        assert_eq!(req.items[0].children[0].attr & MIA_CHECKED, 0);
        // Without MS_CONDITIONALCASCADE there is no default.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().style &= !MS_CONDITIONALCASCADE;
        call(&loader, ORD_WIN_POPUP_MENU, &[HWND_DESKTOP, client, menu, 5, 5, 0, PU_NONE]);
        run_owner_calls(&loader);
        let req = rx.try_iter().find_map(|m| match m { GUIMessage::PopupMenu(r) => Some(r), _ => None }).unwrap();
        assert_eq!((req.default, req.items[0].children[1].attr & MIA_CHECKED), (None, 0));
    }
}
