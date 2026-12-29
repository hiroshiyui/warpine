// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimizing, maximizing and restoring frame windows.
//!
//! A frame changes state through `WM_SYSCOMMAND` (`SC_MINIMIZE` /
//! `SC_MAXIMIZE` / `SC_RESTORE`: its minimize and maximize buttons, the
//! system accelerators Alt+F9 / Alt+F10 / Alt+F5, title-bar double clicks)
//! when it has those buttons (`FID_MINMAX`), or through `WinSetWindowPos`
//! with `SWP_MINIMIZE` / `SWP_MAXIMIZE` / `SWP_RESTORE`.
//!
//! The change runs in two steps so that the frame's client can be asked
//! first: [`WindowManager::begin_minmax`] works out the new position, and
//! records the normal position in the frame's window words (`QWS_XRESTORE`
//! ... `QWS_CYRESTORE`) and the icon position (`QWS_XMINIMIZE` /
//! `QWS_YMINIMIZE`); then `WM_MINMAXFRAME` goes to the client, and unless
//! it answers TRUE, [`WindowManager::finish_minmax`] sets `WS_MINIMIZED` /
//! `WS_MAXIMIZED`, moves and sizes the frame, hides (or shows again) the
//! frames it owns and tells the client its new size with `WM_SIZE`.
//!
//! A maximized frame covers its parent, the desktop, with its border just
//! outside it. A minimized frame becomes an icon on the desktop
//! (`MINIMIZED_CX` × `MINIMIZED_CY`: its icon with its title below, drawn
//! by the compositor) in the icon area along the bottom of the desktop:
//! the first slot no other minimized frame occupies, or the position it
//! was minimized to before.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::{OS2Message, WindowManager};
use super::ApiResult;

/// Position and size of a window, in desktop coordinates (bottom-left origin).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WinRect {
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
}

impl WinRect {
    fn overlaps(&self, o: &WinRect) -> bool {
        self.x < o.x + o.cx && o.x < self.x + self.cx && self.y < o.y + o.cy && o.y < self.y + self.cy
    }
}

/// The `SWP_*` flags that change a frame's state.
pub const STATE_FLAGS: u32 = SWP_MINIMIZE | SWP_MAXIMIZE | SWP_RESTORE;

/// Size of an `SWP` structure: fl, cy, cx, y, x, hwndInsertBehind, hwnd,
/// ulReserved1, ulReserved2.
pub const SWP_STRUCT_SIZE: u32 = 36;

/// Icon slots looked at for a free one before falling back to the first.
const MAX_ICON_SLOTS: i32 = 1024;

/// The state change `WinSetWindowPos` flags `fl` ask for: one of
/// `SWP_MINIMIZE` / `SWP_MAXIMIZE` / `SWP_RESTORE`. The three exclude each
/// other, so flags asking for more than one ask for none.
pub fn state_change(fl: u32) -> Option<u32> {
    let s = fl & STATE_FLAGS;
    matches!(s, SWP_MINIMIZE | SWP_MAXIMIZE | SWP_RESTORE).then_some(s)
}

/// The state change a system command (`SC_*`) stands for.
pub fn syscommand_state(sc: u32) -> Option<u32> {
    match sc {
        SC_MINIMIZE => Some(SWP_MINIMIZE),
        SC_MAXIMIZE => Some(SWP_MAXIMIZE),
        SC_RESTORE => Some(SWP_RESTORE),
        _ => None,
    }
}

/// The `SWP` sent with `WM_MINMAXFRAME`, as nine ULONGs: the state flag
/// plus `SWP_MOVE | SWP_SIZE`, and the position and size `frame` takes.
pub fn minmax_swp(frame: u32, op: u32, target: WinRect) -> [u32; 9] {
    [op | SWP_MOVE | SWP_SIZE, target.cy as u32, target.cx as u32, target.y as u32,
     target.x as u32, 0, frame, 0, 0]
}

/// `MPFROM2SHORT(cx, cy)`: a size as `WM_SIZE` carries it.
pub fn pack_size((cx, cy): (i32, i32)) -> u32 {
    (cx as u32 & 0xFFFF) | ((cy as u32 & 0xFFFF) << 16)
}

/// The style bit of a state change.
fn state_style(op: u32) -> u32 {
    match op {
        SWP_MINIMIZE => WS_MINIMIZED,
        SWP_MAXIMIZE => WS_MAXIMIZED,
        _ => 0,
    }
}

/// The most messages one queue holds waiting (Warpine's limit, unverified:
/// OS/2's default queue size is smaller, but Warpine posts some of its own).
pub const MAX_POSTED_MESSAGES: usize = 4096;
/// The session's switch list changed (`os2/warpine.h`, ADR-0192): posted to
/// the Task Bar's window.
pub const WM_WRPSWITCHCHANGED: u32 = 0x0FB2;
/// Posted to the session's Task Bar for Ctrl+Esc (or a system menu's
/// Window list) in any program: it shows its Window List (ADR-0192).
pub const WM_WRPWINDOWLIST: u32 = 0x0FB6;

impl WindowManager {
    /// Whether `frame` has minimize, maximize or hide buttons (`FID_MINMAX`),
    /// so that the system commands minimize, maximize and restore apply to
    /// it. That the hide button belongs to the `FID_MINMAX` control (it
    /// takes the minimize button's place, `FCF_HIDEMAX` = hide + maximize)
    /// is assumed; the PM Reference does not say.
    pub fn has_minmax_buttons(&self, frame: u32) -> bool {
        self.get_window(frame).is_some_and(|w| {
            w.frame_flags & (FCF_MINBUTTON | FCF_MAXBUTTON | FCF_HIDEBUTTON) != 0
        })
    }

    /// `WS_MINIMIZED` / `WS_MAXIMIZED` of `hwnd` (0 when neither, or unknown).
    pub fn minmax_state(&self, hwnd: u32) -> u32 {
        self.get_window(hwnd).map_or(0, |w| w.style & (WS_MINIMIZED | WS_MAXIMIZED))
    }

    /// WinQueryWindowUShort: window word `index` of `hwnd`. `QWS_ID` is the
    /// window's identity. A frame that was never minimized reports -1
    /// (0xFFFF) as its icon position.
    pub fn query_window_ushort(&self, hwnd: u32, index: i32) -> u16 {
        let Some(w) = self.get_window(hwnd) else { return 0 };
        if index == QWS_ID {
            return w.id as u16;
        }
        if index == QWS_FLAGS && self.is_frame_window(hwnd) {
            return self.frame_flags_word(hwnd);
        }
        match w.window_ushort.get(&index) {
            Some(&v) => v,
            None if matches!(index, QWS_XMINIMIZE | QWS_YMINIMIZE)
                && self.frame_to_client.contains_key(&hwnd) => 0xFFFF,
            None => 0,
        }
    }

    /// WinQueryWindowULong: window word `index` of `hwnd`. `QWL_STYLE` is
    /// the style with `WS_VISIBLE` as the window is now, `QWL_HMQ` its
    /// message queue.
    pub fn query_window_ulong(&self, hwnd: u32, index: i32) -> u32 {
        let Some(w) = self.get_window(hwnd) else { return 0 };
        match index {
            QWL_STYLE => (w.style & !WS_VISIBLE) | if w.visible { WS_VISIBLE } else { 0 },
            QWL_HMQ => w.hmq,
            // The window procedure, as WinQueryWindowPtr gives it (code
            // review 2026-12-03: an unset word was read).
            QWP_PFNWP => w.pfn_wp,
            _ => w.window_ulong.get(&index).copied().unwrap_or(0),
        }
    }

