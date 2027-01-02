// SPDX-License-Identifier: GPL-3.0-or-later

//! Painting styles and painting control: class styles (`CS_SIZEREDRAW`,
//! `CS_SYNCPAINT`, `CS_CLIPCHILDREN` …), `WS_SYNCPAINT`,
//! `WM_ERASEBACKGROUND` and `WinLockWindowUpdate`.
//!
//! * **Class styles.** `CS_SYNCPAINT`, `CS_SAVEBITS`, `CS_PARENTCLIP`,
//!   `CS_CLIPSIBLINGS` and `CS_CLIPCHILDREN` have the values of the
//!   `WS_*` styles of the same names; a window of a class registered with
//!   them gets those window styles (the PM Reference, WinRegisterClass).
//!   `WS_CLIPCHILDREN` keeps an invalidated window's children valid
//!   (`pm_paint.rs`). `WS_CLIPSIBLINGS` clips what a window draws to its
//!   own rectangle less the visible siblings above it (later in its
//!   parent's children), `WS_CLIPCHILDREN` leaves its visible children out
//!   of what it draws; both are worked out at each drawing call, so a window
//!   that moves is followed (`WindowManager::style_clip`), and
//!   `WinGetClipPS` asks for its own choice of them. Without them a
//!   window draws unclipped, as before (ADR-0011: every window of a frame
//!   draws into the frame's one surface), which is also what
//!   `WS_PARENTCLIP` asks for (drawing may reach into the parent).
//!   `WS_SAVEBITS` changes nothing: Warpine composites frames itself, so
//!   there is nothing to save under a window.
//! * **`CS_SIZEREDRAW`**: a window whose class has it is invalidated as a
//!   whole whenever its size changes; any other window only gets what the
//!   new size uncovers (nothing when it shrinks) — its pels keep their
//!   place at the bottom left, as in PM. Built-in controls and dialogs
//!   repaint as a whole (unverified: which of PM's preregistered classes
//!   have the style).
//! * **`WS_SYNCPAINT`** (and `CS_SYNCPAINT`): PM sends `WM_PAINT` at once
//!   when such a window is invalidated. Warpine makes the call when the
//!   invalidating API returns to the window's thread, before its result
//!   reaches the caller — through the owner-call chain of `pm_owner.rs` —
//!   and keeps the queued `WM_PAINT`, which the window's `WinBeginPaint`
//!   withdraws.
//! * **`WM_ERASEBACKGROUND`**: when a standard frame repaints — it is
//!   invalidated, shown, or its client changes size — the frame sends its
//!   client `WM_ERASEBACKGROUND` (mp1 = a presentation space on the client,
//!   mp2 = the `RECTL` to erase, the client's update rectangle); TRUE has
//!   the frame fill the rectangle with `SYSCLR_WINDOW`, FALSE leaves it to
//!   the client (`WinDefWindowProc` returns FALSE). Like `WS_SYNCPAINT` it
//!   is made before the client's `WM_PAINT` is read, through the owner-call
//!   chain. Invalidating the client alone sends nothing, as in PM.
//! * **`WinLockWindowUpdate`** locks one window (or the desktop): drawing
//!   into its frame's surface is dropped until it is unlocked, then the
//!   frame (every frame for the desktop) is invalidated with its children
//!   so that what was not drawn is painted. Warpine locks the whole frame
//!   the window draws into — siblings and parent included — since windows
//!   share their frame's surface.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_owner::{OwnerCall, OwnerCallKind, OwnerSetup};
use super::pm_paint::rect_difference;
use super::pm_rect::Rectl;
use super::pm_types::{PsOrigin, WindowManager};
use super::{ApiResult, Loader, Painter};

// ── <pmwin.h> ────────────────────────────────────────────────────────────────

/// `mp1` = HPS, `mp2` = PRECTL; reply TRUE to have the frame erase.
pub const WM_ERASEBACKGROUND: u32 = 0x004f;

