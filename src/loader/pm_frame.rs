// SPDX-License-Identifier: GPL-3.0-or-later

//! Frame controls and frame formatting: `WinCreateFrameControls`,
//! `WinCalcFrameRect`, the default frame handling of `WM_FORMATFRAME` /
//! `WM_QUERYFRAMECTLCOUNT` / `WM_CALCFRAMERECT`, `WinFlashWindow`,
//! `WinSetWindowPos` and `WinSetMultWindowPos`.
//!
//! Behaviour follows the PM Reference pages of the calls and messages and
//! the `<pmwin.h>` structures (`FRAMECDATA`, `SWP`):
//! - `WinCreateFrameControls` adds the frame controls named by
//!   `FRAMECDATA.flCreateFlags` to a frame window; `hmodResources` /
//!   `idResources` name its menu (`FCF_MENU`) and accelerator table
//!   (`FCF_ACCELTABLE`), `pszTitle` its title.
//! - `WinCalcFrameRect` with `fClient` TRUE turns a frame rectangle into
//!   its client rectangle, with FALSE a client rectangle into the frame
//!   rectangle; it fails when the result is empty.
//! - `WM_FORMATFRAME` (mp1 = `SWP` array, mp2 = client `RECTL`) fills in
//!   the positions of the frame controls and the client and returns their
//!   count; `WM_QUERYFRAMECTLCOUNT` returns how many `SWP`s that needs.
//! - `WinFlashWindow` starts or stops flashing a frame's title bar.
//! - `WinSetMultWindowPos` applies an array of `SWP`s.
//!
//! Warpine's frame model: the title bar and the menu bar sit above the
//! client, which reaches the frame's left, right and bottom edges (the
//! border is drawn over the client's edge). Frame scroll bars
//! (`FID_VERTSCROLL` / `FID_HORZSCROLL`) lie inside the border, along the
//! right and the bottom, and the client is what is left. Across, the
//! frame's children are placed in the frame's surface, which the
//! compositor draws from inside the left border: x = 0 is the first column
//! inside it (the client's and the bars' left edge); up, the surface
//! reaches the frame's bottom edge.
//!
//! The title bar, system menu and minimize / maximize buttons (ADR-0142)
//! are windows that decide which chrome there is, while the compositor
//! keeps drawing it from `frame_flags`: `FID_TITLEBAR` (`WC_TITLEBAR`;
//! its text is the frame's, `TBM_SETHILITE` / `TBM_QUERYHILITE` its
//! highlight), `FID_SYSMENU` and `FID_MINMAX` (`#Menu`s, not shown: the
//! system commands, and `SC_MINIMIZE` / `SC_MAXIMIZE` / `SC_HIDE` for the
//! buttons) are made with the frame from its `FCF_*` flags; a program may
//! destroy one, or make one, and send `WM_UPDATEFRAME`: the flags it names
//! are taken again from the controls the frame then has.
//!
//! Unverified (the references are silent; Warpine's own choices):
//! - `WM_QUERYFRAMECTLCOUNT` counts the client with the frame-control
//!   windows (the `SWP` array of `WM_FORMATFRAME` holds the client too);
//!   `WM_FORMATFRAME` lists the menu, the vertical and the horizontal
//!   scroll bar, then the client, with `SWP_SIZE | SWP_MOVE`.
//! - Warpine's frame layout does not send `WM_QUERYFRAMECTLCOUNT` /
//!   `WM_FORMATFRAME` / `WM_CALCFRAMERECT` to a subclassed frame
//!   procedure; the messages are answered when an application sends them.
//! - Frame scroll bars are `FRAME_SCROLLBAR_W` pels thick (`SV_CXVSCROLL` /
//!   `SV_CYHSCROLL`). They take the pointer like any scroll bar
//!   (`WindowManager::control_at` hits the frame's built-in children), and
//!   their `WM_VSCROLL` / `WM_HSCROLL` go to the client, as the frame
//!   procedure passes them on; the client draws at its place above a
//!   horizontal bar (`DrawTarget::Client`).
//! - A `FRAMECDATA` whose `cb` is less than its size fails
//!   (`PMERR_PARAMETER_OUT_OF_RANGE`).
//! - `WinFlashWindow` flashes by drawing the title bar active and inactive
//!   in turn at the cursor rate (`SV_CURSORRATE`); its first five
//!   flashes sound the alarm (`FlashState::take_alarms`, the renderer).
//! - An `SWP` of `WinSetMultWindowPos` that minimizes, maximizes or
//!   restores a frame does so without sending `WM_MINMAXFRAME`; any
//!   invalid window handle fails the call before a window is changed.

use super::guest_ptr::GuestPtr;
use std::collections::HashSet;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_minmax::WinRect;
use super::pm_rect::Rectl;
use super::pm_types::{MenuItem, WindowManager};
use super::{ApiResult, Loader};

/// Size of `FRAMECDATA` (`<pmwin.h>`, packed to 2) and the offsets of its
/// fields.
pub const FRAMECDATA_SIZE: u16 = 10;
const FRAMECDATA_FL_CREATE_FLAGS: u32 = 2;
const FRAMECDATA_HMOD_RESOURCES: u32 = 6;
const FRAMECDATA_ID_RESOURCES: u32 = 8;

/// Thickness of frame scroll bars (Warpine's own choice, the width of the
/// VIO window's scroll bars): `SV_CXVSCROLL` / `SV_CYHSCROLL`.
pub const FRAME_SCROLLBAR_W: i32 = 16;

/// Size of an `SWP` in guest memory and the offsets of its fields.
pub const SWP_SIZE_BYTES: u32 = 36;
const SWP_FL: u32 = 0;
const SWP_CY: u32 = 4;
const SWP_CX: u32 = 8;
const SWP_Y: u32 = 12;
const SWP_X: u32 = 16;
const SWP_HWND_INSERT_BEHIND: u32 = 20;
const SWP_HWND: u32 = 24;

/// At most this many `SWP`s are taken from one `WinSetMultWindowPos` call
/// (a bound on a guest-supplied count; far more windows than a process
/// could position at once).
pub const MAX_MULT_SWP: u32 = 4096;

/// Class name of frame windows created with `WinCreateWindow(WC_FRAME)`.
pub const FRAME_CLASS: &str = "WC_FRAME";

/// Bytes of the client `RECTL` before the `SWP` array of a `WM_FORMATFRAME`
/// owner call.
pub const FORMAT_RECTL_BYTES: u32 = 16;
/// The most `SWP`s a subclassed frame's `WM_FORMATFRAME` is given room for.
pub const MAX_FRAME_SWPS: u32 = 16;

/// What decides a frame's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FrameShape {
    pub cx: i32,
    pub cy: i32,
    /// Height of the title bar (0 without `FCF_TITLEBAR`).
    pub title_h: i32,
    /// Height of the menu bar (0 without a menu).
    pub menu_h: i32,
    /// Width of the border (`frame_border_width`).
    pub border: i32,
    pub vscroll: bool,
    pub hscroll: bool,
    /// The title bar's controls: the system menu, and the buttons left of
    /// the close button (the minimize or hide one, the maximize one).
    pub sysmenu: bool,
    pub min_slot: bool,
    pub max: bool,
}

/// Where a frame's controls and client go, in frame coordinates
/// (bottom-left origin).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameLayout {
    /// The title bar's controls, in the title bar (ADR-0142): the system
    /// menu, the title, the minimize / maximize control, as the compositor
    /// draws them.
    pub sysmenu: Option<WinRect>,
    pub title: Option<WinRect>,
    pub minmax: Option<WinRect>,
    pub menu: Option<WinRect>,
    pub vscroll: Option<WinRect>,
    pub hscroll: Option<WinRect>,
    pub client: WinRect,
    /// Size of the frame's drawing surface: the frame below its title bar
    /// and menu bar.
    pub surface: (i32, i32),
}

/// Lay out a frame of `shape`: the menu bar below the title bar, the
/// scroll bars inside the border along the right and the bottom, the
/// client in what is left (see the module comment).
pub fn format_frame(s: &FrameShape) -> FrameLayout {
    let below = (s.cy - s.title_h - s.menu_h).max(0);
    let menu = (s.menu_h > 0).then_some(WinRect { x: 0, y: below, cx: s.cx, cy: s.menu_h });
    let bar = FRAME_SCROLLBAR_W;
    let hbar_top = if s.hscroll { s.border + bar } else { 0 };
    // Across, the frame's children are placed in its surface, which starts
    // inside the left border (the compositor's `place_frame`): x = 0 is
    // the first column inside it, as for the client. Up, the surface
    // reaches the frame's bottom edge, so the bars sit above the border.
    let inner = (s.cx - 2 * s.border).max(0);
    let vscroll = s.vscroll.then(|| WinRect {
        x: (inner - bar).max(0),
        y: hbar_top.min(below),
        cx: bar.min(s.cx),
        cy: (below - hbar_top).max(0),
    });
    let hscroll = s.hscroll.then(|| WinRect {
        x: 0,
        y: s.border.min(below),
        cx: (inner - if s.vscroll { bar } else { 0 }).max(0),
        cy: bar.min(below),
    });
    let client_y = hbar_top.min(below);
    let client = WinRect {
        x: 0,
        y: client_y,
        cx: if s.vscroll { (inner - bar).max(0) } else { s.cx.max(0) },
        cy: below - client_y,
    };
    let (sysmenu, title, minmax) = title_controls(s);
    FrameLayout { sysmenu, title, minmax, menu, vscroll, hscroll, client, surface: (s.cx.max(0), below) }
}

/// The title bar's controls of a frame of `shape` (see [`FrameLayout`]),
/// across from the first column inside the left border as the other
/// controls are; none without a title bar. The close button right of the
/// minimize / maximize control is the compositor's own.
fn title_controls(s: &FrameShape) -> (Option<WinRect>, Option<WinRect>, Option<WinRect>) {
    if s.title_h <= 0 { return (None, None, None); }
    let y = s.cy - s.title_h;
    let at = |x0: i32, x1: i32| WinRect { x: x0 - s.border, y, cx: (x1 - x0).max(0), cy: s.title_h };
    let close_x0 = s.cx - CHROME_BTN_MARGIN - CHROME_BTN_W;
    let buttons = i32::from(s.min_slot) + i32::from(s.max);
    let mm_x1 = close_x0 - CHROME_BTN_GAP;
    let mm_x0 = mm_x1 - buttons * CHROME_BTN_W - (buttons - 1).max(0) * CHROME_BTN_GAP;
    let sys_x1 = SYSMENU_ICON_X + CHROME_BTN_W;
    let sysmenu = s.sysmenu.then(|| at(SYSMENU_ICON_X, sys_x1));
    let minmax = (buttons > 0).then(|| at(mm_x0, mm_x1));
    let title_x0 = if s.sysmenu { sys_x1 } else { 0 };
    let title_x1 = if buttons > 0 { mm_x0 } else { close_x0 };
    (sysmenu, Some(at(title_x0, title_x1.max(title_x0))), minmax)
}

/// What a frame of `shape` adds around its client on each side:
/// `(left, bottom, right, top)`.
fn frame_insets(s: &FrameShape) -> (i32, i32, i32, i32) {
    let bar = FRAME_SCROLLBAR_W;
    // The client ends where the vertical bar starts, in the surface that
    // starts inside the left border (see `format_frame`).
    let right = if s.vscroll { 2 * s.border + bar } else { 0 };
    let bottom = if s.hscroll { s.border + bar } else { 0 };
    (0, bottom, right, s.title_h + s.menu_h)
}

/// `WinCalcFrameRect` with `fClient` TRUE: the client rectangle of a
/// frame occupying `frame` (in any coordinate system).
pub fn client_rect_from_frame(frame: Rectl, s: &FrameShape) -> Rectl {
    let (l, b, r, t) = frame_insets(s);
    Rectl::new(frame.x_left.saturating_add(l), frame.y_bottom.saturating_add(b),
               frame.x_right.saturating_sub(r), frame.y_top.saturating_sub(t))
}

/// `WinCalcFrameRect` with `fClient` FALSE: the frame rectangle around a
/// client occupying `client`.
pub fn frame_rect_from_client(client: Rectl, s: &FrameShape) -> Rectl {
    let (l, b, r, t) = frame_insets(s);
    Rectl::new(client.x_left.saturating_sub(l), client.y_bottom.saturating_sub(b),
               client.x_right.saturating_add(r), client.y_top.saturating_add(t))
}

/// Frames whose title bars flash (`WinFlashWindow`).
#[derive(Debug, Default)]
pub struct FlashState {
    frames: HashSet<u32>,
    /// The flash phase: flashing title bars are drawn inverted while set.
    inverted: bool,
    /// Alarms still to sound for each flashing frame: "the alarm is
    /// sounded for the first five flashes" (the PM Reference).
    alarms_left: std::collections::HashMap<u32, u32>,
    /// Alarms due from the last flash steps, not yet sounded.
    alarms_due: u32,
}