    /// `QWS_FLAGS` of frame or dialog `hwnd`, from its state (round seven
    /// P2; PM Reference, `WinQueryWindowUShort`): `FF_ACTIVE` and
    /// `FF_SELECTED` for the active frame, `FF_FLASHWINDOW` while it
    /// flashes and `FF_FLASHHILITE` in the flash's highlighted phase,
    /// `FF_OWNERHIDDEN` while its owner's minimizing or hiding keeps it
    /// hidden and `FF_OWNERDISABLED` while its owner is disabled (both only
    /// for siblings), `FF_DIALOGBOX` for a dialog and `FF_DLGDISMISSED`
    /// once `WinDismissDlg` dismissed it.
    pub fn frame_flags_word(&self, hwnd: u32) -> u16 {
        let Some(w) = self.get_window(hwnd) else { return 0 };
        let mut flags = 0;
        if self.focused_hwnd == hwnd { flags |= FF_ACTIVE | FF_SELECTED; }
        if self.frame_flash.is_flashing(hwnd) { flags |= FF_FLASHWINDOW; }
        if self.frame_flash.highlighted(hwnd) { flags |= FF_FLASHHILITE; }
        let owner = self.get_window(w.owner).filter(|o| o.parent == w.parent);
        if owner.is_some() && self.hidden_with_owner.values().any(|v| v.contains(&hwnd)) { flags |= FF_OWNERHIDDEN; }
        if owner.is_some_and(|o| o.style & WS_DISABLED != 0) { flags |= FF_OWNERDISABLED; }
        if self.is_dialog(hwnd) {
            flags |= FF_DIALOGBOX;
            if w.dialog_dismissed { flags |= FF_DLGDISMISSED; }
        }
        flags
    }

    /// `SWP_ZORDER` of child `hwnd` among its siblings: on top
    /// (`HWND_TOP`), at the bottom (`HWND_BOTTOM`) or just below sibling
    /// `behind`; another window leaves it where it is. The end of a
    /// window's `children` is the top.
    pub fn restack_child(&mut self, hwnd: u32, behind: u32) {
        let Some(parent) = self.get_window(hwnd).map(|w| w.parent) else { return };
        let Some(p) = self.get_window_mut(parent) else { return };
        if behind == hwnd || !matches!(behind, HWND_TOP | HWND_BOTTOM) && !p.children.contains(&behind) { return; }
        p.children.retain(|&c| c != hwnd);
        match behind {
            HWND_TOP => p.children.push(hwnd),
            HWND_BOTTOM => p.children.insert(0, hwnd),
            _ => {
                let at = p.children.iter().position(|&c| c == behind).unwrap_or(p.children.len());
                p.children.insert(at, hwnd);
            }
        }
        self.mark_dirty(parent);
    }

    /// A signed window word of `frame`, if it was ever set.
    pub(super) fn word(&self, frame: u32, index: i32) -> Option<i32> {
        self.get_window(frame)?.window_ushort.get(&index).map(|&v| v as i16 as i32)
    }

    pub(super) fn set_word(&mut self, frame: u32, index: i32, value: i32) {
        if let Some(w) = self.get_window_mut(frame) {
            w.window_ushort.insert(index, value as i16 as u16);
        }
    }

    /// Where a frame minimized now goes: the first slot of the icon area
    /// (rows of `MINIMIZED_CX` × `MINIMIZED_CY` slots from the bottom-left
    /// corner of the work area, ADR-0192) that no other minimized frame
    /// overlaps.
    pub fn icon_position(&self, frame: u32) -> (i32, i32) {
        let (ax, ay, aw, _) = self.work_area();
        let (step_x, step_y) = (MINIMIZED_CX + ICON_AREA_GAP, MINIMIZED_CY + ICON_AREA_GAP);
        let cols = ((aw - ICON_AREA_GAP) / step_x).max(1);
        let taken: Vec<WinRect> = self.windows()
            .filter(|w| w.handle != frame && w.style & WS_MINIMIZED != 0)
            .map(|w| WinRect { x: w.x, y: w.y, cx: w.cx, cy: w.cy })
            .collect();
        (0..MAX_ICON_SLOTS).map(|i| {
            (ax + ICON_AREA_GAP + (i % cols) * step_x, ay + ICON_AREA_GAP + (i / cols) * step_y)
        }).find(|&(x, y)| {
            let slot = WinRect { x, y, cx: MINIMIZED_CX, cy: MINIMIZED_CY };
            !taken.iter().any(|r| r.overlaps(&slot))
        }).unwrap_or((ax + ICON_AREA_GAP, ay + ICON_AREA_GAP))
    }

    /// First step of minimizing, maximizing or restoring standard frame
    /// `frame` (`op`: one of `SWP_MINIMIZE` / `SWP_MAXIMIZE` /
    /// `SWP_RESTORE`): the position and size it is to take, or `None` when
    /// the change does nothing (a frame already in that state, a frame
    /// neither minimized nor maximized to restore, not a standard frame).
    ///
    /// Leaving the normal state records the frame's position and size in
    /// its restore window words; minimizing records the icon position.
    /// `pos` / `size` (`SWP_MOVE` / `SWP_SIZE`) replace the remembered
    /// position and size when restoring, and place the icon when minimizing.
    pub fn begin_minmax(&mut self, frame: u32, op: u32, pos: Option<(i32, i32)>,
                        size: Option<(i32, i32)>) -> Option<WinRect> {
        // A standard frame, or a dialog on the desktop (round seven P2).
        if !self.is_frame(frame) { return None; }
        let w = self.get_window(frame)?;
        let state = w.style & (WS_MINIMIZED | WS_MAXIMIZED);
        let current = WinRect { x: w.x, y: w.y, cx: w.cx, cy: w.cy };
        let border = frame_border_width(w.frame_flags);
        let unchanged = match op {
            SWP_MINIMIZE => state & WS_MINIMIZED != 0,
            SWP_MAXIMIZE => state & WS_MAXIMIZED != 0,
            SWP_RESTORE => state == 0,
            _ => true,
        };
        if unchanged { return None; }
        if state == 0 {
            for (index, v) in [(QWS_XRESTORE, current.x), (QWS_YRESTORE, current.y),
                               (QWS_CXRESTORE, current.cx), (QWS_CYRESTORE, current.cy)] {
                self.set_word(frame, index, v);
            }
        }
        Some(match op {
            SWP_MAXIMIZE => {
                // The work area (ADR-0192): the desktop less a Task Bar.
                let (ax, ay, aw, ah) = self.work_area();
                WinRect { x: ax - border, y: ay - border, cx: aw + 2 * border, cy: ah + 2 * border }
            }
            SWP_MINIMIZE => {
                let remembered = match (self.word(frame, QWS_XMINIMIZE), self.word(frame, QWS_YMINIMIZE)) {
                    (Some(x), Some(y)) if (x, y) != (-1, -1) => Some((x, y)),
                    _ => None,
                };
                let (x, y) = pos.or(remembered).unwrap_or_else(|| self.icon_position(frame));
                self.set_word(frame, QWS_XMINIMIZE, x);
                self.set_word(frame, QWS_YMINIMIZE, y);
                WinRect { x, y, cx: MINIMIZED_CX, cy: MINIMIZED_CY }
            }
            _ => {
                let word = |i, d| self.word(frame, i).unwrap_or(d);
                let (x, y) = pos.unwrap_or((word(QWS_XRESTORE, current.x), word(QWS_YRESTORE, current.y)));
                let (cx, cy) = size.unwrap_or((word(QWS_CXRESTORE, current.cx), word(QWS_CYRESTORE, current.cy)));
                WinRect { x, y, cx: cx.max(0), cy: cy.max(0) }
            }
        })
    }

    /// Second step (unless the client answered `WM_MINMAXFRAME` with TRUE):
    /// set the state style, move and size `frame` to `target`, hide the
    /// frames it (or its client) owns when minimizing and show them again
    /// when it leaves the minimized state, and post `WM_SIZE` (old and new
    /// client size) and `WM_PAINT` to the client. A minimized frame that
    /// was the active window passes activation on ([`Self::activate_next_frame`]).
    pub fn finish_minmax(&mut self, frame: u32, op: u32, target: WinRect) {
        if !self.is_frame(frame) { return; }
        // A dialog, without a client, is told of its own size.
        let client = self.frame_msg_target(frame);
        let old = self.get_window(client).map_or((0, 0), |w| (w.cx, w.cy));
        let Some(w) = self.get_window_mut(frame) else { return };
        w.style = (w.style & !(WS_MINIMIZED | WS_MAXIMIZED)) | state_style(op);
        (w.x, w.y, w.cx, w.cy) = (target.x, target.y, target.cx, target.cy);
        let surface = self.layout_frame(frame);
        // The picture the last composite showed, before the first change
        // since: a later one finds the surface enlarged and not painted yet.
        if self.keep_minimized && !self.minimized_surfaces.contains_key(&frame) && self.get_window(frame).is_some_and(|w| w.visible)
            && let Some(s) = self.surfaces.get(&frame) {
            let whole = s.lock_or_recover().clone();
            self.minimized_surfaces.insert(frame, std::sync::Arc::new(std::sync::Mutex::new(whole)));
        }
        self.resize_surface(frame, surface.0, surface.1);
        // The client's size: the surface less any frame scroll bars.
        let new = self.get_window(client).map_or(surface, |w| (w.cx, w.cy));
        self.sync_owned_frames(frame);
        self.mark_all_dirty();
        self.post_size(client, old, new);
        if op == SWP_MINIMIZE {
            self.activate_next_frame(frame);
        }
    }