pub const WS_CLIPSIBLINGS: u32 = 0x1000_0000;

impl super::pm_types::WindowManager {
    /// What drawing on window `hwnd` is clipped to for its styles, or for
    /// what `WinGetClipPS` asked for (`asked`: its flags and its window), in
    /// its own coordinates: its rectangle less the visible windows left out.
    /// `None` where nothing is to be left out.
    ///
    /// `WS_CLIPSIBLINGS` leaves out the siblings above the window,
    /// `WS_CLIPCHILDREN` its children (not a standard frame's: its client
    /// and controls are the frame's own picture). The page of `WinGetClipPS`
    /// leaves room for how its window and flags go together; Warpine reads
    /// `PSF_CLIPUPWARDS` as the siblings above the window named and
    /// `PSF_CLIPDOWNWARDS` as those below it, `HWND_TOP` and `HWND_BOTTOM`
    /// as those above and below `hwnd` itself (unverified).
    pub fn style_clip(&self, hwnd: u32, asked: Option<(u32, u32)>) -> Option<crate::gui::region::Region> {
        use crate::gui::region::{RRect, Region, SetOp};
        let w = self.get_window(hwnd)?;
        let (fl, by) = asked.unwrap_or_else(|| {
            let siblings = if w.style & WS_CLIPSIBLINGS != 0 { PSF_CLIPUPWARDS } else { 0 };
            let own = w.style & WS_CLIPCHILDREN != 0 && !self.frame_to_client.contains_key(&hwnd);
            (siblings | if own { PSF_CLIPCHILDREN } else { 0 }, HWND_TOP)
        });
        let mut out: Vec<u32> = Vec::new();
        if fl & (PSF_CLIPSIBLINGS | PSF_CLIPUPWARDS | PSF_CLIPDOWNWARDS) != 0
            && let Some(parent) = self.get_window(w.parent) {
            // Lowest first: what is above a window stands behind it.
            let all = &parent.children;
            let named = if matches!(by, 0 | HWND_TOP | HWND_BOTTOM) { hwnd } else { by };
            let at = all.iter().position(|&c| c == named);
            if fl & PSF_CLIPSIBLINGS != 0 {
                out.extend(all);
            } else if let Some(at) = at {
                out.extend(if fl & PSF_CLIPUPWARDS != 0 && by != HWND_BOTTOM { &all[at + 1..] } else { &all[..at] });
            }
            out.retain(|&s| s != hwnd);
        }
        let place = |h: &u32, (ox, oy): (i32, i32)| {
            let o = self.get_window(*h).filter(|o| o.visible)?;
            let (x, y) = (o.x.saturating_sub(ox), o.y.saturating_sub(oy));
            Some(RRect::new(x, y, x.saturating_add(o.cx.max(0)), y.saturating_add(o.cy.max(0))))
        };
        let mut rects: Vec<RRect> = out.iter().filter_map(|h| place(h, (w.x, w.y))).collect();
        if fl & PSF_CLIPCHILDREN != 0 {
            rects.extend(w.children.iter().filter_map(|h| place(h, (0, 0))));
        } else if out.is_empty() && (fl == 0 || asked.is_some()) {
            return None;
        }
        let own = RRect::new(0, 0, w.cx.max(0), w.cy.max(0));
        rects.retain(|r| !r.is_empty() && r.x0 < own.x1 && r.x1 > 0 && r.y0 < own.y1 && r.y1 > 0);
        Region::combine(&Region::rect(own), &Region::from_rects(&rects)?, SetOp::Diff)
    }

    /// `hwnd`, a window drawn into its parent's picture (a frame or a dialog
    /// on the desktop is not), is no longer to be seen at `at` in its
    /// parent: what it covered is painted again, by the parent and by its
    /// other children.
    pub fn uncover(&mut self, parent: u32, at: Rectl) {
        if parent != 0 && parent != HWND_DESKTOP && parent != HWND_OBJECT && self.is_window_visible(parent) {
            self.invalidate(parent, Some(at), true);
        }
    }

