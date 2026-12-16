// SPDX-License-Identifier: GPL-3.0-or-later

//! Window tree and window-word calls that were missing from PMWIN:
//! `WinIsWindowVisible`, `WinQueryWindowTextLength`, `WinSetParent`,
//! `WinSetOwner`, `WinQueryWindowPtr` and `WinSetWindowPtr`.
//!
//! Behaviour follows the PM Reference pages of each call:
//! - `WinIsWindowVisible`: TRUE when the window "and all its parents have
//!   the WS_VISIBLE style bit set on" — the style bits only, not whether the
//!   window is obscured.
//! - `WinQueryWindowTextLength`: the text length "excluding any null
//!   termination character", in the bytes `WinQueryWindowText` would write
//!   (the window queue's codepage).
//! - `WinSetParent`: the new parent "cannot be a descendant of hwnd";
//!   `HWND_DESKTOP` makes a main window, `HWND_OBJECT` an object window.
//! - `WinSetOwner`: NULLHANDLE disowns the window.
//! - `WinQueryWindowPtr` / `WinSetWindowPtr`: the application's window words
//!   ("zero through cbWindowData - 4") or `QWP_PFNWP`, the window procedure.
//!
//! Built-in classes (`WC_*`, frames, dialogs, menus) run in the host. Their
//! window procedure as the guest sees it is `WrpBuiltinWindowProc`
//! (`WARPINE.5`, [`super::Loader::builtin_window_proc`]): `WinSubclassWindow`,
//! `WinQueryWindowPtr(QWP_PFNWP)` and `WinQueryClassInfo` hand it out, a
//! subclass procedure calls it to pass a message on, and setting it back
//! restores the plain built-in window. A subclassed control Warpine
//! repaints is sent `WM_PAINT` through its queue (`repaint_control`, round
//! eight P3); other messages Warpine gives a control directly
//! (`WinDefDlgProc` pressing a button) do not pass through a subclass
//! procedure.
//!
//! Unverified (no source): an `HWND_OBJECT` ancestor makes a window not
//! visible (object windows are never shown); `WinSetParent` with a
//! descendant fails with `PMERR_INVALID_HWND`; `WinSetWindowPtr(QWP_PFNWP)`
//! replaces the window procedure as `WinSubclassWindow` does; the window
//! position stays relative to the new parent (the reference does not say).

use super::constants::{
    HWND_DESKTOP, HWND_OBJECT, PMERR_INVALID_HWND, PMERR_PARAMETER_OUT_OF_RANGE, QWP_PFNWP,
    WM_ACTIVATE, WRP_BUILTIN_WINDOW_PROC, WS_DISABLED, WS_MINIMIZED,
};
use super::mutex_ext::MutexExt;
use super::pm_types::WindowManager;
use super::ApiResult;

/// Whether `hwnd` stands for the desktop as a parent: `HWND_DESKTOP`, or 0
/// for windows created before a parent was recorded.
fn is_desktop(hwnd: u32) -> bool {
    hwnd == 0 || hwnd == HWND_DESKTOP
}