    /// Post `msg` to `hwnd` on the queue of its thread; whether it was
    /// queued (see [`Self::post_to_queue`]).
    pub fn post_msg(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> bool {
        self.find_hmq_for_hwnd(hwnd).is_some_and(|h| self.post_to_queue(h, hwnd, msg, mp1, mp2))
    }

    /// [`Self::post_msg`] with message parameters of 64 bits
    /// ([`Self::post_wide_to_queue`]).
    pub fn post_wide_msg(&self, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> bool {
        self.find_hmq_for_hwnd(hwnd).is_some_and(|h| self.post_wide_to_queue(h, hwnd, msg, mp1, mp2))
    }

    /// Post `msg` for `hwnd` (0: the queue itself) to queue `hmq`; false
    /// for no such queue or a full one: at most `MAX_POSTED_MESSAGES`
    /// wait, as PM's queue has a size (`WinCreateMsgQueue`'s `cmsg`; code
    /// review 2026-12-03: another program could grow a busy program's
    /// queue without end).
    pub fn post_to_queue(&self, hmq: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> bool {
        self.post_wide_to_queue(hmq, hwnd, msg, u64::from(mp1), u64::from(mp2))
    }

    /// Post to queue `hmq` with message parameters of 64 bits: a WE
    /// program's to a window procedure of its own (ADR-0188 addendum 2),
    /// kept whole (`OS2Message::wide`) when one is past 32 bits.
    pub fn post_wide_to_queue(&self, hmq: u32, hwnd: u32, msg: u32, mp1: u64, mp2: u64) -> bool {
        let wide = (mp1 > u64::from(u32::MAX) || mp2 > u64::from(u32::MAX)).then_some([mp1, mp2]);
        let (mp1, mp2) = (mp1 as u32, mp2 as u32);
        let Some(mq_arc) = self.get_mq(hmq) else { return false };
        mq_arc.lock_or_recover().post(OS2Message { hwnd, msg, mp1, mp2, time: 0, x: 0, y: 0, wide })
    }

    /// Tell `hwnd` it changed size from `old` to `new` (`WM_SIZE`: mp1 the
    /// old, mp2 the new size, `MPFROM2SHORT(cx, cy)`) and have it repaint
    /// (`WM_PAINT`). PM sends `WM_SIZE`; Warpine posts it, like every frame
    /// size change, so that it reaches the window procedure on its own thread.
    pub fn post_size(&mut self, hwnd: u32, old: (i32, i32), new: (i32, i32)) {
        self.post_msg(hwnd, WM_SIZE, pack_size(old), pack_size(new));
        // All of it, or what the new size uncovers (CS_SIZEREDRAW, pm_paint.rs).
        self.invalidate_resized(hwnd, old, new);
    }

    /// `hwnd` moved: `WM_MOVE` (mp1 = mp2 = 0) to it when its class has
    /// `CS_MOVENOTIFY` and it has a procedure of its own (PM Reference,
    /// `CS_MOVENOTIFY`). A standard frame's goes to its client, which moves
    /// with it on the screen and whose procedure the frame's messages reach
    /// in Warpine (as `WM_SIZE`). Warpine posts it, as `WM_SIZE`.
    pub fn notify_moved(&mut self, hwnd: u32) {
        use super::pm_paint_style::CS_MOVENOTIFY;
        let h = self.frame_msg_target(hwnd);
        let wants = self.get_window(h).filter(|w| w.pfn_wp != 0)
            .and_then(|w| self.get_class(&w.class_name))
            .is_some_and(|c| c.style & CS_MOVENOTIFY != 0);
        if wants { self.post_msg(h, WM_MOVE, 0, 0); }
    }

    /// The session's switch list changed (`ServerMsg::SwitchChanged`): the
    /// Task Bar's window hears `WM_WRPSWITCHCHANGED`, posted, unless one is
    /// waiting already (ADR-0192).
    pub fn switch_list_changed(&mut self) {
        if self.taskbar_frame == 0 { return; }
        let target = self.frame_msg_target(self.taskbar_frame);
        let waiting = self.find_hmq_for_hwnd(target).and_then(|q| self.get_mq(q)).is_some_and(|mq| {
            mq.lock_or_recover().messages.iter().any(|m| m.hwnd == target && m.msg == WM_WRPSWITCHCHANGED)
        });
        if !waiting { self.post_msg(target, WM_WRPSWITCHCHANGED, 0, 0); }
    }

    /// The session's work area arrived (`ServerMsg::WorkArea`) after this
    /// program's frames were placed by default from the whole desktop's top
    /// (round four: a frame made right after `Welcome` sat under the Task
    /// Bar): a frame still where the cascade put it on the whole desktop is
    /// moved to the same cascade slot in the work area. A frame the program
    /// moved or sized is left where it is.
    pub fn place_default_frames_again(&mut self) {
        let (dw, dh) = desktop_size();
        let whole = (0, 0, dw as i32, dh as i32);
        let area = self.work_area();
        if area == whole { return; }
        let frames: Vec<u32> = self.frame_to_client.keys().copied().collect();
        let mut moved = false;
        for frame in frames {
            let Some(w) = self.get_window(frame) else { continue };
            if w.cx != FRAME_DEFAULT_CX || w.cy != FRAME_DEFAULT_CY || w.style & (WS_MINIMIZED | WS_MAXIMIZED) != 0 { continue; }
            let slot = (0..FRAME_CASCADE_SLOTS as usize).find(|&n| default_frame_pos(n, w.cx, w.cy, whole) == (w.x, w.y));
            let Some(n) = slot else { continue };
            let (x, y) = default_frame_pos(n, w.cx, w.cy, area);
            if (x, y) == (w.x, w.y) { continue; }
            if let Some(w) = self.get_window_mut(frame) { (w.x, w.y) = (x, y); }
            self.layout_frame(frame);
            self.post_msg(self.frame_msg_target(frame), WM_MOVE, 0, 0);
            moved = true;
        }
        if moved { self.mark_all_dirty(); }
    }

    /// The session's screen size: the one it was resized to, else the one
    /// this process started with ([`desktop_size`]).
    pub fn screen_size(&self) -> (u32, u32) {
        self.session_desktop.unwrap_or_else(desktop_size)
    }

    /// The session's desktop was resized to `w` × `h` pels (round five S2,
    /// ADR-0190 addendum): the screen size programs see follows, and the
    /// Workplace Shell's desktop frame (`WrpSetDesktopWindow`) is sized to
    /// the new screen, keeping the strip it leaves at its top (the Task
    /// Bar's), its client told (`WM_SIZE`). Other frames keep their places,
    /// as on an OS/2 desktop.
    pub fn session_resized(&mut self, w: u32, h: u32) {
        let (_, old_h) = self.screen_size();
        self.session_desktop = Some((w, h));
        let frame = self.desktop_frame;
        let Some(client) = self.frame_to_client.get(&frame).copied() else { return };
        let old = self.get_window(client).map_or((0, 0), |c| (c.cx, c.cy));
        let Some(win) = self.get_window_mut(frame) else { return };
        let inset = (old_h as i32 - (win.y + win.cy)).max(0);
        (win.x, win.y, win.cx, win.cy) = (0, 0, w as i32, (h as i32 - inset).max(1));
        let surface = self.layout_frame(frame);
        self.resize_surface(frame, surface.0, surface.1);
        let new = self.get_window(client).map_or(surface, |c| (c.cx, c.cy));
        self.mark_all_dirty();
        self.post_size(client, old, new);
    }

    /// The session's work area in OS/2 desktop coordinates (bottom-left
    /// origin): `(x, y, cx, cy)`. The desktop server's when it gave one,
    /// else the desktop less this process's own Task Bar strip (an
    /// in-process desktop), else the whole desktop (ADR-0192).
    pub fn work_area(&self) -> (i32, i32, i32, i32) {
        let (dw, dh) = self.screen_size();
        let (dw, dh) = (dw as i32, dh as i32);
        let top_left = self.session_work_area.or_else(|| {
            let (edge, t) = self.taskbar_strip?;
            let t = t as i32;
            Some(match edge {
                0 => (0, t.min(dh), dw as u32, (dh - t).max(0) as u32),
                1 => (0, 0, dw as u32, (dh - t).max(0) as u32),
                2 => (t.min(dw), 0, (dw - t).max(0) as u32, dh as u32),
                _ => (0, 0, (dw - t).max(0) as u32, dh as u32),
            })
        });
        match top_left {
            // Top-left origin to OS/2's bottom-left.
            Some((x, y, w, h)) => (x, dh - y - h as i32, w as i32, h as i32),
            None => (0, 0, dw, dh),
        }
    }

    /// Where minimized windows' pictures go to and come from (ADR-0216): the
    /// Task Bar's window and the buttons on it, from the top left of a
    /// desktop `dh` pels high.
    pub fn minimized_homes(&self, dh: i32) -> crate::gui::window_effects::Homes {
        use crate::gui::damage::Rect;
        let shown = self.get_window(self.taskbar_frame).filter(|w| self.taskbar_frame != 0 && w.visible);
        let Some(w) = shown else { return Default::default() };
        let bar = Rect::at(w.x, dh - w.y - w.cy, w.cx, w.cy);
        let buttons = self.taskbar_buttons.iter().map(|&(h, r)| {
            (h, Rect::at(w.x.saturating_add(r.x_left), bar.y1.saturating_sub(r.y_top), r.x_right - r.x_left, r.y_top - r.y_bottom))
        }).collect();
        crate::gui::window_effects::Homes { bar, buttons }
    }

    /// The window a frame's messages are delivered to: a standard frame's
    /// client (the frame shares the client's window procedure in Warpine),
    /// otherwise the window itself (a dialog).
    pub fn frame_msg_target(&self, frame: u32) -> u32 {
        self.frame_to_client.get(&frame).copied().unwrap_or(frame)
    }

    /// Hide or show again the frames `frame` (or its client) owns: they are
    /// hidden while `frame` is minimized or hidden, and the ones hidden that
    /// way are shown again once it is visible and not minimized (PM Guide,
    /// "Windows": "When the frame window is minimized or hidden, it hides all
    /// the windows it owns. Owned windows hidden this way are restored when
    /// the frame window is restored.").
    pub fn sync_owned_frames(&mut self, frame: u32) {
        let Some(w) = self.get_window(frame) else { return };
        let shown = w.visible && w.style & WS_MINIMIZED == 0;
        if shown {
            if let Some(owned) = self.hidden_with_owner.remove(&frame) {
                for h in owned {
                    if let Some(w) = self.get_window_mut(h) { w.visible = true; }
                }
                self.mark_all_dirty();
            }
            return;
        }
        let client = self.frame_to_client.get(&frame).copied().unwrap_or(frame);
        let owned: Vec<u32> = self.windows()
            .filter(|w| (w.owner == frame || w.owner == client) && w.visible && w.handle != frame)
            .map(|w| w.handle)
            .filter(|&h| self.is_frame(h))
            .collect();
        if owned.is_empty() { return; }
        for &h in &owned {
            if let Some(w) = self.get_window_mut(h) { w.visible = false; }
        }
        self.hidden_with_owner.entry(frame).or_default().extend(owned);
        self.mark_all_dirty();
    }

    /// When `frame` is the active window, make the next frame in Z-order
    /// (topmost first) that is visible, enabled and not minimized the
    /// active window instead: raised to the top, with `WM_ACTIVATE` FALSE
    /// posted to `frame` first and then `WM_ACTIVATE` TRUE to the new one
    /// (mp2 = the other frame). `frame` stays active when there is no such
    /// frame. Returns the newly active frame.
    ///
    /// The PM Guide ("Windows") states this for a destroyed active window
    /// ("the next window, as determined by the Alt+Esc key combination");
    /// that minimizing or hiding the active window does the same is
    /// assumed, not documented.
    pub fn activate_next_frame(&mut self, frame: u32) -> Option<u32> {
        if self.focused_hwnd != frame { return None; }
        let next = self.z_order.iter().rev().copied().find(|&h| {
            h != frame && self.is_frame(h) && self.get_window(h).is_some_and(|w| {
                w.visible && w.style & (WS_DISABLED | WS_MINIMIZED) == 0
            })
        })?;
        self.focused_hwnd = next;
        self.z_push_top(next);
        self.post_msg(self.frame_msg_target(frame), WM_ACTIVATE, 0, next);
        self.post_msg(self.frame_msg_target(next), WM_ACTIVATE, 1, frame);
        Some(next)
    }

    /// The desktop server made `new_active`, another program's frame, the
    /// active window (ADR-0052): `frame`, active here until now, is not —
    /// `WM_ACTIVATE` FALSE to it, and its title bar drawn inactive.
    ///
    /// `seq` is the number of this program's report that made `frame`
    /// active (ADR-0108). A program that has reported since, or activated
    /// the frame again and not yet reported it, keeps it: the server takes
    /// its newer report, so this `Deactivate` is stale.
    pub fn deactivate_frame(&mut self, frame: u32, new_active: u32, seq: u32) {
        if self.focused_hwnd != frame || frame == 0 { return; }
        if self.activation_changed() || self.activation_sent.seq != seq { return; }
        self.focused_hwnd = 0;
        self.post_msg(self.frame_msg_target(frame), WM_ACTIVATE, 0, new_active);
        self.mark_dirty(frame);
    }

    /// Make `frame` the active frame on purpose (`WinSetActiveWindow`, a
    /// click, a switch, `SWP_ACTIVATE`): the next report of the active
    /// frame to the desktop server is a new one even when `frame` was
    /// already active here, since the server may have given activation to
    /// another program since this program's last report (ADR-0108).
    pub fn claim_activation(&mut self, frame: u32) {
        self.focused_hwnd = frame;
        self.activation_claimed = true;
    }

    /// Whether the active frame changed, or was claimed, since the last
    /// report to the desktop server.
    pub fn activation_changed(&self) -> bool {
        self.activation_claimed || self.focused_hwnd != self.activation_sent.frame
    }

    /// The report of the active frame to send the desktop server now: the
    /// last one again, or, after a change, a new one with the next number.
    pub fn activation_report(&mut self) -> crate::desktop::proto::Activation {
        if self.activation_changed() {
            self.activation_sent = crate::desktop::proto::Activation {
                frame: self.focused_hwnd,
                seq: self.activation_sent.seq.wrapping_add(1),
            };
            self.activation_claimed = false;
        }
        self.activation_sent
    }

    /// The `Report` for the desktop server, when anything changed since
    /// the last one: the active frame's report and the frames API calls
    /// raised or lowered (ADR-0108).
    pub fn take_report(&mut self) -> Option<crate::desktop::proto::WinCall> {
        if !self.activation_changed() && self.reported_raised.is_empty() && self.reported_lowered.is_empty() {
            return None;
        }
        Some(crate::desktop::proto::WinCall::Report {
            active: self.activation_report(),
            raised: std::mem::take(&mut self.reported_raised),
            lowered: std::mem::take(&mut self.reported_lowered),
        })
    }

    /// Hide `frame` (`WM_SYSCOMMAND(SC_HIDE)`, its hide button): the frames
    /// it owns are hidden with it and, if it was the active window, another
    /// frame becomes active. Returns whether it was visible.
    pub fn hide_frame(&mut self, frame: u32) -> bool {
        let Some(w) = self.get_window_mut(frame) else { return false };
        let was_visible = std::mem::replace(&mut w.visible, false);
        self.mark_all_dirty();
        self.frame_visibility_changed(frame);
        was_visible
    }

    /// After `WinShowWindow` / `WinSetWindowPos(SWP_SHOW | SWP_HIDE)` on
    /// `hwnd`: a frame hides or shows again the frames it owns, and a hidden
    /// frame that was active passes activation on. Other windows: nothing.
    pub fn frame_visibility_changed(&mut self, hwnd: u32) {
        if !self.is_frame(hwnd) { return; }
        self.sync_owned_frames(hwnd);
        if self.get_window(hwnd).is_some_and(|w| !w.visible) {
            self.activate_next_frame(hwnd);
        }
    }

    /// The `fl` of the `SWP` that `WinQueryWindowPos` returns for `hwnd`:
    /// `SWP_MOVE | SWP_SIZE`, `SWP_MINIMIZE` or `SWP_MAXIMIZE` for a
    /// minimized or maximized window, and for a frame `SWP_ACTIVATE` when it
    /// is the active window, else `SWP_DEACTIVATE`; all other bits zero
    /// (PM Reference, `WinQueryWindowPos`). Which windows the activation
    /// bits are reported for is not documented; Warpine reports them for
    /// frames only.
    pub fn query_swp_flags(&self, hwnd: u32) -> u32 {
        let state = self.minmax_state(hwnd);
        let mut fl = SWP_MOVE | SWP_SIZE;
        if state & WS_MINIMIZED != 0 {
            fl |= SWP_MINIMIZE;
        } else if state & WS_MAXIMIZED != 0 {
            fl |= SWP_MAXIMIZE;
        }
        if self.is_frame(hwnd) {
            fl |= if self.focused_hwnd == hwnd { SWP_ACTIVATE } else { SWP_DEACTIVATE };
        }
        fl
    }

    /// Minimize, maximize or restore `frame` at once, without asking its
    /// client. Returns whether anything changed.
    pub fn set_minmax(&mut self, frame: u32, op: u32) -> bool {
        match self.begin_minmax(frame, op, None, None) {
            Some(target) => { self.finish_minmax(frame, op, target); true }
            None => false,
        }
    }
}

impl super::Loader {
    /// Minimize, maximize or restore `frame` (`op`) to `target`, prepared by
    /// `WindowManager::begin_minmax`: `WM_MINMAXFRAME` goes to its client
    /// first (a dialog's to its own procedure), which can stop the change
    /// by returning TRUE. A client without a window procedure is not
    /// asked. The API returns `ret`.
    pub(super) fn send_minmax(&self, frame: u32, op: u32, target: WinRect, ret: u32) -> ApiResult {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let client = wm.frame_msg_target(frame);
        let wnd_proc = wm.get_window(client).map_or(0, |w| w.pfn_wp);
        if wnd_proc != 0 {
            // Another thread's client is asked there (pm_send.rs).
            if super::interrupt::current_vcpu().is_some_and(|tid| wm.elsewhere(tid, client).is_some()) {
                drop(wm);
                let step = super::pm_send::minmax_step(wnd_proc, client, frame, op, target);
                return self.start_chain(super::pm_hook::CallChain::new(super::interrupt::current_vcpu().unwrap_or(0), vec![step], false,
                    super::pm_hook::ChainThen::MinMaxAsked { frame, op, target, ret }));
            }
            return ApiResult::MinMaxFrame { wnd_proc, client, frame, op, target, ret };
        }
        wm.finish_minmax(frame, op, target);
        ApiResult::Normal(ret)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Loader;
    use super::super::pm_win::tests::minmax_window;
    use super::*;

    const HMQ_CP: u32 = 437;

    /// A 640×480 standard frame at (100, 200) with min/max buttons and a
    /// sizing border, on a queue. Returns `(wm, frame, client)`.
    fn frame() -> (WindowManager, u32, u32) {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(HMQ_CP);
        let frame = wm.create_window("App".into(), 1, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let w = wm.get_window_mut(frame).unwrap();
        (w.x, w.y, w.cx, w.cy) = (100, 200, 640, 480);
        w.frame_flags = FCF_TITLEBAR | FCF_SIZEBORDER | FCF_MINBUTTON | FCF_MAXBUTTON;
        w.visible = true;
        wm.layout_frame(frame);
        wm.frame_surface(frame);
        (wm, frame, client)
    }

    fn rect(wm: &WindowManager, h: u32) -> WinRect {
        let w = wm.get_window(h).unwrap();
        WinRect { x: w.x, y: w.y, cx: w.cx, cy: w.cy }
    }

    /// The messages queued for `client`, removed from the queue.
    fn drain(wm: &WindowManager, client: u32) -> Vec<(u32, u32, u32)> {
        let mq = wm.get_mq(wm.find_hmq_for_hwnd(client).unwrap()).unwrap();
        let mut mq = mq.lock_or_recover();
        mq.messages.drain(..).filter(|m| m.hwnd == client).map(|m| (m.msg, m.mp1, m.mp2)).collect()
    }

    /// The picture kept for a window's way to its icon is the one the last
    /// composite showed, whatever changed since: not a surface enlarged or
    /// made again from the icon, which is blank (ADR-0216).
    #[test]
    fn the_picture_kept_of_a_minimized_window_is_the_last_one_shown() {
        for ops in [&[SWP_MINIMIZE, SWP_RESTORE, SWP_MINIMIZE][..], &[SWP_MAXIMIZE, SWP_MINIMIZE]] {
            let mut wm = WindowManager::new();
            let f = wm.create_window("Frame".to_string(), 0, 0);
            let c = wm.create_window("Client".to_string(), f, 0);
            wm.frame_to_client.insert(f, c);
            wm.get_window_mut(f).unwrap().visible = true;
            wm.keep_minimized = true;
            wm.surfaces.insert(f, std::sync::Arc::new(std::sync::Mutex::new(crate::gui::surface::Surface::new(200, 100))));
            for &op in ops {
                let (cx, cy) = match op { SWP_MINIMIZE => (96, 57), SWP_MAXIMIZE => (640, 480), _ => (200, 120) };
                wm.finish_minmax(f, op, WinRect { x: 0, y: 0, cx, cy });
            }
            let kept = wm.minimized_surfaces.get(&f).expect("a picture").lock_or_recover();
            assert_eq!((kept.width, kept.height), (200, 100), "{ops:x?}");
        }
    }

    #[test]
    fn state_flags_exclude_each_other() {
        assert_eq!(state_change(SWP_MINIMIZE | SWP_MOVE), Some(SWP_MINIMIZE));
        assert_eq!(state_change(SWP_RESTORE), Some(SWP_RESTORE));
        assert_eq!(state_change(SWP_MINIMIZE | SWP_MAXIMIZE), None);
        assert_eq!(state_change(SWP_MOVE | SWP_SIZE), None);
        assert_eq!(syscommand_state(SC_MAXIMIZE), Some(SWP_MAXIMIZE));
        assert_eq!(syscommand_state(SC_CLOSE), None);
    }

    #[test]
    fn maximize_covers_the_desktop_with_the_border_outside() {
        let (mut wm, frame, client) = frame();
        drain(&wm, client);
        let (dw, dh) = desktop_size();
        let b = CHROME_BORDER_W;
        let target = wm.begin_minmax(frame, SWP_MAXIMIZE, None, None).unwrap();
        assert_eq!(target, WinRect { x: -b, y: -b, cx: dw as i32 + 2 * b, cy: dh as i32 + 2 * b });
        // The window words are set before the change; the state is not.
        assert_eq!(wm.query_window_ushort(frame, QWS_XRESTORE), 100);
        assert_eq!(wm.query_window_ushort(frame, QWS_CYRESTORE), 480);
        assert_eq!(wm.minmax_state(frame), 0);
        wm.finish_minmax(frame, SWP_MAXIMIZE, target);
        assert_eq!(wm.minmax_state(frame), WS_MAXIMIZED);
        assert_eq!(rect(&wm, frame), target);
        let client_size = (target.cx, target.cy - chrome_title_height());
        assert_eq!((rect(&wm, client).cx, rect(&wm, client).cy), client_size);
        let size = |(cx, cy): (i32, i32)| cx as u32 | ((cy as u32) << 16);
        assert_eq!(drain(&wm, client), vec![(WM_SIZE, size((640, 460)), size(client_size)), (WM_PAINT, 0, 0)]);
        let s = wm.surfaces[&frame].lock_or_recover();
        assert_eq!((s.width as i32, s.height as i32), client_size);
        drop(s);
        // Maximizing again does nothing.
        assert_eq!(wm.begin_minmax(frame, SWP_MAXIMIZE, None, None), None);
    }

    #[test]
    fn restore_returns_to_the_remembered_position() {
        let (mut wm, frame, client) = frame();
        assert!(!wm.set_minmax(frame, SWP_RESTORE), "a normal frame is not restored");
        assert!(wm.set_minmax(frame, SWP_MAXIMIZE));
        drain(&wm, client);
        assert!(wm.set_minmax(frame, SWP_RESTORE));
        assert_eq!(wm.minmax_state(frame), 0);
        assert_eq!(rect(&wm, frame), WinRect { x: 100, y: 200, cx: 640, cy: 480 });
        assert_eq!(drain(&wm, client)[0].0, WM_SIZE);
    }

    #[test]
    fn restore_words_can_be_changed_and_moved_or_sized() {
        let (mut wm, frame, _) = frame();
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        // WinSetWindowUShort alters where the frame is restored to.
        wm.get_window_mut(frame).unwrap().window_ushort.insert(QWS_CXRESTORE, 300);
        wm.get_window_mut(frame).unwrap().window_ushort.insert(QWS_XRESTORE, (-20i16) as u16);
        let t = wm.begin_minmax(frame, SWP_RESTORE, None, None).unwrap();
        assert_eq!(t, WinRect { x: -20, y: 200, cx: 300, cy: 480 });
        // SWP_MOVE / SWP_SIZE win over the window words.
        let t = wm.begin_minmax(frame, SWP_RESTORE, Some((5, 6)), Some((70, 80))).unwrap();
        assert_eq!(t, WinRect { x: 5, y: 6, cx: 70, cy: 80 });
    }

    #[test]
    fn minimize_goes_to_the_first_free_icon_slot_and_remembers_it() {
        let (mut wm, frame, client) = frame();
        assert_eq!(wm.query_window_ushort(frame, QWS_XMINIMIZE), 0xFFFF, "never minimized");
        assert_eq!(wm.query_window_ushort(client, QWS_XMINIMIZE), 0, "not a frame");
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert_eq!(wm.minmax_state(frame), WS_MINIMIZED);
        let icon = WinRect { x: ICON_AREA_GAP, y: ICON_AREA_GAP, cx: MINIMIZED_CX, cy: MINIMIZED_CY };
        assert_eq!(rect(&wm, frame), icon);
        assert_eq!(wm.query_window_ushort(frame, QWS_XMINIMIZE), ICON_AREA_GAP as u16);
        assert!(!wm.set_minmax(frame, SWP_MINIMIZE), "already minimized");

        // A second frame takes the next slot.
        let f3 = {
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            let f3 = wm.create_window("App".into(), 1, hmq);
            let c3 = wm.create_window("App".into(), f3, hmq);
            wm.frame_to_client.insert(f3, c3);
            let w = wm.get_window_mut(f3).unwrap();
            (w.x, w.y, w.cx, w.cy) = (300, 300, 200, 200);
            f3
        };
        assert!(wm.set_minmax(f3, SWP_MINIMIZE));
        assert_eq!((rect(&wm, f3).x, rect(&wm, f3).y), (2 * ICON_AREA_GAP + MINIMIZED_CX, ICON_AREA_GAP));

        // Restored and minimized again: back to its own icon position, even
        // though the first slot is free now.
        assert!(wm.set_minmax(f3, SWP_RESTORE));
        assert_eq!(rect(&wm, f3), WinRect { x: 300, y: 300, cx: 200, cy: 200 });
        assert!(wm.set_minmax(frame, SWP_RESTORE));
        assert!(wm.set_minmax(f3, SWP_MINIMIZE));
        assert_eq!(rect(&wm, f3).x, 2 * ICON_AREA_GAP + MINIMIZED_CX);
        // An explicit position places the icon.
        assert!(wm.set_minmax(f3, SWP_RESTORE));
        assert_eq!(wm.begin_minmax(f3, SWP_MINIMIZE, Some((500, 9)), None).map(|r| (r.x, r.y)), Some((500, 9)));
    }

    /// ADR-0192: minimized icons start at the work area's bottom-left
    /// corner, so a Task Bar at the bottom does not hide them.
    #[test]
    fn a_frame_placed_before_the_work_area_moves_into_it() {
        let mut wm = WindowManager::new();
        let (dw, dh) = desktop_size();
        let whole = (0, 0, dw as i32, dh as i32);
        let hmq = wm.create_mq(437);
        let frame = wm.create_window("F".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("C".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let (x, y) = default_frame_pos(0, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY, whole);
        {
            let w = wm.get_window_mut(frame).unwrap();
            (w.x, w.y, w.cx, w.cy) = (x, y, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY);
        }
        // A Task Bar 28 pels high along the top.
        wm.session_work_area = Some((0, 28, dw, dh - 28));
        wm.place_default_frames_again();
        let w = wm.get_window(frame).unwrap();
        assert_eq!((w.x, w.y), default_frame_pos(0, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY, wm.work_area()));
        assert!(w.y + w.cy <= dh as i32 - 28, "below the bar");
        // A frame the program moved stays.
        let (mx, my) = (w.x + 5, w.y);
        wm.get_window_mut(frame).unwrap().x = mx;
        wm.place_default_frames_again();
        assert_eq!(wm.get_window(frame).map(|w| (w.x, w.y)), Some((mx, my)));
    }

    /// Round five S2: a resized session desktop gives programs its new
    /// screen size, and the Workplace desktop frame covers it, keeping the
    /// strip it left at its top; other frames stay where they are.
    #[test]
    fn the_desktop_frame_follows_the_session_desktop() {
        let (mut wm, other, _) = frame();
        let hmq = wm.create_mq(HMQ_CP);
        let desk = wm.create_window("Desk".into(), 1, hmq);
        let client = wm.create_window("DeskC".into(), desk, hmq);
        wm.frame_to_client.insert(desk, client);
        let (dw, dh) = desktop_size();
        {
            let w = wm.get_window_mut(desk).unwrap();
            (w.x, w.y, w.cx, w.cy) = (0, 0, dw as i32, dh as i32 - 28);
            w.visible = true;
        }
        wm.layout_frame(desk);
        wm.frame_surface(desk);
        wm.set_desktop_frame(desk);
        drain(&wm, client);
        wm.session_resized(1280, 900);
        assert_eq!(wm.screen_size(), (1280, 900));
        assert_eq!(wm.sys_value(SV_CXSCREEN), 1280);
        assert_eq!(wm.sys_value(SV_CYSCREEN), 900);
        let d = rect(&wm, desk);
        assert_eq!((d.x, d.y, d.cx, d.cy), (0, 0, 1280, 900 - 28), "the whole screen but its top strip");
        assert!(drain(&wm, client).iter().any(|m| m.0 == WM_SIZE), "its client is told");
        assert_eq!((rect(&wm, other).x, rect(&wm, other).y), (100, 200), "other frames stay");
    }

    #[test]
    fn minimized_icons_go_in_the_work_area() {
        let (mut wm, frame, _) = frame();
        let (_, dh) = desktop_size();
        // A 28-pel strip at the bottom (top-left origin: y 0, height dh - 28 is the area above it).
        wm.session_work_area = Some((0, 0, 1024, dh - 28));
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert_eq!((rect(&wm, frame).x, rect(&wm, frame).y), (ICON_AREA_GAP, 28 + ICON_AREA_GAP));
        // On the left: they move right.
        assert!(wm.set_minmax(frame, SWP_RESTORE));
        wm.session_work_area = Some((40, 0, 984, dh));
        let (x, y) = wm.icon_position(frame);
        assert_eq!((x, y), (40 + ICON_AREA_GAP, ICON_AREA_GAP));
    }

    /// Code review 2026-12-12: the Task Bar's strip goes with its frame,
    /// so an in-process desktop's work area is whole again.
    #[test]
    fn the_task_bars_strip_goes_with_its_frame() {
        let (mut wm, frame, _) = frame();
        let (dw, dh) = desktop_size();
        wm.set_taskbar_frame(frame);
        wm.taskbar_strip = Some((0, 28));
        assert_eq!(wm.work_area(), (0, 0, dw as i32, dh as i32 - 28));
        wm.destroy_window(frame);
        assert_eq!((wm.taskbar_frame, wm.taskbar_strip), (0, None));
        assert_eq!(wm.work_area(), (0, 0, dw as i32, dh as i32));
    }

    #[test]
    fn maximize_from_minimized_keeps_the_normal_position() {
        let (mut wm, frame, _) = frame();
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert!(wm.set_minmax(frame, SWP_MAXIMIZE));
        assert_eq!(wm.minmax_state(frame), WS_MAXIMIZED);
        assert!(wm.set_minmax(frame, SWP_RESTORE));
        assert_eq!(rect(&wm, frame), WinRect { x: 100, y: 200, cx: 640, cy: 480 });
    }

    #[test]
    fn minimizing_hides_owned_frames_until_restored() {
        let (mut wm, frame, client) = frame();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        let hidden_dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        let control = wm.create_window("WC_BUTTON".into(), client, hmq);
        for (h, visible) in [(dlg, true), (hidden_dlg, false), (control, true)] {
            let w = wm.get_window_mut(h).unwrap();
            w.owner = client;
            w.visible = visible;
        }
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert!(!wm.get_window(dlg).unwrap().visible);
        assert!(wm.get_window(control).unwrap().visible, "only frames are hidden");
        assert!(wm.set_minmax(frame, SWP_MAXIMIZE));
        assert!(wm.get_window(dlg).unwrap().visible, "shown again");
        assert!(!wm.get_window(hidden_dlg).unwrap().visible, "was hidden before");
    }

    #[test]
    fn only_standard_frames_change_state() {
        let (mut wm, _, client) = frame();
        assert_eq!(wm.begin_minmax(client, SWP_MAXIMIZE, None, None), None);
        assert_eq!(wm.begin_minmax(0xDEAD, SWP_MAXIMIZE, None, None), None);
    }

    #[test]
    fn minmax_buttons_enable_the_system_commands() {
        let (mut wm, frame, _) = frame();
        assert!(wm.has_minmax_buttons(frame));
        wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_MAXBUTTON;
        assert!(wm.has_minmax_buttons(frame));
        wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_SYSMENU;
        assert!(!wm.has_minmax_buttons(frame));
    }

    /// Another visible standard frame on `frame`'s queue, at the bottom of
    /// the Z-order. Returns `(frame, client)`.
    fn second_frame(wm: &mut WindowManager, frame: u32) -> (u32, u32) {
        let hmq = wm.find_hmq_for_hwnd(frame).unwrap();
        let f = wm.create_window("App".into(), 1, hmq);
        let c = wm.create_window("App".into(), f, hmq);
        wm.frame_to_client.insert(f, c);
        let w = wm.get_window_mut(f).unwrap();
        (w.x, w.y, w.cx, w.cy) = (10, 10, 200, 200);
        w.visible = true;
        wm.z_push_bottom(f);
        (f, c)
    }

    #[test]
    fn minimizing_the_active_frame_activates_the_next_one() {
        let (mut wm, frame, client) = frame();
        let (f2, _) = second_frame(&mut wm, frame);
        let (f3, _) = second_frame(&mut wm, frame);
        wm.z_push_top(frame);
        wm.focused_hwnd = frame;
        // Z-order bottom to top: f3, f2, frame. f2 is disabled, so f3 is next.
        wm.get_window_mut(f2).unwrap().style |= WS_DISABLED;
        drain(&wm, client);
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert_eq!(wm.focused_hwnd, f3);
        assert_eq!(wm.z_order.last(), Some(&f3), "raised");
        let c3 = wm.frame_to_client[&f3];
        let mq = wm.get_mq(wm.find_hmq_for_hwnd(client).unwrap()).unwrap();
        let acts: Vec<_> = mq.lock_or_recover().messages.iter().filter(|m| m.msg == WM_ACTIVATE)
            .map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(acts, vec![(client, 0, f3), (c3, 1, frame)], "deactivation first");
        // Minimizing a frame that is not active changes nothing.
        wm.get_window_mut(f2).unwrap().style &= !WS_DISABLED;
        assert!(wm.set_minmax(f2, SWP_MINIMIZE));
        assert_eq!(wm.focused_hwnd, f3);
        // The last frame that is not minimized stays active when minimized.
        assert!(wm.set_minmax(f3, SWP_MINIMIZE));
        assert_eq!(wm.focused_hwnd, f3);
    }

    /// ADR-0108: reports of the active frame are numbered; a frame
    /// activated again on purpose is a new report; a Deactivate answering
    /// an older report, or arriving before a claim was reported, is stale.
    #[test]
    fn reports_of_the_active_frame_and_stale_deactivations() {
        use crate::desktop::proto::Activation;
        let (mut wm, frame, client) = frame();
        wm.z_push_top(frame);
        wm.focused_hwnd = frame;
        assert!(wm.activation_changed());
        assert_eq!(wm.activation_report(), Activation { frame, seq: 1 });
        assert!(!wm.activation_changed());
        assert_eq!(wm.activation_report(), Activation { frame, seq: 1 }, "repeated, not renumbered");
        // Activated again before the server's Deactivate (for report 1)
        // was read: a claim, so that Deactivate is stale.
        assert!(wm.set_active_window(frame));
        assert!(wm.activation_changed(), "claimed");
        wm.deactivate_frame(frame, 0x20_1000, 1);
        assert_eq!(wm.focused_hwnd, frame, "stale before the claim is reported");
        assert_eq!(wm.activation_report(), Activation { frame, seq: 2 });
        wm.deactivate_frame(frame, 0x20_1000, 1);
        assert_eq!(wm.focused_hwnd, frame, "stale: it answers report 1");
        assert!(drain(&wm, client).iter().all(|m| m.0 != WM_ACTIVATE || m.1 != 0), "no WM_ACTIVATE FALSE");
        // The Deactivate for the newest report is taken.
        wm.deactivate_frame(frame, 0x20_1000, 2);
        assert_eq!(wm.focused_hwnd, 0);
        assert_eq!(drain(&wm, client), vec![(WM_ACTIVATE, 0, 0x20_1000)]);
        assert_eq!(wm.activation_report(), Activation { frame: 0, seq: 3 });
        // Numbers wrap around.
        wm.activation_sent.seq = u32::MAX;
        wm.claim_activation(frame);
        assert_eq!(wm.activation_report(), Activation { frame, seq: 0 });
    }

    /// Round seven P2: a dialog on the desktop is minimized, maximized and
    /// restored like a standard frame, and told of its own size.
    #[test]
    fn a_dialog_minimizes_maximizes_and_restores() {
        let (mut wm, _frame, client) = frame();
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        let w = wm.get_window_mut(dlg).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (50, 60, 200, 100, true);
        wm.frame_surface(dlg);
        assert_eq!(wm.frame_msg_target(dlg), dlg);
        let t = wm.begin_minmax(dlg, SWP_MINIMIZE, None, None).expect("a dialog can be minimized");
        wm.finish_minmax(dlg, SWP_MINIMIZE, t);
        let w = wm.get_window(dlg).unwrap();
        assert!(w.style & WS_MINIMIZED != 0);
        assert_eq!((w.cx, w.cy), (MINIMIZED_CX, MINIMIZED_CY));
        assert_eq!(wm.query_window_ushort(dlg, QWS_XRESTORE), 50);
        let sizes: Vec<_> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.hwnd == dlg && m.msg == WM_SIZE).map(|m| m.mp2).collect();
        assert_eq!(sizes, [pack_size((MINIMIZED_CX, MINIMIZED_CY))], "WM_SIZE to the dialog itself");
        assert!(wm.set_minmax(dlg, SWP_MAXIMIZE));
        assert!(wm.get_window(dlg).unwrap().style & WS_MAXIMIZED != 0);
        assert!(wm.set_minmax(dlg, SWP_RESTORE));
        let w = wm.get_window(dlg).unwrap();
        assert_eq!((w.x, w.y, w.cx, w.cy, w.style & (WS_MINIMIZED | WS_MAXIMIZED)), (50, 60, 200, 100, 0));
        // An embedded dialog is a child window: no state change.
        let inner = wm.create_window(WindowManager::DIALOG_CLASS.into(), client, hmq);
        assert_eq!(wm.begin_minmax(inner, SWP_MINIMIZE, None, None), None);
    }

    /// Round seven P2: `QWS_FLAGS` from the frame's state.
    #[test]
    fn qws_flags_follow_the_frames_state() {
        let (mut wm, frame, client) = frame();
        assert_eq!(wm.query_window_ushort(frame, QWS_FLAGS), 0);
        wm.focused_hwnd = frame;
        assert_eq!(wm.query_window_ushort(frame, QWS_FLAGS), FF_ACTIVE | FF_SELECTED);
        wm.frame_flash.set(frame, true);
        assert_eq!(wm.query_window_ushort(frame, QWS_FLAGS) & (FF_FLASHWINDOW | FF_FLASHHILITE), FF_FLASHWINDOW);
        wm.flash_frames();
        assert_eq!(wm.query_window_ushort(frame, QWS_FLAGS) & FF_FLASHHILITE, FF_FLASHHILITE, "the highlighted phase");
        wm.frame_flash.set(frame, false);
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        let w = wm.get_window_mut(dlg).unwrap();
        (w.owner, w.visible) = (frame, true);
        assert_eq!(wm.query_window_ushort(dlg, QWS_FLAGS), FF_DIALOGBOX);
        wm.get_window_mut(frame).unwrap().style |= WS_DISABLED;
        assert_eq!(wm.query_window_ushort(dlg, QWS_FLAGS), FF_DIALOGBOX | FF_OWNERDISABLED, "owner and dialog are siblings");
        wm.get_window_mut(frame).unwrap().style &= !WS_DISABLED;
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert_eq!(wm.query_window_ushort(dlg, QWS_FLAGS) & FF_OWNERHIDDEN, FF_OWNERHIDDEN, "hidden with its owner");
        wm.get_window_mut(dlg).unwrap().dialog_dismissed = true;
        assert_eq!(wm.query_window_ushort(dlg, QWS_FLAGS) & FF_DLGDISMISSED, FF_DLGDISMISSED);
        // Not a frame: an ordinary window word.
        assert_eq!(wm.query_window_ushort(client, QWS_FLAGS), 0);
    }

    /// Round seven P2: a child placed on top, at the bottom or behind a
    /// sibling (the end of `children` is the top).
    #[test]
    fn restack_child_orders_siblings() {
        let (mut wm, _frame, client) = frame();
        let [a, b, c] = ["A", "B", "C"].map(|n| wm.create_window(n.into(), client, 0));
        let order = |wm: &WindowManager| wm.get_window(client).unwrap().children.clone();
        assert_eq!(order(&wm), [a, b, c]);
        wm.restack_child(a, HWND_TOP);
        assert_eq!(order(&wm), [b, c, a]);
        wm.restack_child(a, HWND_BOTTOM);
        assert_eq!(order(&wm), [a, b, c]);
        wm.restack_child(c, a);
        assert_eq!(order(&wm), [c, a, b], "just below a");
        wm.restack_child(b, 0xDEAD);
        assert_eq!(order(&wm), [c, a, b], "behind no sibling: unchanged");
        wm.restack_child(b, b);
        assert_eq!(order(&wm), [c, a, b]);
    }

    /// Round seven P2: a disabled frame is not activated; a minimized one
    /// is, and takes the keyboard focus.
    #[test]
    fn set_active_window_on_disabled_and_minimized_frames() {
        let (mut wm, frame, client) = frame();
        let (f2, c2) = second_frame(&mut wm, frame);
        wm.focused_hwnd = f2;
        wm.get_window_mut(frame).unwrap().style |= WS_DISABLED;
        assert!(!wm.set_active_window(client), "disabled");
        assert_eq!(wm.focused_hwnd, f2);
        wm.get_window_mut(frame).unwrap().style &= !WS_DISABLED;
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        wm.set_focus(c2);
        assert!(wm.set_active_window(frame));
        assert_eq!((wm.focused_hwnd, wm.focus_hwnd), (frame, frame), "active, with the focus on the frame");
        // A dialog on the desktop can be activated too.
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        wm.get_window_mut(dlg).unwrap().visible = true;
        assert!(wm.set_active_window(dlg));
        assert_eq!(wm.focused_hwnd, dlg);
    }

    #[test]
    fn hiding_hides_owned_frames_and_passes_activation_on() {
        let (mut wm, frame, client) = frame();
        let (f2, _) = second_frame(&mut wm, frame);
        wm.z_push_top(frame);
        wm.focused_hwnd = frame;
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), 1, hmq);
        let w = wm.get_window_mut(dlg).unwrap();
        (w.owner, w.visible) = (client, true);
        assert!(wm.hide_frame(frame));
        assert!(!wm.get_window(dlg).unwrap().visible, "owned frame hidden with it");
        assert_eq!(wm.focused_hwnd, f2);
        assert!(!wm.hide_frame(frame), "already hidden");
        // Shown again: the owned frame comes back.
        wm.get_window_mut(frame).unwrap().visible = true;
        wm.frame_visibility_changed(frame);
        assert!(wm.get_window(dlg).unwrap().visible);
        // Hidden while minimized, then shown: still minimized, owned frame
        // stays hidden until restored.
        assert!(wm.set_minmax(frame, SWP_MINIMIZE));
        assert!(!wm.get_window(dlg).unwrap().visible);
        wm.hide_frame(frame);
        wm.get_window_mut(frame).unwrap().visible = true;
        wm.frame_visibility_changed(frame);
        assert!(!wm.get_window(dlg).unwrap().visible);
        assert!(wm.set_minmax(frame, SWP_RESTORE));
        assert!(wm.get_window(dlg).unwrap().visible);
    }

    #[test]
    fn query_swp_flags_report_state_and_activation() {
        let (mut wm, frame, client) = frame();
        wm.focused_hwnd = frame;
        assert_eq!(wm.query_swp_flags(frame), SWP_MOVE | SWP_SIZE | SWP_ACTIVATE);
        assert_eq!(wm.query_swp_flags(client), SWP_MOVE | SWP_SIZE);
        wm.set_minmax(frame, SWP_MINIMIZE);
        assert_eq!(wm.query_swp_flags(frame) & (SWP_MINIMIZE | SWP_MAXIMIZE), SWP_MINIMIZE);
        wm.set_minmax(frame, SWP_MAXIMIZE);
        assert_eq!(wm.query_swp_flags(frame) & (SWP_MINIMIZE | SWP_MAXIMIZE), SWP_MAXIMIZE);
        wm.focused_hwnd = 0;
        assert_eq!(wm.query_swp_flags(frame), SWP_MOVE | SWP_SIZE | SWP_MAXIMIZE | SWP_DEACTIVATE);
    }

    #[test]
    fn hide_button_counts_as_a_minmax_control() {
        let (mut wm, frame, _) = frame();
        wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_HIDEMAX;
        assert!(wm.has_minmax_buttons(frame));
        assert_eq!(FCF_HIDEMAX, FCF_HIDEBUTTON | FCF_MAXBUTTON);
        assert_eq!(pack_size((0x1_2345, -1)), 0xFFFF_2345);
    }

    #[test]
    fn minmax_swp_layout() {
        let t = WinRect { x: -2, y: 4, cx: 10, cy: 20 };
        assert_eq!(minmax_swp(7, SWP_MAXIMIZE, t),
                   [SWP_MAXIMIZE | SWP_MOVE | SWP_SIZE, 20, 10, 4, (-2i32) as u32, 0, 7, 0, 0]);
        assert_eq!(minmax_swp(7, 0, t).len() as u32 * 4, SWP_STRUCT_SIZE);
    }

    /// Switching to a minimized frame (the Window List, WinSwitchToProgram)
    /// restores it where it was (round four: it stayed minimized).
    #[test]
    fn switching_to_a_minimized_frame_restores_it() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, _client) = minmax_window(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let target = wm.begin_minmax(frame, SWP_MINIMIZE, None, None).unwrap();
        wm.finish_minmax(frame, SWP_MINIMIZE, target);
        assert_eq!(wm.minmax_state(frame), WS_MINIMIZED);
        assert!(wm.switch_to_frame(frame));
        assert_eq!(wm.minmax_state(frame), 0, "restored");
        let w = wm.get_window(frame).unwrap();
        assert_eq!((w.x, w.y, w.cx, w.cy), (50, 60, 640, 480), "where it was");
    }
}

#[cfg(test)]
mod post_tests {
    use super::super::Loader;
    use super::super::mutex_ext::MutexExt;
    use super::MAX_POSTED_MESSAGES;

    /// Code review 2026-12-03: a queue takes at most MAX_POSTED_MESSAGES
    /// posted messages, then posting fails.
    #[test]
    fn a_full_queue_refuses_posts() {
        let l = Loader::new_mock();
        let wm = l.shared.window_mgr.lock_or_recover();
        let mut wm = wm;
        let hmq = wm.create_mq(437);
        for _ in 0..MAX_POSTED_MESSAGES {
            assert!(wm.post_to_queue(hmq, 0, 0x1000, 0, 0));
        }
        assert!(!wm.post_to_queue(hmq, 0, 0x1000, 0, 0), "full");
        assert!(!wm.post_to_queue(0xDEAD, 0, 0x1000, 0, 0), "no such queue");
    }
}