    /// Where `hwnd` is seen in its parent's picture: its parent and its
    /// rectangle there, `None` for a frame, for a window on the desktop and
    /// for one that is not to be seen or whose picture stays when it goes
    /// (`WinEnableWindowUpdate(FALSE)`, by its page).
    pub fn seen_in_parent(&self, hwnd: u32) -> Option<(u32, Rectl)> {
        if self.is_frame_window(hwnd) || self.update_disabled.contains(&hwnd) || !self.is_window_visible(hwnd) { return None; }
        self.get_window(hwnd).filter(|w| w.parent != HWND_DESKTOP && w.parent != 0)
            .map(|w| (w.parent, Rectl::new(w.x, w.y, w.x + w.cx, w.y + w.cy)))
    }

    /// `WS_VISIBLE` as a program reads it: cleared too while the window's
    /// update is disabled, although what it drew before is still seen.
    pub fn ws_visible(&self, hwnd: u32) -> bool {
        self.get_window(hwnd).is_some_and(|w| w.visible) && !self.update_disabled.contains(&hwnd)
    }
}
#[cfg_attr(not(test), allow(dead_code))]
pub const WS_PARENTCLIP: u32 = 0x0800_0000;
#[cfg_attr(not(test), allow(dead_code))]
pub const WS_SAVEBITS: u32 = 0x0400_0000;
pub const WS_SYNCPAINT: u32 = 0x0200_0000;

/// Not a window style: the class's windows are told of moves (`WM_MOVE`,
/// `pm_place.rs`).
pub const CS_MOVENOTIFY: u32 = 0x0000_0001;
pub const CS_SIZEREDRAW: u32 = 0x0000_0004;
pub const CS_SYNCPAINT: u32 = 0x0200_0000;
pub const CS_SAVEBITS: u32 = 0x0400_0000;
pub const CS_PARENTCLIP: u32 = 0x0800_0000;
pub const CS_CLIPSIBLINGS: u32 = 0x1000_0000;
pub const CS_CLIPCHILDREN: u32 = 0x2000_0000;

/// The class styles that are window styles too.
const CS_WINDOW_STYLES: u32 = CS_SYNCPAINT | CS_SAVEBITS | CS_PARENTCLIP | CS_CLIPSIBLINGS | CS_CLIPCHILDREN;

/// Words of the `RECTL` passed with `WM_ERASEBACKGROUND`.
const RECTL_WORDS: usize = 4;

impl WindowManager {
    /// The window styles windows of class `class` get from its class style.
    pub fn class_window_style(&self, class: &str) -> u32 {
        self.get_class(class).map_or(0, |c| c.style & CS_WINDOW_STYLES)
    }

    /// Whether `hwnd` repaints as a whole when its size changes.
    pub(super) fn size_redraw(&self, hwnd: u32) -> bool {
        let Some(w) = self.get_window(hwnd) else { return false };
        w.pfn_wp == 0 || self.is_dialog(hwnd)
            || self.get_class(&w.class_name).is_some_and(|c| c.style & CS_SIZEREDRAW != 0)
    }

    /// `hwnd` has size `new` now, of which `kept` is valid: the rest is
    /// painted again. A frame's client also gets `WM_ERASEBACKGROUND` (the
    /// frame repaints).
    pub(super) fn invalidate_resized(&mut self, hwnd: u32, new: (i32, i32), kept: Rectl) {
        if kept.is_empty() {
            self.invalidate_window_only(hwnd);
        } else {
            for part in rect_difference(&Rectl::new(0, 0, new.0, new.1), &kept) {
                self.invalidate(hwnd, Some(part), false);
            }
        }
        let frame = self.client_to_frame(hwnd);
        if frame != hwnd && self.is_frame(frame) {
            self.queue_erase_background(hwnd);
        }
    }