/// How many flashes of a frame sound the alarm.
pub const FLASH_ALARMS: u32 = 5;

/// A title bar's highlight (`TBM_SETHILITE`), in its window words
/// (Warpine's private index): `HILITE_SET` with the highlight, and
/// whether the frame was active when it was set.
pub const TITLEBAR_HILITE_KEY: i32 = super::pm_menubar::PRIVATE_KEY_BASE - 20;
const HILITE_ON: u32 = 1;
const HILITE_WHEN_ACTIVE: u32 = 2;

impl WindowManager {
    /// Whether `frame`'s title bar is highlighted, the frame being `active`:
    /// the highlight `TBM_SETHILITE` gave its title bar while the frame's
    /// activation has not changed since (PM's activation sets it anew),
    /// else whether the frame is active.
    pub fn title_hilite(&self, frame: u32, active: bool) -> bool {
        let set = self.find_child_by_id(frame, FID_TITLEBAR).and_then(|t| self.get_window(t))
            .and_then(|t| t.control_state.get(&TITLEBAR_HILITE_KEY).copied());
        match set {
            Some(v) if (v & HILITE_WHEN_ACTIVE != 0) == active => v & HILITE_ON != 0,
            _ => active,
        }
    }

    /// `TBM_SETHILITE` on title bar `title` of `frame`, the frame being `active`.
    pub fn set_title_hilite(&mut self, title: u32, frame: u32, on: bool, active: bool) {
        if let Some(w) = self.get_window_mut(title) {
            w.control_state.insert(TITLEBAR_HILITE_KEY, (u32::from(on) * HILITE_ON) | (u32::from(active) * HILITE_WHEN_ACTIVE));
        }
        self.mark_dirty(frame);
    }
}

/// The `FS_*` border style of `FCF_*` flags `fl`, and back.
/// TODO(unverified): the pairing of the flags with the styles of the same name.
pub fn border_style(fl: u32) -> u32 {
    [(FCF_SIZEBORDER, FS_SIZEBORDER), (FCF_DLGBORDER, FS_DLGBORDER), (FCF_BORDER, FS_BORDER)]
        .iter().filter(|&&(f, _)| fl & f != 0).fold(0, |s, &(_, st)| s | st)
}
fn border_flags_of_style(style: u32) -> u32 {
    [(FCF_SIZEBORDER, FS_SIZEBORDER), (FCF_DLGBORDER, FS_DLGBORDER), (FCF_BORDER, FS_BORDER)]
        .iter().filter(|&&(_, st)| style & st != 0).fold(0, |f, &(fl, _)| f | fl)
}

/// The items of a frame's `FID_MINMAX` menu for flags `fl`: one per
/// button (`SC_HIDE` stands for the hide button, `SC_MINIMIZE` for the
/// minimize one; TODO(unverified): PM's menu also holds `SC_RESTORE`).
pub fn minmax_items(fl: u32) -> Vec<MenuItem> {
    let item = |id: u32| MenuItem { id: id as u16, style: MIS_TEXT | MIS_SYSCOMMAND, attr: 0, text: String::new(),
                                    children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 };
    let mut v = Vec::new();
    if fl & FCF_HIDEBUTTON != 0 { v.push(item(SC_HIDE)); }
    if fl & FCF_MINBUTTON != 0 { v.push(item(SC_MINIMIZE)); }
    if fl & FCF_MAXBUTTON != 0 { v.push(item(SC_MAXIMIZE)); }
    v
}

impl FlashState {
    /// Destroyed windows stop flashing (ADR-0191 rule 3).
    pub fn forget_windows(&mut self, doomed: &[u32]) {
        self.frames.retain(|f| !doomed.contains(f));
        self.alarms_left.retain(|f, _| !doomed.contains(f));
    }

    /// Start (`on`) or stop flashing `frame`.
    pub fn set(&mut self, frame: u32, on: bool) {
        if on {
            if self.frames.insert(frame) { self.alarms_left.insert(frame, FLASH_ALARMS); }
        } else {
            self.frames.remove(&frame);
            self.alarms_left.remove(&frame);
        }
    }

    /// The alarms due since the last call (`WinAlarm` sounds them).
    pub fn take_alarms(&mut self) -> u32 {
        std::mem::take(&mut self.alarms_due)
    }

    pub fn is_flashing(&self, frame: u32) -> bool {
        self.frames.contains(&frame)
    }

    /// Whether `frame` flashes and is in the inverted phase of its flash.
    pub fn highlighted(&self, frame: u32) -> bool {
        self.inverted && self.frames.contains(&frame)
    }

    /// Whether `frame`'s title bar is drawn active, given whether the
    /// frame is the active one: a flashing frame swaps the two in one
    /// phase of the flash.
    pub fn title_active(&self, frame: u32, active: bool) -> bool {
        active ^ (self.inverted && self.frames.contains(&frame))
    }
}

impl WindowManager {
    /// Whether `hwnd` is a frame window: a standard frame, a dialog, or a
    /// window of class `WC_FRAME`.
    pub fn is_frame_window(&self, hwnd: u32) -> bool {
        self.is_frame(hwnd) || self.get_window(hwnd).is_some_and(|w| w.class_name == FRAME_CLASS)
    }

    /// The frame-control child of `frame` with identity `id` (`FID_*`).
    fn frame_control(&self, frame: u32, id: u32) -> Option<u32> {
        self.find_child_by_id(frame, id)
    }

    /// What `frame`'s layout depends on, `None` for no window.
    pub fn frame_shape(&self, frame: u32) -> Option<FrameShape> {
        let w = self.get_window(frame)?;
        Some(FrameShape {
            cx: w.cx,
            cy: w.cy,
            title_h: self.frame_title_h(frame),
            menu_h: self.frame_menu_h(frame),
            border: frame_border_width(w.frame_flags),
            vscroll: self.frame_control(frame, FID_VERTSCROLL).is_some(),
            hscroll: self.frame_control(frame, FID_HORZSCROLL).is_some(),
            sysmenu: w.frame_flags & FCF_SYSMENU != 0,
            min_slot: w.frame_flags & (FCF_MINBUTTON | FCF_HIDEBUTTON) != 0,
            max: w.frame_flags & FCF_MAXBUTTON != 0,
        })
    }

    /// The frame-control windows of `frame` and its client with where they
    /// go, in `WM_FORMATFRAME` order: system menu, title bar, minimize /
    /// maximize control, menu, vertical scroll bar, horizontal scroll bar,
    /// client (TODO(unverified): the order).
    pub fn frame_control_places(&self, frame: u32) -> Vec<(u32, WinRect)> {
        let Some(shape) = self.frame_shape(frame) else { return Vec::new() };
        let layout = format_frame(&shape);
        let menu = self.get_window(frame).map_or(0, |w| w.menu_hwnd);
        let client = self.frame_to_client.get(&frame).copied()
            .or_else(|| self.frame_control(frame, FID_CLIENT));
        [
            (self.frame_control(frame, FID_SYSMENU), layout.sysmenu),
            (self.frame_control(frame, FID_TITLEBAR), layout.title),
            (self.frame_control(frame, FID_MINMAX), layout.minmax),
            (Some(menu).filter(|&h| h != 0), layout.menu),
            (self.frame_control(frame, FID_VERTSCROLL), layout.vscroll),
            (self.frame_control(frame, FID_HORZSCROLL), layout.hscroll),
            (client, Some(layout.client)),
        ].into_iter().filter_map(|(h, r)| Some((h?, r?))).collect()
    }

    /// Place the frame scroll bars and title-bar controls of `frame` (its
    /// menu and client are placed by `layout_frame`).
    pub(super) fn place_frame_scroll_bars(&mut self, frame: u32, layout: &FrameLayout) {
        for (id, place) in [(FID_VERTSCROLL, layout.vscroll), (FID_HORZSCROLL, layout.hscroll), (FID_SYSMENU, layout.sysmenu),
                            (FID_TITLEBAR, layout.title), (FID_MINMAX, layout.minmax)] {
            let (Some(h), Some(r)) = (self.frame_control(frame, id), place) else { continue };
            if let Some(w) = self.get_window_mut(h) {
                (w.x, w.y, w.cx, w.cy) = (r.x, r.y, r.cx, r.cy);
            }
        }
    }

    /// One step of the title-bar flash (`WinFlashWindow`): switch the
    /// phase and have the flashing frames redrawn. Frames that no longer
    /// exist stop flashing. Returns whether any frame flashes.
    pub fn flash_frames(&mut self) -> bool {
        let gone: Vec<u32> = self.frame_flash.frames.iter().copied()
            .filter(|&h| self.get_window(h).is_none()).collect();
        for h in gone {
            self.frame_flash.frames.remove(&h);
            self.frame_flash.alarms_left.remove(&h);
        }
        self.frame_flash.inverted = !self.frame_flash.inverted;
        // A flash begins as the title bar turns: its alarm, while any is
        // left for the frame (one sound a step, however many frames).
        if self.frame_flash.inverted {
            let mut due = false;
            for left in self.frame_flash.alarms_left.values_mut().filter(|n| **n > 0) {
                *left -= 1;
                due = true;
            }
            self.frame_flash.alarms_due += u32::from(due);
        }
        let frames: Vec<u32> = self.frame_flash.frames.iter().copied().collect();
        for &h in &frames { self.mark_dirty(h); }
        !frames.is_empty()
    }
}

/// An `SWP` read from guest memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Swp {
    pub fl: u32,
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub behind: u32,
    pub hwnd: u32,
}

/// What Warpine loaded for a frame of the program's: the accelerator table
/// `FCF_ACCELTABLE` names and the icon `FCF_ICON` names; 0 for none. The
/// program never made them, so nobody but the frame's end frees them.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct FrameResources {
    pub accel: u32,
    pub icon: u32,
}

impl WindowManager {
    /// `frame` has `accel` and `icon` of its own from now on; those it had
    /// before go.
    pub(super) fn keep_frame_resources(&mut self, frame: u32, accel: Option<u32>, icon: Option<u32>) {
        let had = self.frame_resources.get(&frame).copied().unwrap_or_default();
        let new = FrameResources { accel: accel.unwrap_or(had.accel), icon: icon.unwrap_or(had.icon) };
        if new == FrameResources::default() { return; }
        self.frame_resources.insert(frame, new);
        self.free_frame_resources(FrameResources {
            accel: if new.accel == had.accel { 0 } else { had.accel },
            icon: if new.icon == had.icon { 0 } else { had.icon },
        });
    }

    /// Free what a frame that is gone had. A table the program has set
    /// elsewhere meanwhile (`WinQueryAccelTable`, `WinSetAccelTable`) stays.
    pub(super) fn free_frame_resources(&mut self, r: FrameResources) {
        let used = self.window_accel.values().chain(self.queue_accel.values()).any(|&h| h == r.accel);
        if r.accel != 0 && !used { self.destroy_accel_table(r.accel); }
        if r.icon != 0 { self.pending_pointer_frees.push(r.icon); }
    }
}

impl Loader {
    /// Read `SWP` number `i` of the array at `pswp`.
    fn read_swp(&self, pswp: GuestPtr, i: u32) -> Option<Swp> {
        let base = pswp.checked_add(u64::from(i.checked_mul(SWP_SIZE_BYTES)?))?;
        let at = |off: u32| self.u32_at(base, u64::from(off));
        Some(Swp {
            fl: at(SWP_FL)?,
            cy: at(SWP_CY)? as i32,
            cx: at(SWP_CX)? as i32,
            y: at(SWP_Y)? as i32,
            x: at(SWP_X)? as i32,
            behind: at(SWP_HWND_INSERT_BEHIND)?,
            hwnd: at(SWP_HWND)?,
        })
    }

    /// Write `swp` as `SWP` number `i` of the array at `pswp` (the
    /// reserved fields zeroed); false when it does not fit guest memory.
    #[cfg(test)]
    fn write_swp(&self, pswp: u32, i: u32, swp: &Swp) -> bool {
        self.write_swp_at(GuestPtr::narrow(pswp), i, swp)
    }