impl WindowManager {
    /// `WinIsWindowVisible`: `hwnd` and every parent up to the desktop have
    /// `WS_VISIBLE` (`OS2Window::visible`). The desktop itself is visible;
    /// an unknown window or one under `HWND_OBJECT` is not.
    pub fn is_window_visible(&self, hwnd: u32) -> bool {
        let mut h = hwnd;
        // A tree is never deeper than the number of windows.
        for _ in 0..=self.windows().count() {
            if is_desktop(h) { return true; }
            match self.get_window(h) {
                Some(w) if w.visible => h = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// `WinIsWindowShowing`: visible, not minimized, and some of it inside
    /// each of its parents (windows covering it are not considered,
    /// unverified).
    pub fn is_window_showing(&self, hwnd: u32) -> bool {
        if !self.is_window_visible(hwnd) { return false; }
        let Some(w) = self.get_window(hwnd) else { return false };
        if w.style & WS_MINIMIZED != 0 || w.cx <= 0 || w.cy <= 0 { return false; }
        // The window's rectangle in its parent's coordinates, cut by each
        // parent in turn.
        let (mut x0, mut y0, mut x1, mut y1) = (w.x, w.y, w.x + w.cx, w.y + w.cy);
        let mut parent = w.parent;
        for _ in 0..=self.windows().count() {
            if is_desktop(parent) { return x0 < x1 && y0 < y1; }
            let Some(p) = self.get_window(parent) else { return false };
            if p.style & WS_MINIMIZED != 0 { return false; }
            (x0, y0, x1, y1) = (x0.max(0) + p.x, y0.max(0) + p.y, x1.min(p.cx) + p.x, y1.min(p.cy) + p.y);
            if x0 >= x1 || y0 >= y1 { return false; }
            parent = p.parent;
        }
        false
    }

    /// `WinSetParent`: move `hwnd` under `new_parent` (`HWND_DESKTOP`,
    /// `HWND_OBJECT` or a window), on top of its new siblings. A main
    /// window that is a frame or dialog enters the Z-order (raised if
    /// visible); one that stops being a main window leaves it. Returns
    /// `false` when `new_parent` is `hwnd` or one of its descendants, or
    /// either is unknown.
    pub fn set_parent(&mut self, hwnd: u32, new_parent: u32) -> bool {
        let Some(old_parent) = self.get_window(hwnd).map(|w| w.parent) else { return false };
        let to_window = !is_desktop(new_parent) && new_parent != HWND_OBJECT;
        if to_window && (!self.is_window(new_parent) || self.is_same_or_descendant(new_parent, hwnd)) {
            return false;
        }
        if let Some(p) = self.get_window_mut(old_parent) {
            p.children.retain(|&c| c != hwnd);
        }
        if let Some(p) = self.get_window_mut(new_parent) {
            // The end of `children` is the top of the siblings (QW_TOP).
            p.children.push(hwnd);
        }
        let visible = {
            let Some(w) = self.get_window_mut(hwnd) else { return false };
            w.parent = new_parent;
            w.visible
        };
        let main_frame = self.is_frame(hwnd) || self.is_dialog(hwnd);
        if main_frame && is_desktop(new_parent) {
            if visible { self.z_push_top(hwnd); }
        } else if self.z_order.contains(&hwnd) {
            self.z_remove(hwnd);
        }
        self.mark_all_dirty();
        true
    }
}

impl WindowManager {
    /// `WinShowWindow(hwnd, show)` on a valid window.
    pub fn show_window(&mut self, hwnd: u32, show: bool) {
        let was = self.get_window(hwnd).is_some_and(|w| w.visible);
        if let Some(win) = self.get_window_mut(hwnd) {
            win.visible = show;
        }
        // A window shown again needs painting, with its children.
        if show && !was {
            self.invalidate(hwnd, None, true);
        }
        self.mark_dirty(hwnd); // VDR-B4
        self.frame_visibility_changed(hwnd);
    }

    /// `WinSetActiveWindow(HWND_DESKTOP, hwnd)` on a valid window: its frame
    /// (a client's, else the window itself: a standard frame or a dialog on
    /// the desktop) becomes the active window and goes on top; false when
    /// it is no frame. `WM_ACTIVATE` goes to each frame's client, as for a
    /// click and for minimizing (`frame_msg_target`): FALSE to the old
    /// frame first, then TRUE to the new one.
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
        let prev = self.focused_hwnd;
        self.claim_activation(frame);
        self.z_push_top(frame);
        if prev != frame {
            if prev != 0 {
                self.post_msg(self.frame_msg_target(prev), WM_ACTIVATE, 0, frame);
            }
            self.post_msg(self.frame_msg_target(frame), WM_ACTIVATE, 1, prev);
        }
        if style & WS_MINIMIZED != 0 { self.set_focus(frame); }
        true
    }
}

impl super::Loader {
    /// WinIsWindowVisible(HWND hwnd) -> BOOL
    pub(super) fn win_is_window_visible(&self, tid: u32, hwnd: u32) -> ApiResult {
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        ApiResult::Normal(wm.is_window_visible(hwnd) as u32)
    }

    /// WinQueryWindowTextLength(HWND hwnd) -> LONG: the bytes of the window
    /// text in its queue's codepage, without the terminating null.
    pub(super) fn win_query_window_text_length(&self, tid: u32, hwnd: u32) -> ApiResult {
        let process_cp = self.process_codepage();
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        let cp = wm.queue_codepage(hwnd).unwrap_or(process_cp);
        let text = wm.get_window(wm.text_window(hwnd)).map(|w| w.text.clone()).unwrap_or_default();
        drop(wm);
        ApiResult::Normal(super::codepage::cp_encode(&text, cp).len() as u32)
    }

    /// WinSetParent(HWND hwnd, HWND hwndNewParent, BOOL fRedraw) -> BOOL.
    /// Warpine always redraws (the frames are composited), so `fRedraw`
    /// only matters to PM's device updates.
    pub(super) fn win_set_parent(&self, tid: u32, hwnd: u32, new_parent: u32) -> ApiResult {
        let Some(mut wm) = self.checked_hwnds(tid, &[(hwnd, false), (new_parent, false)]) else { return ApiResult::Normal(0) };
        let moved = wm.set_parent(hwnd, new_parent);
        drop(wm);
        if !moved {
            // A descendant (or the window itself) as the new parent.
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        }
        ApiResult::Normal(1)
    }

    /// WinSetOwner(HWND hwnd, HWND hwndNewOwner) -> BOOL; NULLHANDLE
    /// disowns the window.
    pub(super) fn win_set_owner(&self, tid: u32, hwnd: u32, new_owner: u32) -> ApiResult {
        let Some(mut wm) = self.checked_hwnds(tid, &[(hwnd, false), (new_owner, true)]) else { return ApiResult::Normal(0) };
        if let Some(w) = wm.get_window_mut(hwnd) {
            w.owner = new_owner;
        }
        ApiResult::Normal(1)
    }

    /// The guest address of the built-in classes' window procedure
    /// (`WrpBuiltinWindowProc`, `WARPINE.5`).
    pub(crate) fn builtin_window_proc(&self) -> u32 {
        self.resolve_import("WARPINE", WRP_BUILTIN_WINDOW_PROC) as u32
    }

    /// Give `hwnd` window procedure `pfn`: `WinSubclassWindow`,
    /// `WinSetWindowPtr(QWP_PFNWP)`. Returns the previous procedure (the
    /// built-in one for a built-in window not subclassed yet); setting the
    /// built-in procedure makes the window plain built-in again. `None` for
    /// a window that is gone.
    pub(crate) fn set_window_proc(&self, hwnd: u32, pfn: u32) -> Option<u32> {
        let builtin = self.builtin_window_proc();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.is_frame(hwnd);
        let w = wm.get_window_mut(hwnd)?;
        let is_builtin = WindowManager::is_builtin_class(&w.class_name) || frame;
        let old = if w.pfn_wp == 0 && is_builtin { builtin } else { w.pfn_wp };
        w.pfn_wp = if pfn == builtin && is_builtin { 0 } else { pfn };
        Some(old)
    }

    /// `WrpBuiltinWindowProc(hwnd, msg, mp1, mp2)` (`WARPINE.5`): the
    /// host's procedure of built-in window `hwnd`, as `WinDispatchMsg`
    /// runs it for a window that is not subclassed.
    pub(crate) fn wrp_builtin_window_proc(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        if msg == super::constants::WM_PAINT && self.paint_builtin_control(hwnd) {
            // Painted: nothing left to paint (a subclass passing WM_PAINT
            // on would otherwise be sent it again and again).
            self.shared.window_mgr.lock_or_recover().validate(hwnd, None, false);
            return ApiResult::Normal(0);
        }
        self.dispatch_builtin_control(hwnd, msg, mp1, mp2)
    }

    /// Whether `index` is valid for `WinQueryWindowPtr` / `WinSetWindowPtr`
    /// on `hwnd`: `QWP_PFNWP`, or a pointer inside the application's window
    /// words (the other reserved negative indices are not pointers).
    fn pm_check_window_ptr(&self, tid: u32, hwnd: u32, index: i32) -> bool {
        // check only: a check for WinQuery/SetWindowPtr, which look the
        // window up again under their lock and do nothing for one gone.
        if index == QWP_PFNWP { return self.pm_check_hwnd(tid, hwnd, false); }
        if index < 0 {
            // check only: nothing follows but the error.
            if !self.pm_check_hwnd(tid, hwnd, false) { return false; }
            self.pm_error(tid, PMERR_PARAMETER_OUT_OF_RANGE);
            return false;
        }
        self.pm_check_window_word(tid, hwnd, index, 4)
    }

    /// WinQueryWindowPtr(HWND hwnd, LONG index) -> PVOID; NULL on error.
    /// The application's words are shared with `WinQueryWindowULong`.
    pub(super) fn win_query_window_ptr(&self, tid: u32, hwnd: u32, index: i32) -> ApiResult {
        if !self.pm_check_window_ptr(tid, hwnd, index) { return ApiResult::Normal(0); }
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(hwnd) else { return ApiResult::Normal(0) };
        let builtin = WindowManager::is_builtin_class(&w.class_name) || wm.is_frame(hwnd);
        ApiResult::Normal(if index == QWP_PFNWP {
            if w.pfn_wp == 0 && builtin { self.builtin_window_proc() } else { w.pfn_wp }
        } else {
            w.window_ulong.get(&index).copied().unwrap_or(0)
        })
    }

    /// WinSetWindowPtr(HWND hwnd, LONG index, PVOID p) -> BOOL.
    /// `QWP_PFNWP` replaces the window procedure.
    pub(super) fn win_set_window_ptr(&self, tid: u32, hwnd: u32, index: i32, p: u32) -> ApiResult {
        if !self.pm_check_window_ptr(tid, hwnd, index) { return ApiResult::Normal(0); }
        if index == QWP_PFNWP {
            return ApiResult::Normal(self.set_window_proc(hwnd, p).is_some() as u32);
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
        {
            w.window_ulong.insert(index, p);
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_error::error_id;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const ORD_WIN_IS_WINDOW_VISIBLE: u32 = 775;
    const ORD_WIN_QUERY_WINDOW: u32 = 834;
    const ORD_WIN_QUERY_WINDOW_PTR: u32 = 839;
    const ORD_WIN_QUERY_WINDOW_TEXT_LENGTH: u32 = 842;
    const ORD_WIN_QUERY_WINDOW_ULONG: u32 = 843;
    const ORD_WIN_SET_OWNER: u32 = 864;
    const ORD_WIN_SET_PARENT: u32 = 865;
    const ORD_WIN_SET_WINDOW_PTR: u32 = 876;

    /// A handle that is no window.
    const BAD_HWND: u32 = 0xDEAD;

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

    fn last_error(loader: &Loader) -> u32 {
        call(loader, ORD_WIN_GET_LAST_ERROR, &[MOCK_HAB])
    }

    /// A frame on the desktop with a client, a child of the client and a
    /// second frame: (frame, client, child, frame2).
    fn tree(loader: &Loader) -> (u32, u32, u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(850);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("App".into(), 0x1234, 0);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        let child = wm.create_window("App".into(), client, hmq);
        let frame2 = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client2 = wm.create_window("App".into(), frame2, hmq);
        wm.frame_to_client.insert(frame, client);
        wm.frame_to_client.insert(frame2, client2);
        for h in [frame, client, child, frame2, client2] {
            wm.get_window_mut(h).unwrap().visible = true;
        }
        wm.z_push_top(frame);
        wm.z_push_top(frame2);
        (frame, client, child, frame2)
    }

    #[test]
    fn a_window_is_visible_only_when_all_its_parents_are() {
        let loader = Loader::new_mock();
        let (frame, client, child, _) = tree(&loader);
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 1);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().visible = false;
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 0, "the frame is hidden");
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[client]), 0);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().visible = true;
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().visible = false;
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 0, "its own bit");
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[client]), 1);
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    #[test]
    fn text_length_counts_bytes_without_the_null() {
        let loader = Loader::new_mock();
        let (frame, _, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().text = "Grüße".into();
        // CP850: one byte per character.
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[frame]), 5);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[child]), 0, "no text");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    #[test]
    fn set_parent_moves_a_window_in_the_tree_and_the_z_order() {
        let loader = Loader::new_mock();
        let (frame, client, child, frame2) = tree(&loader);
        let client2 = loader.shared.window_mgr.lock_or_recover().frame_to_client[&frame2];
        // A child moves to another client, on top of its new siblings.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[child, client2, 1]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[child, QW_PARENT as u32]), client2);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[client2, QW_TOP as u32]), child);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[client, QW_TOP as u32]), 0, "left the old parent");
        // A frame made a child leaves the Z-order; back on the desktop it is a
        // main window again, raised.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, client, 0]), 1);
        assert!(!loader.shared.window_mgr.lock_or_recover().z_order.contains(&frame2));
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, HWND_DESKTOP, 1]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().z_order.last(), Some(&frame2));
        // An object window is never visible.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, HWND_OBJECT, 1]), 1);
        assert!(!loader.shared.window_mgr.lock_or_recover().z_order.contains(&frame2));
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[frame2]), 0);
        // Not under itself or a descendant; not under a bad handle.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, client, 1]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, frame, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, BAD_HWND, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[BAD_HWND, HWND_DESKTOP, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame, QW_PARENT as u32]), HWND_DESKTOP, "unchanged");
    }

    #[test]
    fn set_owner_changes_and_clears_the_owner() {
        let loader = Loader::new_mock();
        let (frame, _, child, frame2) = tree(&loader);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[frame2, frame]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame2, QW_OWNER as u32]), frame);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[frame2, 0]), 1, "disowned");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame2, QW_OWNER as u32]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[child, BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[BAD_HWND, frame]), 0);
    }

    #[test]
    fn window_ptr_shares_the_window_words_and_reaches_the_window_procedure() {
        let loader = Loader::new_mock();
        let (_, client, _, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().set_class_window_data("App", 8);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, 4, 0x0012_3400]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, 4]), 0x0012_3400);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_ULONG, &[client, 4]), 0x0012_3400, "same words");
        // QWP_PFNWP: the window procedure.
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, QWP_PFNWP as u32]), 0x1234);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, QWP_PFNWP as u32, 0x5678]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().pfn_wp, 0x5678);
        // Past cbWindowData - 4, or another reserved index: out of range.
        for index in [5i32, 8, QWL_STYLE] {
            assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, index as u32]), 0, "{index}");
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
            assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, index as u32, 1]), 0, "{index}");
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
        }
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[BAD_HWND, 0]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[BAD_HWND, QWP_PFNWP as u32, 1]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    const ORD_WIN_SUBCLASS_WINDOW: u32 = 929;

    /// Subclassing a built-in control hands out the built-in procedure,
    /// which the subclass calls to pass messages on; setting it back makes
    /// the control plain built-in again.
    #[test]
    fn built_in_controls_subclass_onto_their_own_procedure() {
        let loader = Loader::new_mock();
        let (frame, client, _, _) = tree(&loader);
        let builtin = loader.builtin_window_proc();
        assert_ne!(builtin, 0);
        let field = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let f = wm.create_window("WC_ENTRYFIELD".into(), client, hmq);
            let w = wm.get_window_mut(f).unwrap();
            (w.cx, w.cy, w.visible, w.style) = (100, 20, true, WS_VISIBLE | WS_TABSTOP);
            f
        };
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[field, QWP_PFNWP as u32]), builtin, "unsubclassed");
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[field, 0x7000]), builtin, "the old procedure");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[field, QWP_PFNWP as u32]), 0x7000);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert!(wm.builtin_control_descendants(client).contains(&field), "still painted and hit as a control");
        }
        // The subclass passes a typed character on: the field takes it.
        loader.set_focus_window(field);
        let r = loader.wrp_builtin_window_proc(field, WM_CHAR, KC_CHAR, u32::from(b'x'));
        assert!(matches!(r, ApiResult::Normal(_)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(field).unwrap().text, "x");
        // Back to the built-in procedure: no procedure of its own again.
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[field, QWP_PFNWP as u32, builtin]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(field).unwrap().pfn_wp, 0);
        // A standard frame (no procedure of its own, as WinCreateStdWindow
        // makes it) is built-in too; an application window is not.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0;
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[frame, 0x7100]), builtin);
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[client, 0x7200]), 0x1234);
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[client, builtin]), 0x7200);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().pfn_wp, builtin,
                   "an application window keeps whatever it is given");
    }

    /// WinDefWindowProc sends WM_CHAR on to the window's owner (a key a
    /// control does not use reaches its dialog); without an owner, FALSE.
    #[test]
    fn def_window_proc_passes_keys_to_the_owner() {
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = client;
        match loader.def_window_proc(0, child, WM_CHAR, KC_CHAR, u32::from(b'q')) {
            ApiResult::Callback { wnd_proc, hwnd, msg, mp2, .. } => {
                assert_eq!((wnd_proc, hwnd, msg, mp2), (0x1234, client, WM_CHAR, u64::from(b'q')));
            }
            other => panic!("{other:?}"),
        }
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = 0;
        assert!(matches!(loader.def_window_proc(0, child, WM_CHAR, KC_CHAR, 0), ApiResult::Normal(0)));
    }

    /// The direct-manipulation messages (WM_BEGINDRAG, WM_ENDDRAG,
    /// WM_CONTEXTMENU) go on to the owner the same way (ADR-0068).
    #[test]
    fn def_window_proc_passes_drags_and_context_menus_to_the_owner() {
        use super::super::pm_drag::{WM_BEGINDRAG, WM_ENDDRAG};
        use super::super::pm_input::WM_CONTEXTMENU;
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = client;
        for msg in [WM_BEGINDRAG, WM_ENDDRAG, WM_CONTEXTMENU] {
            match loader.def_window_proc(0, child, msg, 0x0005_0004, 1) {
                ApiResult::Callback { wnd_proc, hwnd, msg: m, mp1, mp2, .. } => {
                    assert_eq!((wnd_proc, hwnd, m, mp1, mp2), (0x1234, client, msg, 0x0005_0004, 1));
                }
                other => panic!("{other:?}"),
            }
        }
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = 0;
        assert!(matches!(loader.def_window_proc(0, child, WM_CONTEXTMENU, 0, 1), ApiResult::Normal(0)));
    }

    /// Tab reaching a client's WinDefWindowProc from one of its controls
    /// moves the focus into a dialog embedded in it instead of going on to
    /// the owner (ADR-0069); Shift+Tab goes back; other keys go on.
    #[test]
    fn def_window_proc_tabs_into_an_embedded_dialog() {
        use super::super::pm_types::WindowManager;
        let loader = Loader::new_mock();
        let (_, client, _, _) = tree(&loader);
        let (entry, inner) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let mut make = |class: &str, parent: u32| {
                let h = wm.create_window(class.into(), parent, hmq);
                let w = wm.get_window_mut(h).unwrap();
                (w.visible, w.style, w.cx, w.cy, w.owner) = (true, WS_VISIBLE | WS_TABSTOP, 50, 20, parent);
                h
            };
            let entry = make("WC_ENTRYFIELD", client);
            let dlg = make(WindowManager::DIALOG_CLASS, client);
            let inner = make("WC_ENTRYFIELD", dlg);
            wm.focus_hwnd = entry;
            (entry, inner)
        };
        let tab = |vk: u32, shift: u32| (KC_VIRTUALKEY | shift, vk << WM_CHAR_VKEY_SHIFT);
        let (mp1, mp2) = tab(VK_TAB, 0);
        assert!(matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd, inner);
        let (mp1, mp2) = tab(VK_BACKTAB, KC_SHIFT);
        loader.shared.window_mgr.lock_or_recover().focus_hwnd = entry;
        assert!(matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd, inner, "wraps backwards");
        // A key release, and another key, are not Tab.
        let (mp1, mp2) = tab(VK_TAB, KC_KEYUP);
        assert!(!matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        let (mp1, mp2) = tab(VK_ENTER, 0);
        assert!(!matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
    }

    /// Focus changes post WM_SETFOCUS to windows with a procedure of their
    /// own: FALSE to the one losing it, TRUE to the one gaining it.
    #[test]
    fn focus_changes_post_wm_setfocus() {
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.set_focus(client);
        let hmq = wm.tid_to_hmq[&0];
        wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        wm.set_focus(child);
        let msgs: Vec<(u32, u32, u32)> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_SETFOCUS).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(msgs, vec![(client, child, 0), (child, client, 1)]);
    }
}