    /// Have the frame of `client` send it `WM_ERASEBACKGROUND` before it
    /// paints.
    pub fn queue_erase_background(&mut self, client: u32) {
        if self.get_window(client).is_some_and(|w| w.pfn_wp != 0) {
            self.queue_owner_call(OwnerCall { control: client, kind: OwnerCallKind::EraseBackground });
        }
    }

    /// A `WS_SYNCPAINT` window `hwnd` with a window procedure was
    /// invalidated: have it paint before the invalidating API returns.
    pub fn queue_sync_paint(&mut self, hwnd: u32) {
        let sync = self.get_window(hwnd).is_some_and(|w| w.pfn_wp != 0 && w.style & WS_SYNCPAINT != 0);
        if sync {
            self.queue_owner_call(OwnerCall { control: hwnd, kind: OwnerCallKind::SyncPaint });
        }
    }

    /// Whether drawing into `frame`'s surface is suppressed by
    /// `WinLockWindowUpdate`.
    pub fn is_update_locked(&self, frame: u32) -> bool {
        match self.update_locked {
            0 => false,
            HWND_DESKTOP => true,
            locked => self.is_window(locked) && self.find_frame_for_hwnd(locked) == frame,
        }
    }

    /// Whether `hwnd` or one of its ancestors has its update disabled
    /// (`WinEnableWindowUpdate(FALSE)`, or an MLE's `MLM_DISABLEREFRESH`).
    pub fn is_update_disabled(&self, mut hwnd: u32) -> bool {
        if self.update_disabled.is_empty() && self.refresh_disabled.is_empty() { return false; }
        for _ in 0..MAX_ANCESTORS {
            if self.update_disabled.contains(&hwnd) || self.refresh_disabled.contains(&hwnd) { return true; }
            match self.get_window(hwnd) {
                Some(w) if w.parent != 0 && w.parent != hwnd => hwnd = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// End `WinLockWindowUpdate`'s lock and repaint what it held back.
    pub(super) fn unlock_updates(&mut self) {
        let was = std::mem::take(&mut self.update_locked);
        for frame in self.locked_frames(was) { self.invalidate(frame, None, true); }
        self.mark_all_dirty();
    }

    /// The frames to repaint when `locked` is unlocked.
    fn locked_frames(&self, locked: u32) -> Vec<u32> {
        match locked {
            0 => Vec::new(),
            HWND_DESKTOP => self.z_order.clone(),
            h if self.is_window(h) => vec![self.find_frame_for_hwnd(h)],
            _ => Vec::new(),
        }
    }
}

/// How far `is_update_disabled` walks up (a window tree is never deeper).
pub(super) const MAX_ANCESTORS: usize = 256;

impl Loader {
    /// WinEnableWindowUpdate(HWND hwnd, BOOL fEnable) -> BOOL: with FALSE,
    /// drawing into the window and its descendants is no longer
    /// presented, the window staying on the screen as it is; with TRUE it
    /// is again, without a redraw (the PM Reference: the application
    /// invalidates the window, or shows it with WinShowWindow, which
    /// `WindowManager::show_window` redraws then). `WS_VISIBLE` follows
    /// `enable` ([`WindowManager::ws_visible`]); a frame that was hidden is
    /// seen with TRUE already, as Warpine shows the frames whose bit is set.
    pub(super) fn win_enable_window_update(&self, tid: u32, hwnd: u32, enable: bool) -> ApiResult {
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0); };
        if wm.get_window(hwnd).is_none() { return ApiResult::Normal(1); }
        // "WM_SHOW is sent" if WS_VISIBLE changed.
        wm.placing(hwnd);
        if enable {
            wm.update_disabled.remove(&hwnd);
            if let Some(w) = wm.get_window_mut(hwnd) { w.visible = true; }
        } else {
            wm.update_disabled.insert(hwnd);
        }
        wm.place_waits(tid);
        ApiResult::Normal(1)
    }

    /// WinLockWindowUpdate(HWND hwndDesktop, HWND hwndLockUpdate) -> BOOL:
    /// lock `lock` (NULLHANDLE unlocks). FALSE while another window is
    /// locked (unverified: whether PM sets an error).
    pub(super) fn win_lock_window_update(&self, tid: u32, desktop: u32, lock: u32) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        let wm = if lock != 0 && lock != HWND_DESKTOP { self.checked_hwnd(tid, lock, false) }
                 else { Some(self.shared.window_mgr.lock_or_recover()) };
        let Some(mut wm) = wm else { return ApiResult::Normal(0) };
        let current = wm.update_locked;
        let current = if current == HWND_DESKTOP || wm.is_window(current) { current } else { 0 };
        if lock != 0 && current != 0 && current != lock {
            return ApiResult::Normal(0);
        }
        if lock == 0 { wm.unlock_updates(); } else { (wm.update_locked, wm.update_locker) = (lock, tid); }
        ApiResult::Normal(1)
    }