    /// [`Self::write_swp`] at a pointer of the program's width.
    fn write_swp_at(&self, pswp: GuestPtr, i: u32, swp: &Swp) -> bool {
        let Some(base) = i.checked_mul(SWP_SIZE_BYTES).and_then(|o| pswp.checked_add(u64::from(o))) else { return false };
        let mut bytes = [0u8; SWP_SIZE_BYTES as usize];
        for (off, v) in [(SWP_FL, swp.fl), (SWP_CY, swp.cy as u32), (SWP_CX, swp.cx as u32),
                         (SWP_Y, swp.y as u32), (SWP_X, swp.x as u32),
                         (SWP_HWND_INSERT_BEHIND, swp.behind), (SWP_HWND, swp.hwnd)] {
            bytes[off as usize..off as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.write_bytes_at(base, &bytes).is_some()
    }

    /// `WinCreateFrameControls(hwndFrame, pfcdata, pszTitle)`.
    pub(super) fn win_create_frame_controls(&self, tid: u32, frame: u32, pfcdata: GuestPtr, psz_title: GuestPtr) -> ApiResult {
        // check only: keeps the error order; the frame is checked again
        // under the lock its controls are made under (below).
        if !self.pm_check_hwnd(tid, frame, false) { return ApiResult::Normal(0); }
        let Some(cb) = self.read_at::<u16>(pfcdata).filter(|_| !pfcdata.is_null()) else {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        };
        let read16 = |off: u32| pfcdata.checked_add(u64::from(off)).and_then(|p| self.read_at::<u16>(p));
        let (Some(fl), Some(hmod), Some(id)) = (
            self.u32_at(pfcdata, u64::from(FRAMECDATA_FL_CREATE_FLAGS)),
            read16(FRAMECDATA_HMOD_RESOURCES), read16(FRAMECDATA_ID_RESOURCES),
        ) else { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE) };
        if cb < FRAMECDATA_SIZE { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE); }
        if !self.pm_check_flags(tid, fl, super::pm_flags::FRAME_FLAGS) { return ApiResult::Normal(0); }
        let title = (!psz_title.is_null()).then(|| self.string_cp_at(psz_title, self.thread_codepage(tid)));
        debug!("  [VCPU {}] WinCreateFrameControls frame={} fcf=0x{:08X} hmod={} id={}", tid, frame, fl, hmod, id);
        let (hmod, id) = (hmod as u32, id as u32);
        let menu_items = if fl & FCF_MENU != 0 { self.load_menu_resource(hmod, id, tid) } else { None };
        let accel = if fl & FCF_ACCELTABLE != 0 { self.load_accel_table(hmod, id) } else { None };
        let icon = if fl & FCF_ICON != 0 { self.load_frame_icon(hmod, id) } else { None };
        {
            // Another thread may have destroyed it meanwhile.
            let Some(mut wm) = self.checked_hwnd(tid, frame, false) else {
                self.free_unused_resources(accel, icon);
                return ApiResult::Normal(0);
            };
            wm.keep_frame_resources(frame, accel, icon);
            let hmq = wm.get_window(frame).map_or(0, |w| w.hmq);
            if let Some(w) = wm.get_window_mut(frame) {
                w.frame_flags |= fl;
                if let Some(t) = title { w.text = t; }
            }
            if let Some(items) = menu_items {
                let h_menu = wm.create_window("#Menu".to_string(), frame, 0);
                if let Some(m) = wm.get_window_mut(h_menu) {
                    m.menu_items = items;
                    m.id = FID_MENU;
                    m.owner = frame;
                }
                // The new menu bar replaces any earlier one.
                wm.attach_menu(frame, h_menu);
            }
            if let Some(haccel) = accel { wm.set_window_accel(frame, haccel); }
            Self::add_frame_scroll_bars(&mut wm, frame, fl, hmq);
            Self::add_frame_title_controls(&mut wm, frame, fl, hmq);
            // A frame on the desktop is composited from now on.
            let top_level = wm.get_window(frame).is_some_and(|w| w.parent == 0 || w.parent == HWND_DESKTOP);
            if top_level && !wm.z_order.contains(&frame) { wm.z_push_top(frame); }
        }
        if let Some(hptr) = icon { self.frame_icon_message(frame, WM_SETICON, hptr); }
        self.free_pending_guest_blocks();
        self.relayout_frame(frame);
        self.shared.window_mgr.lock_or_recover().mark_all_dirty();
        ApiResult::Normal(1)
    }

    /// Free the table and the icon loaded for a frame that was not made.
    pub(super) fn free_unused_resources(&self, accel: Option<u32>, icon: Option<u32>) {
        let r = FrameResources { accel: accel.unwrap_or(0), icon: icon.unwrap_or(0) };
        self.shared.window_mgr.lock_or_recover().free_frame_resources(r);
        self.free_pending_guest_blocks();
    }

    /// Create the frame scroll bars named by `fl` (`FCF_VERTSCROLL`,
    /// `FCF_HORZSCROLL`) that `frame` does not have yet: built-in
    /// `WC_SCROLLBAR`s owned by the frame, which `WM_VSCROLL` /
    /// `WM_HSCROLL` go to. Their place comes from `layout_frame`.
    pub(super) fn add_frame_scroll_bars(wm: &mut WindowManager, frame: u32, fl: u32, hmq: u32) {
        for (flag, id, style) in [(FCF_VERTSCROLL, FID_VERTSCROLL, SBS_VERT), (FCF_HORZSCROLL, FID_HORZSCROLL, SBS_HORZ)] {
            if fl & flag == 0 || wm.find_child_by_id(frame, id).is_some() { continue; }
            let h = wm.create_window("WC_SCROLLBAR".to_string(), frame, hmq);
            if let Some(w) = wm.get_window_mut(h) {
                w.id = id;
                w.owner = frame;
                w.style = style | WS_VISIBLE;
                w.visible = true;
            }
            // It paints itself once it has its place.
            wm.invalidate_window_only(h);
        }
    }

    /// Make the title-bar controls `fl` names (`FCF_TITLEBAR`,
    /// `FCF_SYSMENU`, the minimize / maximize / hide buttons) that `frame`
    /// does not have yet (ADR-0142). The title bar has no size of its own
    /// (TODO(unverified): the compositor draws and hit-tests it).
    pub(super) fn add_frame_title_controls(wm: &mut WindowManager, frame: u32, fl: u32, hmq: u32) {
        if fl & FCF_SYSMENU != 0 { wm.system_menu_window(frame); }
        if fl & FCF_TITLEBAR != 0 && wm.find_child_by_id(frame, FID_TITLEBAR).is_none() {
            let h = wm.create_window("WC_TITLEBAR".to_string(), frame, hmq);
            if let Some(w) = wm.get_window_mut(h) {
                (w.id, w.owner, w.style, w.visible) = (FID_TITLEBAR, frame, WS_VISIBLE, true);
            }
        }
        let buttons = minmax_items(fl);
        if !buttons.is_empty() && wm.find_child_by_id(frame, FID_MINMAX).is_none() {
            let h = wm.create_window("#Menu".to_string(), frame, 0);
            if let Some(w) = wm.get_window_mut(h) {
                (w.id, w.owner, w.visible) = (FID_MINMAX, frame, false);
                w.menu_items = buttons;
            }
        }
    }

    /// WM_UPDATEFRAME's default processing for the frame controls: the
    /// flags of `changed` that name them are taken again from what `frame`
    /// has now (a control destroyed, or one made; for the border, its
    /// `FS_*` style), and the frame is laid out and drawn again when that
    /// changes them. `FID_MINMAX`'s items say which of its buttons there
    /// are. A standard frame's or a dialog's.
    pub(super) fn update_frame_title_controls(&self, frame: u32, changed: u32) {
        const CONTROL_FLAGS: u32 = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_MAXBUTTON | FCF_HIDEBUTTON
            | FCF_VERTSCROLL | FCF_HORZSCROLL | FCF_SIZEBORDER | FCF_DLGBORDER | FCF_BORDER;
        let changed = changed & CONTROL_FLAGS;
        if changed == 0 { return; }
        let moved = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.frame_to_client.contains_key(&frame) && !wm.is_dialog(frame) { return; }
            let mut now = 0;
            if wm.find_child_by_id(frame, FID_VERTSCROLL).is_some() { now |= FCF_VERTSCROLL; }
            if wm.find_child_by_id(frame, FID_HORZSCROLL).is_some() { now |= FCF_HORZSCROLL; }
            now |= wm.get_window(frame).map_or(0, |w| border_flags_of_style(w.style));
            if wm.find_child_by_id(frame, FID_TITLEBAR).is_some() { now |= FCF_TITLEBAR; }
            if wm.find_child_by_id(frame, FID_SYSMENU).is_some() { now |= FCF_SYSMENU; }
            if let Some(m) = wm.find_child_by_id(frame, FID_MINMAX).and_then(|h| wm.get_window(h)) {
                let has = |id: u32| m.menu_items.iter().any(|i| u32::from(i.id) == id);
                if has(SC_MINIMIZE) { now |= FCF_MINBUTTON; }
                if has(SC_MAXIMIZE) || has(SC_RESTORE) { now |= FCF_MAXBUTTON; }
                if has(SC_HIDE) { now |= FCF_HIDEBUTTON; }
            }
            let Some(w) = wm.get_window_mut(frame) else { return };
            let new = (w.frame_flags & !changed) | (now & changed);
            let moved = new != w.frame_flags;
            w.frame_flags = new;
            moved
        };
        if moved {
            self.relayout_frame(frame);
            self.shared.window_mgr.lock_or_recover().mark_all_dirty();
        }
    }

    /// Re-lay out `frame` after its controls changed: the surface follows
    /// and the client is told its new size.
    pub(super) fn relayout_frame(&self, frame: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let client = wm.frame_to_client.get(&frame).copied();
        let old = client.and_then(|c| wm.get_window(c)).map(|w| (w.cx, w.cy));
        let surface = wm.layout_frame(frame);
        if wm.surfaces.contains_key(&frame) {
            wm.resize_surface(frame, surface.0, surface.1);
        } else if client.is_some() || wm.z_order.contains(&frame) {
            // A frame is composited once it has a surface.
            wm.frame_surface(frame);
        }
        let new = client.and_then(|c| wm.get_window(c)).map(|w| (w.cx, w.cy));
        if let (Some(client), Some(old), Some(new)) = (client, old, new) && old != new {
            wm.post_size(client, old, new);
        }
    }

    /// `WinCreateWindow` hook: a window with identity `FID_CLIENT` created
    /// in a `WC_FRAME` window that has no client yet becomes its client,
    /// and the frame a frame with a drawing surface (on the desktop: in the
    /// Z-order).
    pub(super) fn adopt_frame_client(&self, hwnd: u32) {
        let frame = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some((parent, id)) = wm.get_window(hwnd).map(|w| (w.parent, w.id)) else { return };
            let frame_class = wm.get_window(parent).is_some_and(|w| w.class_name == FRAME_CLASS);
            if id != FID_CLIENT || !frame_class || wm.frame_to_client.contains_key(&parent) { return; }
            wm.frame_to_client.insert(parent, hwnd);
            let top_level = wm.get_window(parent).is_some_and(|w| w.parent == 0 || w.parent == HWND_DESKTOP);
            if top_level && !wm.z_order.contains(&parent) { wm.z_push_top(parent); }
            parent
        };
        self.relayout_frame(frame);
        self.shared.window_mgr.lock_or_recover().invalidate(hwnd, None, false);
    }

    /// `WinCreateWindow` hook: a `WC_FRAME` window on the desktop is a
    /// top-level window from the start, with or without frame controls or
    /// a client — in the Z-order, with a surface.
    pub(super) fn show_created_frame(&self, hwnd: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(hwnd) else { return };
        let top_level = w.class_name == FRAME_CLASS && (w.parent == 0 || w.parent == HWND_DESKTOP);
        if top_level && !wm.z_order.contains(&hwnd) {
            wm.z_push_top(hwnd);
            wm.frame_surface(hwnd);
        }
    }

    /// `WinCalcFrameRect(hwndFrame, prcl, fClient)`.
    pub(super) fn win_calc_frame_rect(&self, tid: u32, frame: u32, prcl: GuestPtr, from_frame: bool) -> ApiResult {
        // A subclassed frame answers WM_CALCFRAMERECT itself.
        let pfn = {
            let Some(wm) = self.checked_hwnd(tid, frame, false) else { return ApiResult::Normal(0) };
            if wm.is_frame_window(frame) { wm.get_window(frame).map_or(0, |w| w.pfn_wp) } else { 0 }
        };
        if pfn != 0 {
            use super::pm_hook::{CallChain, CallStep, ChainThen};
            // The rectangle's address as the program has it, whole.
            let step = CallStep::send_whole(pfn, frame, WM_CALCFRAMERECT, self.mparam_of(prcl), u64::from(from_frame));
            return self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::ReturnLast));
        }
        ApiResult::Normal(self.calc_frame_rect(frame, prcl, from_frame) as u32)
    }

    /// The `RECTL` at `prcl` turned from a frame rectangle into the client
    /// rectangle (`from_frame`) or the other way; false for a window that
    /// is no frame, a bad pointer or an empty result.
    fn calc_frame_rect(&self, frame: u32, prcl: GuestPtr, from_frame: bool) -> bool {
        let shape = {
            let wm = self.shared.window_mgr.lock_or_recover();
            if !wm.is_frame_window(frame) { return false; }
            wm.frame_shape(frame)
        };
        let (Some(shape), Some(r)) = (shape, self.read_rectl_at(prcl)) else { return false };
        let out = if from_frame { client_rect_from_frame(r, &shape) } else { frame_rect_from_client(r, &shape) };
        self.write_rectl_at(prcl, out) && !out.is_empty()
    }

    /// Owner call `FrameFormat` for subclassed frame `frame`: ask its
    /// procedure how many `SWP`s it lays out, then have it fill them in.
    pub(super) fn frame_format_setup(&self, frame: u32, count: Option<u16>) -> super::pm_owner::OwnerSetup {
        use super::pm_owner::OwnerSetup;
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window(frame).filter(|w| w.pfn_wp != 0) else { return OwnerSetup::Skip };
        let wnd_proc = w.pfn_wp;
        match count {
            None => OwnerSetup::Call { wnd_proc, owner: frame, msg: WM_QUERYFRAMECTLCOUNT, mp1: 0, mp2: 0, block: Vec::new(), hps: 0 },
            Some(n) => {
                // The client RECTL, then n zeroed SWPs (vcpu.rs points mp1
                // at them, mp2 at the RECTL).
                let mut block = vec![0u32; (FORMAT_RECTL_BYTES + u32::from(n) * SWP_SIZE_BYTES) as usize / 4];
                if let Some(c) = wm.frame_shape(frame).map(|s| format_frame(&s).client) {
                    block[..4].copy_from_slice(&[c.x as u32, c.y as u32, (c.x + c.cx) as u32, (c.y + c.cy) as u32]);
                }
                OwnerSetup::Call { wnd_proc, owner: frame, msg: WM_FORMATFRAME, mp1: 0, mp2: 0, block, hps: 0 }
            }
        }
    }

    /// Owner call `FrameFormat` returned `result` with `block` (the
    /// `RECTL` and `SWP`s as the procedure left them): after the count,
    /// ask for the layout; after the layout, apply the `SWP`s it filled in
    /// to the frame's children (without laying the frame out again).
    pub(super) fn frame_format_finish(&self, frame: u32, count: Option<u16>, result: u32, block: &[u32]) {
        let Some(n) = count else {
            let n = result.min(MAX_FRAME_SWPS) as u16;
            if n > 0 {
                self.shared.window_mgr.lock_or_recover().queue_owner_call(super::pm_owner::OwnerCall {
                    control: frame, kind: super::pm_owner::OwnerCallKind::FrameFormat { count: Some(n) },
                });
            }
            return;
        };
        let filled = result.min(u32::from(n)) as usize;
        let swps = block.get(FORMAT_RECTL_BYTES as usize / 4..).unwrap_or(&[]);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let client = wm.frame_to_client.get(&frame).copied();
        for words in swps.as_chunks::<{ (SWP_SIZE_BYTES / 4) as usize }>().0.iter().take(filled) {
            let w = |off: u32| words[(off / 4) as usize];
            let (fl, hwnd) = (w(SWP_FL), w(SWP_HWND));
            if wm.get_window(hwnd).is_none_or(|c| c.parent != frame) { continue; }
            let old = wm.get_window(hwnd).map(|c| (c.cx, c.cy));
            let Some(c) = wm.get_window_mut(hwnd) else { continue };
            let clamp = |v: u32| (v as i32).clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
            if fl & SWP_MOVE != 0 { (c.x, c.y) = (clamp(w(SWP_X)), clamp(w(SWP_Y))); }
            if fl & SWP_SIZE != 0 { (c.cx, c.cy) = (clamp(w(SWP_CX)).max(0), clamp(w(SWP_CY)).max(0)); }
            if fl & SWP_HIDE != 0 { c.visible = false; }
            if fl & SWP_SHOW != 0 { c.visible = true; }
            let new = (c.cx, c.cy);
            // SWP_ZORDER among the frame's controls (round seven P2).
            if fl & SWP_ZORDER != 0 { wm.restack_child(hwnd, w(SWP_HWND_INSERT_BEHIND)); }
            if Some(hwnd) == client && let Some(old) = old && old != new {
                wm.post_size(hwnd, old, new);
            }
            wm.invalidate(hwnd, None, true);
        }
        wm.mark_dirty(frame);
    }

    /// A frame's `WM_SETICON` (mp1 = the `HPOINTER`, 0 for none; TRUE) and
    /// `WM_QUERYICON` (its icon). The title bar's system menu shows the
    /// icon (ADR-0140). Warpine's own (unverified): a handle that is no
    /// pointer is refused (FALSE), and a pointer without a picture (a
    /// system pointer) is kept but the title bar shows the default mini-icon.
    pub(super) fn frame_icon_message(&self, hwnd: u32, msg: u32, mp1: u32) -> Option<u32> {
        if msg == WM_QUERYICON {
            let wm = self.shared.window_mgr.lock_or_recover();
            return wm.is_frame_window(hwnd).then(|| wm.get_window(hwnd).map_or(0, |w| w.icon.0));
        }
        // Pointers before the window manager (lock order).
        let image = if mp1 == 0 { Some(None) } else {
            self.shared.pointers.lock_or_recover().shape(mp1).map(|s| match s {
                crate::gui::pointer::PointerShape::Image(img) => Some(img),
                crate::gui::pointer::PointerShape::System(_) => None,
            })
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.is_frame_window(hwnd) { return None; }
        let Some(image) = image else { return Some(0) };
        if let Some(w) = wm.get_window_mut(hwnd) { w.icon = (mp1, image); }
        wm.mark_dirty(hwnd);
        Some(1)
    }

    /// The frame icon `FCF_ICON` names: the `RT_POINTER` resource `id` of
    /// module `hmod` as a new pointer (`None` when there is none).
    pub(super) fn load_frame_icon(&self, hmod: u32, id: u32) -> Option<u32> {
        let id = u16::try_from(id).ok()?;
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, crate::lx::header::RT_POINTER, id)?;
        let bytes = self.guest_read_bytes(res.0, res.1 as usize)?;
        let (image, mini) = super::pm_pointer::pointer_from_resource(&bytes)?;
        let shape = crate::gui::pointer::PointerShape::Image(std::sync::Arc::new(image));
        self.shared.pointers.lock_or_recover().create_with_mini(shape, mini, super::pm_pointer::PROCESS_OWNER)
    }

    /// `WinDefWindowProc` for the frame formatting messages of a frame
    /// window; `None` when `hwnd` is no frame or `msg` is another message.
    pub(super) fn frame_default_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<u32> {
        if matches!(msg, WM_SETICON | WM_QUERYICON) { return self.frame_icon_message(hwnd, msg, mp1); }
        if !matches!(msg, WM_FORMATFRAME | WM_QUERYFRAMECTLCOUNT | WM_CALCFRAMERECT) { return None; }
        let places = {
            let wm = self.shared.window_mgr.lock_or_recover();
            if !wm.is_frame_window(hwnd) { return None; }
            wm.frame_control_places(hwnd)
        };
        Some(match msg {
            WM_QUERYFRAMECTLCOUNT => places.len() as u32,
            WM_CALCFRAMERECT => {
                // mp1 = PRECTL, mp2 = TRUE when it is the frame rectangle.
                self.calc_frame_rect(hwnd, super::we_exec::message_pointer(1, mp1), mp2 != 0) as u32
            }
            _ => {
                // mp1 = SWP array, mp2 = PRECTL that receives the client
                // rectangle. Returns the count of SWPs filled in.
                let mut n = 0;
                for (hwnd, r) in &places {
                    let swp = Swp { fl: SWP_SIZE | SWP_MOVE, x: r.x, y: r.y, cx: r.cx, cy: r.cy, behind: HWND_TOP, hwnd: *hwnd };
                    if mp1 == 0 || !self.write_swp_at(super::we_exec::message_pointer(1, mp1), n, &swp) { break; }
                    n += 1;
                }
                let client = self.shared.window_mgr.lock_or_recover().frame_shape(hwnd)
                    .map(|s| format_frame(&s).client);
                if let Some(c) = client && mp2 != 0 {
                    self.write_rectl_at(super::we_exec::message_pointer(2, mp2), Rectl::new(c.x, c.y, c.x + c.cx, c.y + c.cy));
                }
                n
            }
        })
    }

    /// `WinFlashWindow(hwnd, fFlash)`: start or stop flashing the title bar
    /// of the frame `hwnd` (or of the frame whose client it is).
    pub(super) fn win_flash_window(&self, tid: u32, hwnd: u32, flash: bool) -> ApiResult {
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0); };
        let frame = wm.client_to_frame(hwnd);
        if !wm.is_frame_window(frame) { return ApiResult::Normal(0); }
        wm.frame_flash.set(frame, flash);
        wm.mark_dirty(frame);
        ApiResult::Normal(1)
    }

    /// `WinSetWindowPos` without the `WM_MINMAXFRAME` round trip: change
    /// `hwnd` as `fl` says. The geometry is bounded here, once for every
    /// caller (`bound_window_geometry`; code review 2026-12-08: a profile's
    /// `WinRestoreWindowPos` record overflowed `x + cx`). Returns the state
    /// change still to be made, with its target, for a frame that is
    /// minimized, maximized or restored.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_window_pos(&self, hwnd: u32, hwnd_behind: u32, x: i32, y: i32, cx: i32, cy: i32, fl: u32)
                                 -> Option<(u32, WinRect)> {
        let (x, y, cx, cy) = super::pm_create::bound_window_geometry(x, y, cx, cy);
        let mut wm = self.shared.window_mgr.lock_or_recover();

        // SWP_MINIMIZE / SWP_MAXIMIZE / SWP_RESTORE of a standard
        // frame: its position comes from the state change, which is
        // made after the rest, once the client has been asked.
        let state_op = super::pm_minmax::state_change(fl);
        let minmax = state_op.and_then(|op| {
            let pos = (fl & SWP_MOVE != 0).then_some((x, y));
            let size = (fl & SWP_SIZE != 0).then_some((cx, cy));
            wm.begin_minmax(hwnd, op, pos, size).map(|t| (op, t))
        });
        let fl = if minmax.is_some() { fl & !(SWP_MOVE | SWP_SIZE) } else { fl };

        // WM_SIZE goes to the window, and for a standard frame to its
        // client, whose size follows the frame's (WM_FORMATFRAME).
        let is_std_frame = wm.frame_to_client.contains_key(&hwnd);
        let size_target = wm.frame_msg_target(hwnd);
        let old_size = wm.get_window(size_target).map(|w| (w.cx, w.cy));
        // A window drawn into its frame's surface (not a frame, not on the
        // desktop) that moves: where it was and where it goes repaint.
        let moved_child = (fl & SWP_MOVE != 0 && !wm.is_frame_window(hwnd)).then(|| wm.get_window(hwnd)).flatten()
            .filter(|w| w.parent != HWND_DESKTOP && w.parent != 0 && (w.x, w.y) != (x, y))
            .map(|w| (w.parent, Rectl::new(w.x, w.y, w.x + w.cx, w.y + w.cy)));

        // CS_MOVENOTIFY: told of a move (below).
        let old_pos = wm.get_window(hwnd).map(|w| (w.x, w.y));
        // Update the OS2Window position/size state.
        if let Some(win) = wm.get_window_mut(hwnd) {
            if fl & SWP_MOVE != 0 {
                win.x = x;
                win.y = y;
            }
            if fl & SWP_SIZE != 0 {
                win.cx = cx;
                win.cy = cy;
            }
        }
        if fl & (SWP_SHOW | SWP_HIDE) != 0 {
            wm.set_shown(hwnd, fl & SWP_HIDE == 0, fl & SWP_NOREDRAW == 0);
        }
        // Combination boxes and spin buttons place their parts.
        if fl & SWP_SIZE != 0 {
            wm.layout_combo(hwnd);
            wm.layout_spin(hwnd);
            wm.layout_mle_bars(hwnd);
        }

        // VDR-B2: SWP_ZORDER — update the Z-order stack.
        if fl & SWP_ZORDER != 0 && wm.frame_to_client.contains_key(&hwnd) {
            match hwnd_behind {
                HWND_TOP              => wm.z_push_top(hwnd),
                HWND_BOTTOM           => wm.z_push_bottom(hwnd),
                0                     => {} // no-op
                behind                => wm.z_insert_behind(hwnd, behind),
            }
        } else if fl & SWP_ZORDER != 0 && hwnd_behind != 0
            && wm.get_window(hwnd).is_some_and(|w| w.parent != HWND_DESKTOP && w.parent != 0) {
            // A child among its siblings (round seven P2).
            wm.restack_child(hwnd, hwnd_behind);
        }

        // VDR-E1: SWP_ACTIVATE — update focused_hwnd.
        if fl & SWP_ACTIVATE != 0 && wm.frame_to_client.contains_key(&hwnd) {
            wm.activate_frame(hwnd, true);
        }

        // VDR-B4: any geometry/visibility/z-order/activation change → dirty.
        if fl & (SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_HIDE | SWP_ACTIVATE) != 0 {
            wm.mark_dirty(hwnd);
        }
        // (SWP_ZORDER dirtiness is handled transitively via z_push_top/bottom/insert_behind)

        // A resized frame re-lays out its menu bar, frame controls and
        // client; its surface covers the frame below the title and menu bars.
        let (fb_cx, fb_cy) = if fl & SWP_SIZE != 0 && wm.is_frame_window(hwnd) {
            wm.layout_frame(hwnd)
        } else { (cx, cy) };

        // Position and visibility are read by the compositor from
        // the window; only the surface has to follow a size change.
        if fl & SWP_SIZE != 0 {
            wm.resize_surface(hwnd, fb_cx, fb_cy);
            let new_size = if is_std_frame {
                wm.get_window(size_target).map_or((fb_cx, fb_cy), |w| (w.cx, w.cy))
            } else { (cx, cy) };
            if let Some(old) = old_size && old != new_size {
                wm.post_size(size_target, old, new_size);
            }
        }
        if fl & (SWP_SHOW | SWP_HIDE) != 0 {
            wm.frame_visibility_changed(hwnd);
        }
        if fl & SWP_MOVE != 0 && old_pos.is_some_and(|p| p != (x, y)) {
            wm.notify_moved(hwnd);
        }
        // What a move uncovers repaints, as WinSetWindowPos does: the
        // parent (with its other children) where the window was, and the
        // window with its children where it now is.
        if let Some((parent, old)) = moved_child && wm.is_window_visible(hwnd) {
            wm.invalidate(parent, Some(old), true);
            wm.invalidate(hwnd, None, true);
        }
        minmax
    }

    /// `WinSetMultWindowPos(hab, pswp, cswp)`: apply each `SWP` in turn.
    pub(super) fn win_set_mult_window_pos(&self, tid: u32, pswp: GuestPtr, cswp: u32) -> ApiResult {
        if cswp > MAX_MULT_SWP { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE); }
        if cswp == 0 { return ApiResult::Normal(1); }
        let Some(swps) = (0..cswp).map(|i| self.read_swp(pswp, i)).collect::<Option<Vec<Swp>>>()
            .filter(|_| !pswp.is_null()) else {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        };
        // check only: set_window_pos takes the lock in steps, sending
        // messages between them, and looks each window up each time.
        if !swps.iter().all(|s| self.pm_check_hwnd(tid, s.hwnd, false)) { return ApiResult::Normal(0); }
        if !swps.iter().all(|s| super::pm_flags::is_place(s.fl)) { return self.pm_fail(tid, PMERR_INVALID_FLAG); }
        // Shown windows: the user's kept choices again (ADR-0208).
        for s in swps.iter().filter(|s| s.fl & SWP_SHOW != 0) { self.apply_user_presparams_on_show(s.hwnd, true); }
        // A state change asks the frame's client first, as WinSetWindowPos
        // does (round seven P2): the positions are made in order, and the
        // state changes once each client has answered `WM_MINMAXFRAME`
        // (Warpine's own order, unverified).
        let (mut steps, mut asked) = (Vec::new(), Vec::new());
        for s in swps {
            let Some((op, target)) = self.set_window_pos(s.hwnd, s.behind, s.x, s.y, s.cx, s.cy, s.fl) else { continue };
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let client = wm.frame_msg_target(s.hwnd);
            let proc_addr = wm.get_window(client).map_or(0, |w| w.pfn_wp);
            if proc_addr == 0 {
                wm.finish_minmax(s.hwnd, op, target);
                continue;
            }
            steps.push(super::pm_hook::CallStep::Guest {
                proc_addr, args: vec![client, WM_MINMAXFRAME, 0, 0],
                block: super::pm_minmax::minmax_swp(s.hwnd, op, target).to_vec(), block_arg: 2,
                stop_on_true: false, window: client, wide: None, raised: 0, qmsg: None, whole: Vec::new(),
            });
            asked.push((s.hwnd, client, op, target));
        }
        if steps.is_empty() { return ApiResult::Normal(1); }
        self.shared.window_mgr.lock_or_recover().mult_minmax.entry(tid).or_default().push(asked);
        self.start_chain(super::pm_hook::CallChain::new(tid, steps, false, super::pm_hook::ChainThen::MultMinMax).positional())
    }
}