    /// `WM_ERASEBACKGROUND` to `client` with a presentation space on it and
    /// its update rectangle; skipped when it has nothing to paint any more.
    pub(super) fn erase_background_setup(&self, client: u32) -> OwnerSetup {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(client) else { return OwnerSetup::Skip };
        let (wnd_proc, update) = (w.pfn_wp, super::pm_paint::bounds_of(&w.update));
        if wnd_proc == 0 || update.is_empty() {
            return OwnerSetup::Skip;
        }
        let hps = wm.create_ps(client);
        if let Some(ps) = wm.ps_map.get_mut(&hps) {
            ps.origin = PsOrigin::Cached;
        }
        let block = vec![update.x_left as u32, update.y_bottom as u32, update.x_right as u32, update.y_top as u32];
        OwnerSetup::Call { wnd_proc, owner: client, msg: WM_ERASEBACKGROUND, mp1: hps, mp2: 0, block, hps }
    }

    /// `WM_ERASEBACKGROUND` returned `result`: TRUE fills the rectangle (as
    /// the client may have changed it, within the client) with
    /// `SYSCLR_WINDOW`. The presentation space goes.
    pub(super) fn erase_background_finish(&self, client: u32, hps: u32, result: u32, block: &[u32]) {
        let (frame, origin, size, color) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if hps != 0 { wm.remove_ps(hps); }
            let (ax, ay, cx, cy) = wm.get_abs_rect_in_frame(client);
            // The client's background colour (ADR-0208), else SYSCLR_WINDOW.
            let color = wm.pres_color(client, super::pm_presparam::PP_BACKGROUNDCOLOR, false)
                .unwrap_or_else(|| wm.sys_colors.get(SYSCLR_WINDOW).unwrap_or(super::CONTROL_FIELD_COLOR));
            (wm.find_frame_for_hwnd(client), (ax, ay), (cx, cy), color)
        };
        if result == 0 || block.len() < RECTL_WORDS {
            return;
        }
        let r = Rectl::new(block[0] as i32, block[1] as i32, block[2] as i32, block[3] as i32);
        let Some(r) = r.intersect(&Rectl::new(0, 0, size.0, size.1)) else { return };
        if r.is_empty() { return; }
        let p = Painter::new(self, frame, client);
        self.fill_background(&p, client,
            (origin.0 + r.x_left, origin.1 + r.y_bottom, origin.0 + r.x_right - 1, origin.1 + r.y_top - 1), color, false);
    }

    /// `WM_PAINT` sent to `WS_SYNCPAINT` window `hwnd` while it has
    /// something to paint.
    pub(super) fn sync_paint_setup(&self, hwnd: u32) -> OwnerSetup {
        let wm = self.shared.window_mgr.lock_or_recover();
        match wm.get_window(hwnd) {
            Some(w) if w.pfn_wp != 0 && !w.update.is_empty() => OwnerSetup::Call {
                wnd_proc: w.pfn_wp, owner: hwnd, msg: WM_PAINT, mp1: 0, mp2: 0, block: Vec::new(), hps: 0,
            },
            _ => OwnerSetup::Skip,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_types::OS2Message;
    use super::super::vm_backend::mock::MockVcpu;
    use crate::gui::surface::DrawOp;

    const ORD_WIN_CREATE_MSG_QUEUE: u32 = 716;
    const ORD_WIN_LOCK_WINDOW_UPDATE: u32 = 784;
    const ORD_WIN_INVALIDATE_RECT: u32 = 765;
    const PROC: u32 = 0x5000;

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

    /// A queue and a 200×100 standard frame with a client of class `class`
    /// (procedure `PROC`), registered with `class_style`.
    fn setup(class_style: u32) -> (Loader, u32, u32, u32) {
        let loader = Loader::new_mock();
        let hmq = call(&loader, ORD_WIN_CREATE_MSG_QUEUE, &[0, 0]);
        let (frame, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.register_class("App".into(), PROC, class_style);
            let frame = wm.create_window("App".into(), 0, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (200, 100, true);
            }
            (frame, client)
        };
        (loader, hmq, frame, client)
    }

    fn clear(loader: &Loader, hmq: u32, client: u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.begin_paint(client);
        wm.owner_calls.clear();
        wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
    }

    fn update(loader: &Loader, hwnd: u32) -> Rectl {
        loader.shared.window_mgr.lock_or_recover().update_rect(hwnd)
    }

    fn calls(loader: &Loader) -> Vec<OwnerCall> {
        loader.shared.window_mgr.lock_or_recover().owner_calls.iter().copied().collect()
    }

    #[test]
    fn class_styles_become_window_styles() {
        let (loader, ..) = setup(CS_SIZEREDRAW | CS_SYNCPAINT | CS_CLIPCHILDREN | CS_MOVENOTIFY);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.class_window_style("App"), WS_SYNCPAINT | WS_CLIPCHILDREN);
        assert_eq!(wm.class_window_style("Unknown"), 0);
        drop(wm);
        for (class, window) in [(CS_CLIPSIBLINGS, WS_CLIPSIBLINGS), (CS_PARENTCLIP, WS_PARENTCLIP), (CS_SAVEBITS, WS_SAVEBITS)] {
            assert_eq!(setup(class).0.shared.window_mgr.lock_or_recover().class_window_style("App"), window);
        }
        // WS_CLIPSIBLINGS: a child is clipped to itself less the visible
        // sibling above it.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let parent = wm.create_window("App".into(), 1, 0);
            let low = wm.create_window("App".into(), parent, 0);
            let high = wm.create_window("App".into(), parent, 0);
            for (h, x, y) in [(low, 0, 0), (high, 50, 50)] {
                let w = wm.get_window_mut(h).unwrap();
                (w.x, w.y, w.cx, w.cy, w.visible) = (x, y, 100, 100, true);
            }
            assert!(wm.style_clip(low, None).is_none(), "no WS_CLIPSIBLINGS: unclipped");
            wm.get_window_mut(low).unwrap().style |= WS_CLIPSIBLINGS;
            let clip = wm.style_clip(low, None).unwrap();
            assert!(clip.contains(10, 10) && !clip.contains(60, 60), "the sibling's part left out");
            assert!(!clip.contains(120, 10), "its own rectangle only");
            wm.get_window_mut(high).unwrap().visible = false;
            assert!(wm.style_clip(low, None).unwrap().contains(60, 60), "a hidden sibling clips nothing");
            wm.get_window_mut(high).unwrap().style |= WS_CLIPSIBLINGS;
            assert!(wm.style_clip(high, None).unwrap().contains(60, 60), "the top sibling: none above it");
        }
    }

    #[test]
    fn size_redraw_invalidates_all_or_only_the_uncovered_part() {
        for (style, grown, shrunk) in [
            (CS_SIZEREDRAW, Rectl::new(0, 0, 300, 100), Rectl::new(0, 0, 150, 100)),
            (0, Rectl::new(200, 0, 300, 100), Rectl::new(0, 0, 0, 0)),
        ] {
            let (loader, hmq, _frame, client) = setup(style);
            let resize = |old: (i32, i32), new: (i32, i32)| {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                wm.get_window_mut(client).unwrap().cx = new.0;
                let kept = wm.kept_by(client, old, new, None);
                wm.resized(client, old, new, kept);
            };
            clear(&loader, hmq, client);
            resize((200, 100), (300, 100));
            assert_eq!(update(&loader, client), grown, "style {style:#x}: grown");
            clear(&loader, hmq, client);
            resize((300, 100), (150, 100));
            let r = update(&loader, client);
            assert!(r.is_empty() == shrunk.is_empty() && (r.is_empty() || r == shrunk), "style {style:#x}: shrunk {r:?}");
        }
    }

    #[test]
    fn a_frame_repaint_erases_the_clients_background_first() {
        let (loader, hmq, frame, client) = setup(0);
        clear(&loader, hmq, client);
        // Invalidating the client alone sends nothing.
        assert_eq!(call(&loader, ORD_WIN_INVALIDATE_RECT, &[client, 0, 0]), 1);
        assert!(calls(&loader).is_empty());
        assert_eq!(call(&loader, ORD_WIN_INVALIDATE_RECT, &[frame, 0, 0]), 1);
        assert_eq!(calls(&loader), vec![OwnerCall { control: client, kind: OwnerCallKind::EraseBackground }]);
        let setup = loader.erase_background_setup(client);
        let OwnerSetup::Call { wnd_proc, owner, msg, mp1, block, hps, .. } = setup else { panic!("{setup:?}") };
        assert_eq!((wnd_proc, owner, msg, mp1 == hps, block), (PROC, client, WM_ERASEBACKGROUND, true, vec![0, 0, 200, 100]));
        assert!(loader.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps));
        // TRUE: the frame fills the rectangle with SYSCLR_WINDOW.
        loader.erase_background_finish(client, hps, 1, &[10, 10, 20, 30]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.ps_map.contains_key(&hps));
        let s = wm.surfaces.get(&frame).unwrap().clone();
        let color = wm.sys_colors.get(SYSCLR_WINDOW).unwrap();
        drop(wm);
        let s = s.lock_or_recover();
        assert_eq!((s.pel(10, 10), s.pel(19, 29)), (Some(color), Some(color)));
        drop(s);
        // Nothing left to paint: no call.
        clear(&loader, hmq, client);
        assert_eq!(loader.erase_background_setup(client), OwnerSetup::Skip);
    }

    #[test]
    fn erase_false_leaves_the_pels() {
        let (loader, hmq, frame, client) = setup(0);
        clear(&loader, hmq, client);
        loader.draw_to(super::super::pm_types::DrawTarget::Frame(frame), DrawOp::Box { x1: 0, y1: 0, x2: 199, y2: 99, color: 0x123456, fill: true,
                                         mix: crate::gui::Mix::Overpaint });
        loader.erase_background_finish(client, 0, 0, &[0, 0, 200, 100]);
        let s = loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
        assert_eq!(s.lock_or_recover().pel(5, 5), Some(0x123456));
    }

    #[test]
    fn sync_paint_windows_paint_before_the_api_returns() {
        let (loader, hmq, _frame, client) = setup(CS_SYNCPAINT);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let style = wm.class_window_style("App");
            wm.get_window_mut(client).unwrap().style |= style;
        }
        clear(&loader, hmq, client);
        assert_eq!(call(&loader, ORD_WIN_INVALIDATE_RECT, &[client, 0, 0]), 1);
        assert_eq!(calls(&loader), vec![OwnerCall { control: client, kind: OwnerCallKind::SyncPaint }]);
        let OwnerSetup::Call { msg, owner, .. } = loader.sync_paint_setup(client) else { panic!() };
        assert_eq!((msg, owner), (WM_PAINT, client));
        // The queued WM_PAINT stays until the window paints.
        let wm = loader.shared.window_mgr.lock_or_recover();
        let queued: Vec<OS2Message> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter().cloned().collect();
        assert!(queued.iter().any(|m| m.msg == WM_PAINT && m.hwnd == client));
        drop(wm);
        clear(&loader, hmq, client);
        assert_eq!(loader.sync_paint_setup(client), OwnerSetup::Skip);
    }

    #[test]
    fn locked_windows_draw_nothing_until_unlocked() {
        let (loader, hmq, frame, client) = setup(0);
        let other = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let f2 = wm.create_window("App".into(), 0, hmq);
            let c2 = wm.create_window("App".into(), f2, hmq);
            wm.frame_to_client.insert(f2, c2);
            f2
        };
        clear(&loader, hmq, client);
        let fill = |f: u32, color: u32| loader.draw_to(super::super::pm_types::DrawTarget::Frame(f), DrawOp::Box { x1: 0, y1: 0, x2: 9, y2: 9, color,
                                                                    fill: true, mix: crate::gui::Mix::Overpaint });
        fill(frame, 0x0000FF);
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, client]), 1);
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, other]), 0, "one lock at a time");
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, client]), 1, "locking it again");
        fill(frame, 0xFF0000);
        let pel = |f: u32| loader.shared.window_mgr.lock_or_recover().surfaces.get(&f).unwrap().lock_or_recover().pel(1, 1);
        assert_eq!(pel(frame), Some(0x0000FF), "drawing dropped while locked");
        fill(other, 0x00FF00);
        assert_eq!(pel(other), Some(0x00FF00), "other frames draw");
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, 0]), 1);
        assert_eq!(update(&loader, client), Rectl::new(0, 0, 200, 100), "unlocked: repainted");
        fill(frame, 0xFF0000);
        assert_eq!(pel(frame), Some(0xFF0000));
        // The desktop locks every frame.
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, HWND_DESKTOP]), 1);
        fill(other, 0x111111);
        assert_eq!(pel(other), Some(0x00FF00));
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, 0]), 1);
        assert_eq!(call(&loader, ORD_WIN_LOCK_WINDOW_UPDATE, &[HWND_DESKTOP, 0xBAD]), 0);
    }

    /// WinEnableWindowUpdate(FALSE): drawing into the window is not
    /// presented, what it showed stays; TRUE presents drawing again.
    #[test]
    fn enable_window_update_suppresses_and_restores_drawing() {
        use super::super::pm_region::testing::*;
        const ENABLE_UPDATE: u32 = 736;
        const SET_COLOR: u32 = 517;
        const BOX: u32 = 356;
        let (l, hwnd, hps) = setup();
        let fill = |color: u32| {
            gpi(&l, SET_COLOR, &[hps, color]);
            move_to(&l, hps, (0, 0));
            put_points(&l, 0x1E00, &[(20, 20)]);
            gpi(&l, BOX, &[hps, DRO_FILL, 0x1E00, 0, 0]);
        };
        fill(CLR_RED);
        assert_eq!(pel(&l, hps, 10, 10), CLR_RED);
        assert_eq!(win(&l, ENABLE_UPDATE, &[hwnd, 0]), 1);
        fill(CLR_BLUE);
        assert_eq!(pel(&l, hps, 10, 10), CLR_RED, "disabled: the window keeps what it showed");
        assert_eq!(win(&l, ENABLE_UPDATE, &[hwnd, 1]), 1);
        fill(CLR_BLUE);
        assert_eq!(pel(&l, hps, 10, 10), CLR_BLUE, "enabled again");
        assert_eq!(win(&l, ENABLE_UPDATE, &[0xDEAD, 0]), 0, "no such window");
    }
}