impl Loader {
    /// WinSetWindowPos: `place` is the new (x, y, cx, cy), bounded in
    /// set_window_pos (pm_frame.rs).
    pub(super) fn win_set_window_pos(&self, vcpu_id: u32, hwnd: u32, hwnd_behind: u32, place: (i32, i32, i32, i32),
                          fl: u32) -> ApiResult {
        let (x, y, cx, cy) = place;
        debug!("  [VCPU {}] WinSetWindowPos hwnd={} behind={} x={} y={} cx={} cy={} fl=0x{:04X}",
               vcpu_id, hwnd, hwnd_behind, x, y, cx, cy, fl);
        // check only: set_window_pos takes the lock in steps, sending
        // messages between them, and looks the window up each time.
        if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
        if !super::pm_flags::is_place(fl) { return self.pm_fail(vcpu_id, PMERR_INVALID_FLAG); }
        // The user's kept backgrounds at a first show (ADR-0208).
        if fl & SWP_SHOW != 0 { self.apply_user_presparams_on_show(hwnd, true); }
        // pm_frame.rs; a state change asks the client first.
        if let Some((op, target)) = self.set_window_pos(hwnd, hwnd_behind, x, y, cx, cy, fl) {
            return self.send_minmax(hwnd, op, target, 1);
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{ORD_WIN_QUERY_WINDOW_ULONG,
        ORD_WIN_QUERY_WINDOW_USHORT, ORD_WIN_SET_WINDOW_POS, ORD_WIN_SET_WINDOW_USHORT, call_pmwin,
        call_pmwin_raw, drain_queue, minmax_window};
    use super::*;
    use super::super::pm_error::error_id;
    use super::super::vm_backend::mock::MockVcpu;

    const ORD_WIN_CALC_FRAME_RECT: u32 = 704;
    const ORD_WIN_FLASH_WINDOW: u32 = 745;
    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const ORD_WIN_SET_MULT_WINDOW_POS: u32 = 863;
    const ORD_WIN_CREATE_FRAME_CONTROLS: u32 = 906;
    const ORD_WIN_CREATE_WINDOW: u32 = 909;
    const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
    const ORD_WIN_WINDOW_FROM_ID: u32 = 899;

    /// Scratch guest memory for structures.
    const BUF: u32 = 0x2000;
    const BUF2: u32 = 0x3000;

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

    fn shape(vscroll: bool, hscroll: bool) -> FrameShape {
        FrameShape { sysmenu: false, min_slot: false, max: false, cx: 300, cy: 200, title_h: chrome_title_height(), menu_h: 20, border: 2, vscroll, hscroll }
    }

    /// A standard frame (title bar, sizing border) with a client: (frame, client).
    fn std_frame(loader: &Loader, fcf: u32) -> (u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(850);
        wm.tid_to_hmq.insert(0, hmq);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        let w = wm.get_window_mut(frame).unwrap();
        (w.cx, w.cy, w.frame_flags, w.visible) = (300, 200, fcf, true);
        wm.layout_frame(frame);
        (frame, client)
    }

    fn write_rect(loader: &Loader, at: u32, r: [i32; 4]) {
        for (i, v) in r.iter().enumerate() { loader.guest_write::<i32>(at + 4 * i as u32, *v).unwrap(); }
    }

    fn read_rect(loader: &Loader, at: u32) -> [i32; 4] {
        std::array::from_fn(|i| loader.guest_read::<i32>(at + 4 * i as u32).unwrap())
    }

    /// A child window moved with `WinSetWindowPos` repaints: its parent
    /// where it was (the uncovered area), and itself where it now is. A
    /// move to where it already is repaints nothing.
    #[test]
    fn a_moved_child_window_repaints_where_it_was_and_where_it_is() {
        let loader = Loader::new_mock();
        let (_, client) = std_frame(&loader, FCF_TITLEBAR);
        let child = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let child = wm.create_window("App".into(), client, hmq);
            let w = wm.get_window_mut(child).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (10, 10, 50, 30, true);
            wm.get_window_mut(client).unwrap().visible = true;
            for h in [client, child] { wm.get_window_mut(h).unwrap().update = crate::gui::region::Region::empty(); }
            child
        };
        let updates = || {
            let wm = loader.shared.window_mgr.lock_or_recover();
            (wm.get_window(client).unwrap().update.clone(), wm.get_window(child).unwrap().update.clone())
        };
        loader.set_window_pos(child, 0, 10, 10, 0, 0, SWP_MOVE);
        let (c, w) = updates();
        assert!(c.is_empty() && w.is_empty(), "not moved, nothing to repaint");
        loader.set_window_pos(child, 0, 100, 60, 0, 0, SWP_MOVE);
        let (c, w) = updates();
        assert!(c.contains(20, 20), "the parent repaints where the child was");
        assert!(w.contains(5, 5), "the child repaints where it is");
    }

    #[test]
    fn a_frame_without_scroll_bars_keeps_the_client_below_title_and_menu() {
        let l = format_frame(&shape(false, false));
        assert_eq!(l.client, WinRect { x: 0, y: 0, cx: 300, cy: 160 });
        assert_eq!(l.menu, Some(WinRect { x: 0, y: 160, cx: 300, cy: 20 }));
        assert_eq!((l.vscroll, l.hscroll), (None, None));
        assert_eq!(l.surface, (300, 160));
    }

    #[test]
    fn scroll_bars_lie_inside_the_border_and_shrink_the_client() {
        let l = format_frame(&shape(true, true));
        let bar = FRAME_SCROLLBAR_W;
        // Across, in the surface that starts inside the 2-pel left border:
        // the bars fill its 296 columns, the client ends at the vertical
        // bar (it was drawn 2 pels right of its place, under the border).
        assert_eq!(l.vscroll, Some(WinRect { x: 300 - 4 - bar, y: 2 + bar, cx: bar, cy: 160 - 2 - bar }));
        assert_eq!(l.hscroll, Some(WinRect { x: 0, y: 2, cx: 300 - 4 - bar, cy: bar }));
        assert_eq!(l.client, WinRect { x: 0, y: 2 + bar, cx: 300 - 4 - bar, cy: 160 - 2 - bar });
        // A tiny frame does not produce negative sizes.
        let tiny = format_frame(&FrameShape { cx: 5, cy: 10, ..shape(true, true) });
        for r in [tiny.client, tiny.vscroll.unwrap(), tiny.hscroll.unwrap()] {
            assert!(r.cx >= 0 && r.cy >= 0, "{r:?}");
        }
    }

    #[test]
    fn frame_and_client_rectangles_convert_both_ways() {
        let s = shape(true, false);
        let frame = Rectl::new(10, 20, 310, 220);
        let client = client_rect_from_frame(frame, &s);
        assert_eq!(client, Rectl::new(10, 20, 310 - 4 - FRAME_SCROLLBAR_W, 220 - 40));
        assert_eq!(frame_rect_from_client(client, &s), frame);
        // The client rectangle matches the layout's client.
        let l = format_frame(&s);
        assert_eq!((client.x_right - client.x_left, client.y_top - client.y_bottom), (l.client.cx, l.client.cy));
    }

    #[test]
    fn win_calc_frame_rect_converts_and_fails_when_empty() {
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR | FCF_SIZEBORDER);
        write_rect(&loader, BUF, [0, 0, 300, 200]);
        assert_eq!(call(&loader, ORD_WIN_CALC_FRAME_RECT, &[frame, BUF, 1]), 1);
        assert_eq!(read_rect(&loader, BUF), [0, 0, 300, 200 - chrome_title_height()]);
        assert_eq!(call(&loader, ORD_WIN_CALC_FRAME_RECT, &[frame, BUF, 0]), 1);
        assert_eq!(read_rect(&loader, BUF), [0, 0, 300, 200]);
        // A frame rectangle smaller than the title bar leaves no client.
        write_rect(&loader, BUF, [0, 0, 100, 10]);
        assert_eq!(call(&loader, ORD_WIN_CALC_FRAME_RECT, &[frame, BUF, 1]), 0);
        // The client is no frame.
        write_rect(&loader, BUF, [0, 0, 100, 100]);
        assert_eq!(call(&loader, ORD_WIN_CALC_FRAME_RECT, &[client, BUF, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_CALC_FRAME_RECT, &[0xDEAD, BUF, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_GET_LAST_ERROR, &[0]), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    /// Write a FRAMECDATA at `at`.
    fn write_fcdata(loader: &Loader, at: u32, cb: u16, fl: u32) {
        loader.guest_write::<u16>(at, cb).unwrap();
        loader.guest_write::<u32>(at.wrapping_add(2), fl).unwrap();
        loader.guest_write::<u16>(at.wrapping_add(6), 0).unwrap();
        loader.guest_write::<u16>(at.wrapping_add(8), 1).unwrap();
    }

    /// The title-bar controls (ADR-0142): made from the flags, the title
    /// bar showing the frame's text and keeping its highlight; destroyed
    /// and WM_UPDATEFRAME sent, the frame loses that chrome and its client
    /// grows; made again, it comes back.
    #[test]
    fn title_bar_controls_decide_the_chrome() {
        let loader = Loader::new_mock();
        let fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_MINBUTTON | FCF_MAXBUTTON;
        let (frame, client) = std_frame(&loader, fl);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            Loader::add_frame_title_controls(&mut wm, frame, fl, 0);
            wm.get_window_mut(frame).unwrap().text = "Title".into();
        }
        loader.relayout_frame(frame);
        let from_id = |id: u32| call(&loader, 899, &[frame, id]);
        let (title, sys, minmax) = (from_id(FID_TITLEBAR), from_id(FID_SYSMENU), from_id(FID_MINMAX));
        assert!(title != 0 && sys != 0 && minmax != 0);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.get_window(title).unwrap().class_name, "WC_TITLEBAR");
            let items: Vec<u32> = wm.get_window(minmax).unwrap().menu_items.iter().map(|i| u32::from(i.id)).collect();
            assert_eq!(items, vec![SC_MINIMIZE, SC_MAXIMIZE]);
            assert_eq!(wm.text_window(title), frame, "the title bar's text is the frame's");
        }
        loader.set_window_text(title, "Renamed".into());
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().text, "Renamed");
        // TBM_SETHILITE / TBM_QUERYHILITE.
        let send = |h: u32, m: u32, mp1: u32| match loader.dispatch_builtin_control(h, m, mp1, 0) {
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(send(title, TBM_QUERYHILITE, 0), 0, "not active: not highlighted");
        assert_eq!(send(title, TBM_SETHILITE, 1), 1);
        assert_eq!(send(title, TBM_QUERYHILITE, 0), 1);
        // A change of activation takes the highlight back, as PM's does.
        loader.shared.window_mgr.lock_or_recover().start_active(frame);
        assert_eq!(send(title, TBM_QUERYHILITE, 0), 1, "active: highlighted");
        assert_eq!(send(title, TBM_SETHILITE, 0), 1);
        assert_eq!(send(title, TBM_QUERYHILITE, 0), 0, "held while active");
        loader.shared.window_mgr.lock_or_recover().start_active(0);
        assert_eq!(send(title, TBM_QUERYHILITE, 0), 0, "inactive again: activation decides");
        // The title bar's place: between the system menu and the min / max control.
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let r = |h: u32| wm.get_window(h).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
            let (t, s, m) = (r(title), r(sys), r(minmax));
            assert_eq!((t.0, t.0 + t.2), (s.0 + s.2, m.0), "{t:?} {s:?} {m:?}");
            assert!(t.2 > 0 && s.2 == CHROME_BTN_W && m.2 == 2 * CHROME_BTN_W + CHROME_BTN_GAP, "{t:?} {s:?} {m:?}");
            assert!(t.3 == chrome_title_height() && t.1 == s.1 && t.1 == m.1);
        }
        // The title bar destroyed: WM_UPDATEFRAME(FCF_TITLEBAR) drops its chrome.
        let client_cy = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(client).unwrap().cy;
        let before = client_cy(&loader);
        loader.shared.window_mgr.lock_or_recover().destroy_window(title);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().frame_flags & FCF_TITLEBAR,
                   FCF_TITLEBAR, "nothing changes before WM_UPDATEFRAME");
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_UPDATEFRAME, FCF_TITLEBAR, 0]);
        let flags = loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().frame_flags;
        assert_eq!(flags & FCF_TITLEBAR, 0);
        assert_eq!(flags & (FCF_SYSMENU | FCF_MINBUTTON), FCF_SYSMENU | FCF_MINBUTTON, "only the flags named");
        assert!(client_cy(&loader) > before, "the client takes the title bar's room");
        // The min / max control without its minimize item: no minimize button.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(minmax).unwrap().menu_items.retain(|i| u32::from(i.id) != SC_MINIMIZE);
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_UPDATEFRAME, FCF_MINMAX, 0]);
        let flags = loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().frame_flags;
        assert_eq!(flags & FCF_MINMAX, FCF_MAXBUTTON);
        // Made again (WinCreateFrameControls's way) and announced: back.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            Loader::add_frame_title_controls(&mut wm, frame, FCF_TITLEBAR, 0);
        }
        call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_UPDATEFRAME, FCF_TITLEBAR, 0]);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().frame_flags & FCF_TITLEBAR, FCF_TITLEBAR);
        assert_eq!(client_cy(&loader), before);
    }

    #[test]
    fn frame_controls_add_chrome_and_scroll_bars_and_format_the_frame() {
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR);
        write_fcdata(&loader, BUF, FRAMECDATA_SIZE, FCF_SYSMENU | FCF_SIZEBORDER | FCF_VERTSCROLL | FCF_HORZSCROLL);
        loader.guest_write_bytes(BUF2, b"Controls\0").unwrap();
        assert_eq!(call(&loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, BUF, BUF2]), 1);
        let vbar = call(&loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_VERTSCROLL]);
        let hbar = call(&loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_HORZSCROLL]);
        assert!(vbar != 0 && hbar != 0);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let f = wm.get_window(frame).unwrap();
            assert_eq!(f.text, "Controls");
            assert_eq!(f.frame_flags & (FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER),
                       FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER);
            let expect = format_frame(&wm.frame_shape(frame).unwrap());
            let c = wm.get_window(client).unwrap();
            assert_eq!(WinRect { x: c.x, y: c.y, cx: c.cx, cy: c.cy }, expect.client);
            let v = wm.get_window(vbar).unwrap();
            assert_eq!(Some(WinRect { x: v.x, y: v.y, cx: v.cx, cy: v.cy }), expect.vscroll);
            assert_eq!(v.style & SBS_VERT, SBS_VERT);
            assert_eq!(v.owner, frame);
        }
        // A second call does not add a second bar.
        assert_eq!(call(&loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, BUF, 0]), 1);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let ids: Vec<u32> = wm.get_window(frame).unwrap().children.iter().filter_map(|&c| wm.get_window(c)).map(|w| w.id).collect();
            assert_eq!(ids.iter().filter(|&&id| id == FID_VERTSCROLL).count(), 1, "{ids:x?}");
            assert!(ids.contains(&FID_SYSMENU), "FCF_SYSMENU's control: {ids:x?}");
        }

        // WM_QUERYFRAMECTLCOUNT / WM_FORMATFRAME through WinDefWindowProc.
        // The system menu (FCF_SYSMENU's control) first, then the bars and the client.
        assert_eq!(call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_QUERYFRAMECTLCOUNT, 0, 0]), 4);
        assert_eq!(call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_FORMATFRAME, BUF, BUF2]), 4);
        let swp = |i: u32| loader.read_swp(GuestPtr::narrow(BUF), i).unwrap();
        let sys = call(&loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_SYSMENU]);
        assert_eq!([swp(0).hwnd, swp(1).hwnd, swp(2).hwnd, swp(3).hwnd], [sys, vbar, hbar, client]);
        assert_eq!((swp(0).cx, swp(0).cy), (CHROME_BTN_W, chrome_title_height()), "the system menu's square in the title bar");
        assert_eq!(swp(3).fl, SWP_SIZE | SWP_MOVE);
        let c = loader.shared.window_mgr.lock_or_recover().get_window(client).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
        assert_eq!((swp(3).x, swp(3).y, swp(3).cx, swp(3).cy), c);
        assert_eq!(read_rect(&loader, BUF2), [c.0, c.1, c.0 + c.2, c.1 + c.3]);
        // WM_CALCFRAMERECT as WinCalcFrameRect.
        write_rect(&loader, BUF, [0, 0, 300, 200]);
        assert_eq!(call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[frame, WM_CALCFRAMERECT, BUF, 1]), 1);
        assert_eq!(read_rect(&loader, BUF), [c.0, c.1, c.0 + c.2, c.1 + c.3]);
        // Not a frame: the messages are not frame messages there.
        assert_eq!(call(&loader, ORD_WIN_DEF_WINDOW_PROC, &[client, WM_QUERYFRAMECTLCOUNT, 0, 0]), 0);
    }

    /// A frame with both frame scroll bars, the client's surface recording.
    fn scrolled_frame(loader: &Loader) -> (u32, u32, u32, u32) {
        let (frame, client) = std_frame(loader, FCF_TITLEBAR | FCF_SIZEBORDER);
        write_fcdata(loader, BUF, FRAMECDATA_SIZE, FCF_VERTSCROLL | FCF_HORZSCROLL);
        assert_eq!(call(loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, BUF, 0]), 1);
        let vbar = call(loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_VERTSCROLL]);
        let hbar = call(loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_HORZSCROLL]);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let (w, h) = wm.layout_frame(frame);
        wm.resize_surface(frame, w, h);
        for b in [vbar, hbar] {
            wm.get_window_mut(b).unwrap().scrollbar.set_range(5, 0, 10);
        }
        (frame, client, vbar, hbar)
    }

    /// The pointer reaches the frame scroll bars (in the frame's surface
    /// coordinates); their notifications go to the client.
    #[test]
    fn frame_scroll_bars_take_the_pointer_and_tell_the_client() {
        let loader = Loader::new_mock();
        let (frame, client, vbar, hbar) = scrolled_frame(&loader);
        let (v, h, c) = {
            let wm = loader.shared.window_mgr.lock_or_recover();
            (wm.get_abs_rect_in_frame(vbar), wm.get_abs_rect_in_frame(hbar), wm.client_view(frame).unwrap())
        };
        assert_eq!(c.1, CHROME_BORDER_W + FRAME_SCROLLBAR_W, "the client sits above the horizontal bar");
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.control_at(frame, v.0 + 3, v.1 + 4), Some((vbar, 3, 4)));
            assert_eq!(wm.control_at(frame, h.0 + 30, h.1 + 2), Some((hbar, 30, 2)));
            assert_eq!(wm.control_at(frame, 10, c.1 + 10), None, "the client itself");
        }
        // A press on the down arrow of the vertical bar (its bottom end).
        loader.dispatch_builtin_control(vbar, WM_BUTTON1DOWN, 2 | (2 << 16), 0);
        loader.dispatch_builtin_control(vbar, WM_BUTTON1UP, 2 | (2 << 16), 0);
        let hmq = loader.shared.window_mgr.lock_or_recover().thread_queue(0).unwrap();
        let mq = loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        let got: Vec<(u32, u32, u32, u32)> = mq.lock_or_recover().messages.drain(..)
            .filter(|m| m.msg == WM_VSCROLL).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2 >> 16)).collect();
        assert_eq!(got, [(client, WM_VSCROLL, FID_VERTSCROLL, SB_LINEDOWN),
                         (client, WM_VSCROLL, FID_VERTSCROLL, SB_ENDSCROLL)]);
    }

    /// The client's presentation space draws at the client's place in the
    /// frame's surface (above the horizontal bar) and inside the client.
    #[test]
    fn client_drawing_honours_its_place_in_the_frame() {
        use crate::gui::surface::{DrawOp, Mix};
        let loader = Loader::new_mock();
        let (frame, client, _, _) = scrolled_frame(&loader);
        let (hps, c, surface) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hps = wm.create_ps(client);
            (hps, wm.client_view(frame).unwrap(), wm.frame_surface(frame).unwrap())
        };
        let t = loader.ps_target(hps).unwrap();
        assert_eq!(t.target, super::super::pm_types::DrawTarget::Client(frame));
        const RED: u32 = 0xFF0000;
        loader.draw_ps(&t, DrawOp::Box { x1: -50, y1: -50, x2: 4000, y2: 4000, color: RED, fill: true,
                                         mix: Mix::Overpaint });
        let s = surface.lock_or_recover();
        assert_eq!(s.pel(0, c.1), Some(RED), "client (0, 0)");
        assert_eq!(s.pel(c.2 - 1, c.1 + c.3 - 1), Some(RED), "client top right");
        assert_ne!(s.pel(5, c.1 - 1), Some(RED), "not on the horizontal bar");
        assert_ne!(s.pel(c.2, c.1 + 5), Some(RED), "not on the vertical bar");
    }

    #[test]
    fn a_short_framecdata_fails() {
        let loader = Loader::new_mock();
        let (frame, _) = std_frame(&loader, FCF_TITLEBAR);
        write_fcdata(&loader, BUF, FRAMECDATA_SIZE - 2, FCF_VERTSCROLL);
        assert_eq!(call(&loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, BUF, 0]), 0);
        assert_eq!(call(&loader, ORD_WIN_GET_LAST_ERROR, &[0]), error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
        assert_eq!(call(&loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, 0, 0]), 0);
        assert_eq!(call(&loader, ORD_WIN_WINDOW_FROM_ID, &[frame, FID_VERTSCROLL]), 0);
    }

    #[test]
    fn a_wc_frame_window_takes_controls_and_a_client() {
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(850);
            wm.tid_to_hmq.insert(0, hmq);
        }
        loader.guest_write_bytes(BUF2, b"App\0").unwrap();
        // WinCreateWindow(HWND_DESKTOP, WC_FRAME, ..., 10, 10, 200, 150, ...)
        let frame = call(&loader, ORD_WIN_CREATE_WINDOW,
                         &[HWND_DESKTOP, WC_FRAME_ATOM, 0, WS_VISIBLE, 10, 10, 200, 150, 0, HWND_TOP, 7, 0, 0]);
        assert_ne!(frame, 0);
        write_fcdata(&loader, BUF, FRAMECDATA_SIZE, FCF_TITLEBAR | FCF_BORDER);
        assert_eq!(call(&loader, ORD_WIN_CREATE_FRAME_CONTROLS, &[frame, BUF, 0]), 1);
        assert!(loader.shared.window_mgr.lock_or_recover().z_order.contains(&frame));
        let client = call(&loader, ORD_WIN_CREATE_WINDOW,
                          &[frame, BUF2, 0, WS_VISIBLE, 0, 0, 0, 0, frame, HWND_TOP, FID_CLIENT, 0, 0]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.frame_to_client.get(&frame), Some(&client));
        let c = wm.get_window(client).unwrap();
        assert_eq!((c.cx, c.cy), (200, 150 - chrome_title_height()));
        assert!(wm.surfaces.contains_key(&frame));
    }

    /// WinFlashWindow: "the alarm is sounded for the first five flashes"
    /// (one a flash, as the title bar turns), then the flash goes on
    /// silently; starting it again sounds five more.
    #[test]
    fn the_first_five_flashes_sound_the_alarm() {
        let loader = Loader::new_mock();
        let (frame, _) = std_frame(&loader, FCF_TITLEBAR);
        let steps = |n: usize| {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            for _ in 0..n { wm.flash_frames(); }
            wm.frame_flash.take_alarms()
        };
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[frame, 1]), 1);
        assert_eq!(steps(4), 2, "two flashes in four steps");
        assert_eq!(steps(20), 3, "three more, then silence");
        assert_eq!(steps(4), 0);
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[frame, 1]), 1);
        assert_eq!(steps(4), 0, "already flashing: no new alarms");
        call(&loader, ORD_WIN_FLASH_WINDOW, &[frame, 0]);
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[frame, 1]), 1);
        assert_eq!(steps(20), 5, "started again: five more");
    }

    #[test]
    fn flashing_swaps_the_title_bar_state_each_step() {
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR);
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[client, 1]), 1, "the client's frame flashes");
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.frame_flash.is_flashing(frame));
        assert!(!wm.frame_flash.title_active(frame, false));
        assert!(wm.flash_frames());
        assert!(wm.frame_flash.title_active(frame, false), "inverted phase");
        assert!(!wm.frame_flash.title_active(frame, true));
        assert!(wm.dirty.contains(&frame));
        wm.flash_frames();
        assert!(!wm.frame_flash.title_active(frame, false));
        drop(wm);
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[frame, 0]), 1);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.flash_frames(), "nothing flashes");
        assert!(!wm.frame_flash.title_active(frame, false));
        drop(wm);
        assert_eq!(call(&loader, ORD_WIN_FLASH_WINDOW, &[0xDEAD, 1]), 0);
    }

    /// Round seven P2: a state change through WinSetMultWindowPos asks the
    /// client with WM_MINMAXFRAME first, and is made only on FALSE; a
    /// SWP_ZORDER from a subclassed WM_FORMATFRAME reorders the controls.
    #[test]
    fn set_mult_window_pos_asks_the_client_before_a_state_change() {
        use super::super::pm_hook::{CallStep, ChainEnd};
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR | FCF_MINBUTTON | FCF_MAXBUTTON);
        let (f2, c2) = std_frame(&loader, FCF_TITLEBAR | FCF_MINBUTTON | FCF_MAXBUTTON);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(client).unwrap().pfn_wp = 0x7000;
            wm.get_window_mut(c2).unwrap().pfn_wp = 0x7100;
        }
        let swps = [Swp { fl: SWP_MAXIMIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd: frame },
                    Swp { fl: SWP_MINIMIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd: f2 }];
        for (i, s) in swps.iter().enumerate() { assert!(loader.write_swp(BUF, i as u32, s)); }
        let ApiResult::CallChain(mut chain) = loader.handle_pmwin_call(&mut {
            let mut v = MockVcpu::new();
            v.regs.rsp = 0x1000;
            for (i, a) in [0, BUF, 2].iter().enumerate() { loader.guest_write::<u32>(0x1004 + 4 * i as u32, *a).unwrap(); }
            v
        }, 0, ORD_WIN_SET_MULT_WINDOW_POS) else { panic!("a chain asking the clients") };
        let asked: Vec<_> = chain.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, block_arg: 2, .. } => (*proc_addr, args[0], args[1]),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(asked, [(0x7000, client, WM_MINMAXFRAME), (0x7100, c2, WM_MINMAXFRAME)]);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().style & WS_MAXIMIZED, 0,
                   "not before the client answered");
        // The first client lets the change happen, the second stops it.
        chain.steps.clear();
        chain.results = vec![0, 1];
        assert!(matches!(loader.finish_chain(&chain), ChainEnd::Return(1)));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.get_window(frame).unwrap().style & WS_MAXIMIZED != 0);
        assert_eq!(wm.get_window(f2).unwrap().style & WS_MINIMIZED, 0, "the client said TRUE");
        assert!(wm.mult_minmax.is_empty());
    }

    /// Code review 2026-12-17: a client asked by one WinSetMultWindowPos
    /// makes another; each call finishes with its own frames.
    #[test]
    fn set_mult_window_pos_inside_another_keeps_both() {
        use super::super::pm_hook::ChainEnd;
        let loader = Loader::new_mock();
        let frames = [0x7000, 0x7100].map(|proc| {
            let (frame, client) = std_frame(&loader, FCF_TITLEBAR | FCF_MINBUTTON | FCF_MAXBUTTON);
            loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().pfn_wp = proc;
            frame
        });
        let maximize = |hwnd: u32| {
            assert!(loader.write_swp(BUF, 0, &Swp { fl: SWP_MAXIMIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd }));
            let ApiResult::CallChain(mut chain) = loader.win_set_mult_window_pos(0, GuestPtr::narrow(BUF), 1) else { panic!("a chain") };
            chain.steps.clear();
            chain.results = vec![0];
            chain
        };
        let (outer, inner) = (maximize(frames[0]), maximize(frames[1]));
        let maximized = |i: usize| loader.shared.window_mgr.lock_or_recover().get_window(frames[i]).unwrap().style & WS_MAXIMIZED != 0;
        assert!(matches!(loader.finish_chain(&inner), ChainEnd::Return(1)));
        assert_eq!((maximized(0), maximized(1)), (false, true), "the inner call's frame");
        assert!(matches!(loader.finish_chain(&outer), ChainEnd::Return(1)));
        assert!(maximized(0), "the outer call's is not lost");
        assert!(loader.shared.window_mgr.lock_or_recover().mult_minmax.is_empty());
    }

    /// Code review: a frame destroyed by another client's WM_MINMAXFRAME
    /// keeps its place among the answers, so no answer goes to another
    /// frame.
    #[test]
    fn set_mult_window_pos_keeps_each_answer_with_its_frame() {
        use super::super::pm_hook::ChainEnd;
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR | FCF_MINBUTTON | FCF_MAXBUTTON);
        let (f2, c2) = std_frame(&loader, FCF_TITLEBAR | FCF_MINBUTTON | FCF_MAXBUTTON);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(client).unwrap().pfn_wp = 0x7000;
            wm.get_window_mut(c2).unwrap().pfn_wp = 0x7100;
        }
        let swps = [Swp { fl: SWP_MAXIMIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd: frame },
                    Swp { fl: SWP_MINIMIZE, x: 0, y: 0, cx: 0, cy: 0, behind: 0, hwnd: f2 }];
        for (i, s) in swps.iter().enumerate() { assert!(loader.write_swp(BUF, i as u32, s)); }
        let ApiResult::CallChain(mut chain) = loader.handle_pmwin_call(&mut {
            let mut v = MockVcpu::new();
            v.regs.rsp = 0x1000;
            for (i, a) in [0, BUF, 2].iter().enumerate() { loader.guest_write::<u32>(0x1004 + 4 * i as u32, *a).unwrap(); }
            v
        }, 0, ORD_WIN_SET_MULT_WINDOW_POS) else { panic!("a chain asking the clients") };
        assert!(chain.skips_recorded, "a result for every step");
        // The first client lets its change happen; the second refuses its
        // own and destroys the first frame.
        assert!(loader.shared.window_mgr.lock_or_recover().destroy_window(frame));
        chain.steps.clear();
        chain.results = vec![0, 1];
        assert!(matches!(loader.finish_chain(&chain), ChainEnd::Return(1)));
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.get_window(f2).unwrap().style & WS_MINIMIZED, 0, "the second client's TRUE holds");
    }

    #[test]
    fn set_mult_window_pos_moves_every_window_or_none() {
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR);
        let child = loader.shared.window_mgr.lock_or_recover().create_window("WC_STATIC".into(), client, 0);
        let swps = [
            Swp { fl: SWP_MOVE | SWP_SIZE, x: 40, y: 50, cx: 400, cy: 300, behind: 0, hwnd: frame },
            Swp { fl: SWP_MOVE | SWP_SIZE | SWP_SHOW, x: 5, y: 6, cx: 70, cy: 20, behind: 0, hwnd: child },
        ];
        for (i, s) in swps.iter().enumerate() { assert!(loader.write_swp(BUF, i as u32, s)); }
        assert_eq!(call(&loader, ORD_WIN_SET_MULT_WINDOW_POS, &[0, BUF, 2]), 1);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let f = wm.get_window(frame).unwrap();
            assert_eq!((f.x, f.y, f.cx, f.cy), (40, 50, 400, 300));
            assert_eq!(wm.get_window(client).map(|c| (c.cx, c.cy)), Some((400, 300 - chrome_title_height())));
            let c = wm.get_window(child).unwrap();
            assert_eq!((c.x, c.y, c.cx, c.cy, c.visible), (5, 6, 70, 20, true));
        }
        // A bad handle in the array changes nothing.
        let bad = [Swp { fl: SWP_MOVE, x: 1, y: 1, cx: 0, cy: 0, behind: 0, hwnd: frame },
                   Swp { fl: SWP_MOVE, x: 1, y: 1, cx: 0, cy: 0, behind: 0, hwnd: 0xDEAD }];
        for (i, s) in bad.iter().enumerate() { loader.write_swp(BUF, i as u32, s); }
        assert_eq!(call(&loader, ORD_WIN_SET_MULT_WINDOW_POS, &[0, BUF, 2]), 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).map(|f| f.x), Some(40));
        // A hostile count or pointer fails without reading past memory.
        assert_eq!(call(&loader, ORD_WIN_SET_MULT_WINDOW_POS, &[0, BUF, MAX_MULT_SWP + 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_MULT_WINDOW_POS, &[0, 0xFFFF_FF00, 2]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_MULT_WINDOW_POS, &[0, BUF, 0]), 1, "nothing to do");
    }

    #[test]
    fn swp_round_trips_through_guest_memory() {
        let loader = Loader::new_mock();
        let s = Swp { fl: 3, x: -5, y: 7, cx: 100, cy: 50, behind: HWND_TOP, hwnd: 0x1234 };
        assert!(loader.write_swp(BUF, 1, &s));
        assert_eq!(loader.read_swp(GuestPtr::narrow(BUF), 1), Some(s));
        assert!(!loader.write_swp(0xFFFF_FFF0, 0, &s), "past the end of guest memory");
        assert_eq!(loader.read_swp(GuestPtr::narrow(0xFFFF_FFF0), 0), None);
    }

    /// The frame procedure's formatting messages reach an unsubclassed
    /// frame through the built-in path (WinSendMsg / WinDispatchMsg).
    #[test]
    fn frame_formatting_messages_reach_a_plain_frame() {
        let loader = Loader::new_mock();
        let (frame, _) = std_frame(&loader, FCF_TITLEBAR | FCF_VERTSCROLL);
        let want = loader.frame_default_message(frame, WM_QUERYFRAMECTLCOUNT, 0, 0).unwrap();
        assert!(want >= 1, "at least the client");
        let r = loader.dispatch_builtin_control(frame, WM_QUERYFRAMECTLCOUNT, 0, 0);
        assert!(matches!(r, ApiResult::Normal(n) if n == want), "{r:?}");
    }

    /// A subclassed frame lays out its controls: WM_QUERYFRAMECTLCOUNT,
    /// then WM_FORMATFRAME with room for that many SWPs, whose answers are
    /// applied to the frame's children.
    #[test]
    fn a_subclassed_frame_formats_itself() {
        use super::super::pm_owner::{OwnerCall, OwnerCallKind, OwnerSetup};
        let loader = Loader::new_mock();
        let (frame, client) = std_frame(&loader, FCF_TITLEBAR);
        let bar = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let bar = wm.create_window("WC_STATIC".into(), frame, hmq);
            wm.get_window_mut(frame).unwrap().pfn_wp = 0x7000;
            wm.owner_calls.clear();
            wm.layout_frame(frame);
            assert_eq!(wm.owner_calls, vec![OwnerCall { control: frame, kind: OwnerCallKind::FrameFormat { count: None } }]);
            wm.owner_calls.clear();
            bar
        };
        let OwnerSetup::Call { msg, wnd_proc, .. } = loader.frame_format_setup(frame, None) else { panic!() };
        assert_eq!((msg, wnd_proc), (WM_QUERYFRAMECTLCOUNT, 0x7000));
        // The procedure says 2 (the client and its tool bar): WM_FORMATFRAME
        // with room for two SWPs after the client RECTL.
        loader.frame_format_finish(frame, None, 2, &[]);
        let next = loader.shared.window_mgr.lock_or_recover().owner_calls.clone();
        assert_eq!(next, vec![OwnerCall { control: frame, kind: OwnerCallKind::FrameFormat { count: Some(2) } }]);
        let OwnerSetup::Call { msg, block, .. } = loader.frame_format_setup(frame, Some(2)) else { panic!() };
        assert_eq!(msg, WM_FORMATFRAME);
        assert_eq!(block.len() as u32 * 4, FORMAT_RECTL_BYTES + 2 * SWP_SIZE_BYTES);
        // It answers: the client 20 pels lower, the tool bar above it, and
        // an SWP for a window that is not the frame's child (ignored).
        let mut words = block.clone();
        let swp = |fl: u32, x: i32, y: i32, cx: i32, cy: i32, hwnd: u32| -> Vec<u32> {
            vec![fl, cy as u32, cx as u32, y as u32, x as u32, 0, hwnd, 0, 0]
        };
        words.truncate(4);
        words.extend(swp(SWP_SIZE | SWP_MOVE, 0, 0, 300, 160, client));
        words.extend(swp(SWP_SIZE | SWP_MOVE | SWP_SHOW, 0, 160, 300, 20, bar));
        loader.frame_format_finish(frame, Some(2), 2, &words);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let b = wm.get_window(bar).unwrap();
        assert_eq!((b.x, b.y, b.cx, b.cy, b.visible), (0, 160, 300, 20, true));
        assert_eq!(wm.get_window(client).unwrap().cy, 160);
        drop(wm);
        // Round seven P2: SWP_ZORDER puts the tool bar at the bottom of the
        // frame's controls, then behind the client.
        let mut z = words[..4].to_vec();
        let mut bar_swp = swp(SWP_ZORDER, 0, 0, 0, 0, bar);
        bar_swp[5] = HWND_BOTTOM;
        z.extend(bar_swp.clone());
        loader.frame_format_finish(frame, Some(1), 1, &z);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().children.first(), Some(&bar));
        loader.shared.window_mgr.lock_or_recover().restack_child(bar, HWND_TOP);
        bar_swp[5] = client;
        z.truncate(4);
        z.extend(bar_swp);
        loader.frame_format_finish(frame, Some(1), 1, &z);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let kids = &wm.get_window(frame).unwrap().children;
            let at = |h| kids.iter().position(|&c| c == h).unwrap();
            assert_eq!(at(bar) + 1, at(client), "just below the client");
        }
        // Too many SWPs are capped.
        loader.frame_format_finish(frame, None, 1000, &[]);
        let capped = loader.shared.window_mgr.lock_or_recover().owner_calls.last().copied();
        assert_eq!(capped, Some(OwnerCall { control: frame, kind: OwnerCallKind::FrameFormat { count: Some(MAX_FRAME_SWPS as u16) } }));
    }

    /// WinCalcFrameRect asks a subclassed frame (WM_CALCFRAMERECT).
    #[test]
    fn win_calc_frame_rect_asks_a_subclassed_frame() {
        let loader = Loader::new_mock();
        let (frame, _) = std_frame(&loader, FCF_TITLEBAR);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0x7000;
        write_rect(&loader, BUF, [0, 0, 300, 200]);
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = 0x1000;
        for (i, v) in [frame, BUF, 1].iter().enumerate() { loader.guest_write::<u32>(0x1004 + 4 * i as u32, *v).unwrap(); }
        match loader.handle_pmwin_call(&mut vcpu, 0, ORD_WIN_CALC_FRAME_RECT) {
            ApiResult::CallChain(c) => {
                let Some(super::super::pm_hook::CallStep::Guest { proc_addr, args, .. }) = c.steps.front() else { panic!() };
                assert_eq!((*proc_addr, args[1], args[2], args[3]), (0x7000, WM_CALCFRAMERECT, BUF, 1));
            }
            other => panic!("{other:?}"),
        }
    }

    /// A WC_FRAME made with WinCreateWindow is on the desktop at once, and
    /// its children are placed relative to it even without a client.
    #[test]
    fn a_created_wc_frame_without_a_client_is_shown() {
        let loader = Loader::new_mock();
        let (_, _) = std_frame(&loader, FCF_TITLEBAR);
        let frame = call(&loader, ORD_WIN_CREATE_WINDOW,
                         &[HWND_DESKTOP, WC_FRAME_ATOM, 0, WS_VISIBLE, 50, 60, 200, 100, 0, HWND_TOP, 7, 0, 0]);
        assert_ne!(frame, 0);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        assert!(wm.z_order.contains(&frame), "composited");
        let hmq = wm.tid_to_hmq[&0];
        let kid = wm.create_window("WC_BUTTON".into(), frame, hmq);
        let k = wm.get_window_mut(kid).unwrap();
        (k.x, k.y, k.cx, k.cy) = (10, 20, 30, 40);
        assert_eq!(wm.get_abs_rect_in_frame(kid), (10, 20, 30, 40), "not moved by the frame's own position");
        assert_eq!(wm.find_frame_for_hwnd(kid), frame);
    }

    /// CS_MOVENOTIFY: a move posts WM_MOVE to the window, and a frame's
    /// move to its client; a class without the style hears nothing, nor
    /// does a window put where it already is.
    #[test]
    fn a_move_tells_cs_movenotify_windows() {
        use super::super::constants::*;
        use super::super::pm_paint_style::CS_MOVENOTIFY;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 70, 80, 0, 0, SWP_MOVE]);
        assert!(!drain_queue(&loader).iter().any(|m| m.1 == WM_MOVE), "no CS_MOVENOTIFY: no WM_MOVE");
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let (class, pfn) = wm.get_window(client).map(|w| (w.class_name.clone(), w.pfn_wp)).unwrap();
            wm.register_class(class, pfn, CS_MOVENOTIFY);
        }
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 90, 100, 0, 0, SWP_MOVE]);
        assert_eq!(drain_queue(&loader).into_iter().filter(|m| m.1 == WM_MOVE).collect::<Vec<_>>(),
                   vec![(client, WM_MOVE, 0, 0)], "the client of the moved frame");
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 90, 100, 0, 0, SWP_MOVE]);
        assert!(!drain_queue(&loader).iter().any(|m| m.1 == WM_MOVE), "not moved: nothing");
    }

    /// WinSetWindowPos with SWP_MINIMIZE / SWP_RESTORE (any frame, buttons
    /// or not), the restore and icon positions in the frame's window words,
    /// and WS_MINIMIZED in QWL_STYLE.
    #[test]
    fn test_win_set_window_pos_minimize_and_restore() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        {
            // A client without a window procedure is not asked.
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(client).unwrap().pfn_wp = 0;
            wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_SIZEBORDER;
        }
        let mut vcpu = MockVcpu::new();
        let ushort = |vcpu: &mut MockVcpu, i: i32| call_pmwin(&loader, vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[frame, i as u32]);
        assert_eq!(ushort(&mut vcpu, QWS_XMINIMIZE), 0xFFFF);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MINIMIZE]), 1);
        let style = call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_STYLE as u32]);
        assert_ne!(style & WS_MINIMIZED, 0);
        assert_eq!(style & WS_MAXIMIZED, 0);
        let pos = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(frame).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
        assert_eq!(pos(&loader), (ICON_AREA_GAP, ICON_AREA_GAP, MINIMIZED_CX, MINIMIZED_CY));
        assert_eq!(ushort(&mut vcpu, QWS_XMINIMIZE), ICON_AREA_GAP as u32);
        assert_eq!((ushort(&mut vcpu, QWS_XRESTORE), ushort(&mut vcpu, QWS_YRESTORE)), (50, 60));
        assert_eq!((ushort(&mut vcpu, QWS_CXRESTORE), ushort(&mut vcpu, QWS_CYRESTORE)), (640, 480));
        // Minimizing again has no effect; mutually exclusive flags neither.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MINIMIZE]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MAXIMIZE | SWP_RESTORE]);
        assert_eq!(pos(&loader).2, MINIMIZED_CX);
        // A changed restore width is honoured.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_USHORT, &[frame, QWS_CXRESTORE as u32, 300]);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_RESTORE]);
        assert_eq!(pos(&loader), (50, 60, 300, 480));
        let style = call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_STYLE as u32]);
        assert_eq!(style & (WS_MINIMIZED | WS_MAXIMIZED), 0);
        // Restoring a normal window only moves it as asked.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 7, 8, 0, 0, SWP_RESTORE | SWP_MOVE]);
        assert_eq!(pos(&loader), (7, 8, 300, 480));
        // Maximized, then restored to an explicit position and size.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 0, 0, SWP_MAXIMIZE]);
        assert_eq!(pos(&loader).0, -CHROME_BORDER_W);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 10, 20, 200, 100, SWP_RESTORE | SWP_MOVE | SWP_SIZE]);
        assert_eq!(pos(&loader), (10, 20, 200, 100));
    }

    /// WinSetWindowPos(SWP_SIZE): a frame's client is told its old and new
    /// size with WM_SIZE (then WM_PAINT); another window is told its own;
    /// a size that does not change sends nothing.
    #[test]
    fn test_win_set_window_pos_size_sends_wm_size() {
        use super::super::constants::*;
        use super::super::pm_minmax::pack_size;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let entry = loader.shared.window_mgr.lock_or_recover()
            .get_window(client).unwrap().children[0];
        drain_queue(&loader);
        let mut vcpu = MockVcpu::new();
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 400, 300, SWP_SIZE]);
        let title = chrome_title_height();
        // Shrunk, without CS_SIZEREDRAW: nothing uncovered to paint
        // (pm_paint_style.rs).
        assert_eq!(drain_queue(&loader), vec![
            (client, WM_SIZE, pack_size((640, 480 - title)), pack_size((400, 300 - title))),
        ]);
        // Grown: the uncovered band is painted.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 500, 300, SWP_SIZE]);
        assert_eq!(drain_queue(&loader), vec![
            (client, WM_SIZE, pack_size((400, 300 - title)), pack_size((500, 300 - title))),
            (client, WM_PAINT, 0, 0),
        ]);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().update_rect(client),
                   super::super::pm_rect::Rectl::new(400, 0, 500, 300 - title));
        loader.shared.window_mgr.lock_or_recover().begin_paint(client);
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 400, 300, SWP_SIZE]);
        drain_queue(&loader);
        // Same size again, or a move only: no WM_SIZE.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 5, 5, 400, 300, SWP_SIZE | SWP_MOVE]);
        assert!(drain_queue(&loader).is_empty());
        // A control: WM_SIZE to itself.
        call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_POS, &[entry, 0, 0, 0, 100, 30, SWP_SIZE]);
        assert_eq!(drain_queue(&loader), vec![
            (entry, WM_SIZE, pack_size((200, 25)), pack_size((100, 30))),
            (entry, WM_PAINT, 0, 0),
        ]);
        // A state change sends its own WM_SIZE (after WM_MINMAXFRAME), not this one.
        assert!(matches!(call_pmwin_raw(&loader, ORD_WIN_SET_WINDOW_POS, &[frame, 0, 0, 0, 10, 10, SWP_MAXIMIZE | SWP_SIZE]),
                         ApiResult::MinMaxFrame { .. }));
        assert!(drain_queue(&loader).is_empty());
    }
}
