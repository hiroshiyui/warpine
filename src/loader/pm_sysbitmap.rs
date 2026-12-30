// SPDX-License-Identifier: GPL-3.0-or-later

//! `WinGetSysBitmap`: the pictures of PM's own controls and frames for a
//! program that draws such a part itself (ADR-0249, decision 8).
//!
//! They are Warpine's own, drawn by the code that draws the controls, in
//! the system colours of the moment. The numbers (`SBMP_*`) are those of
//! `<pmwin.h>`. What the PM Reference does not say, and is Warpine's choice
//! (`doc/unverified.md`):
//! - the sizes: a scroll bar's breadth, a title-bar button's, 10 pels for
//!   the marks of menus, 16 for the pictures of files;
//! - the check mark and the cascade's arrow have two colours (the mark is
//!   made of 1 bits), so that `WinDrawBitmap` colours them;
//! - `SBMP_CHECKBOXES` is a sheet of 4 columns and 3 rows, from the top
//!   check boxes, radio buttons, three-state boxes: off, on, and both held
//!   down;
//! - the `SBMP_OLD_*` numbers give today's pictures, and there is none for
//!   `SBMP_BTNCORNERS`: Warpine's push buttons have square corners.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_button::{draw_indicator, CHECK_INDETERMINATE, CHECK_OFF, CHECK_ON, INDICATOR_SIZE};
use super::{pm_combo, pm_container, pm_scrollbar, ApiResult, Loader, Painter};
use crate::gui::assets::{icon_argb, icon_host_image, mini_icon_argb, MINI_ICON_SIZE};
use crate::gui::popup_menu::{menu_mark, MENU_MARK_SIDE};
use crate::gui::sdl_renderer::{title_button_picture, ButtonGlyph};
use crate::gui::surface::{DrawOp, HostImage, SmoothShape, Surface};
use std::sync::Arc;

/// A scroll bar's button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look { Up, Down, Disabled }

/// What a system bitmap shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    /// A scroll bar's arrow button: of a vertical bar or not, at its first
    /// end (up, left) or the last.
    Arrow { vertical: bool, first: bool, look: Look },
    /// A title bar's button, held down or not.
    Title(ButtonGlyph, bool),
    /// A menu's check mark, or the arrow of a cascade.
    Menu { cascade: bool },
    /// A combination box's drop-down button.
    DropDown,
    /// The sheet of check boxes and radio buttons.
    CheckBoxes,
    /// A tree's expander, of an open branch or a closed one.
    Expander { open: bool },
    /// The picture of system icon `SPTR_*`, small.
    Icon(u32),
    Drive,
    SizeBox,
}

/// Bits a pel of the pictures in colour.
const DISPLAY_BIT_COUNT: u16 = 24;

/// The columns and rows of [`Picture::CheckBoxes`].
const SHEET: (i32, i32) = (4, 3);

/// The picture of system bitmap `ibm`: `None` for a number that names
/// none, `Some(None)` for one Warpine has no picture of.
fn picture(ibm: u32) -> Option<Option<Picture>> {
    use ButtonGlyph::*;
    let arrow = |vertical, first, look| Picture::Arrow { vertical, first, look };
    Some(Some(match ibm {
        1 | 12 | 25 | 29 => Picture::Title(SysMenu, false),
        30 | 34 => Picture::Title(SysMenu, true),
        2 | 35 => arrow(true, true, Look::Up),
        3 | 36 => arrow(true, false, Look::Up),
        5 | 37 => arrow(false, true, Look::Up),
        4 | 38 => arrow(false, false, Look::Up),
        39 => arrow(true, true, Look::Down),
        40 => arrow(true, false, Look::Down),
        41 => arrow(false, true, Look::Down),
        42 => arrow(false, false, Look::Down),
        43 => arrow(true, true, Look::Disabled),
        44 => arrow(true, false, Look::Disabled),
        45 => arrow(false, true, Look::Disabled),
        46 => arrow(false, false, Look::Disabled),
        6 => Picture::Menu { cascade: false },
        23 => Picture::Menu { cascade: true },
        7 | 48 => Picture::CheckBoxes,
        8 => return Some(None),
        9 | 26 => Picture::Title(Minimize, false),
        31 => Picture::Title(Minimize, true),
        10 | 27 => Picture::Title(Maximize, false),
        32 => Picture::Title(Maximize, true),
        11 | 28 => Picture::Title(Restore, false),
        33 => Picture::Title(Restore, true),
        50 => Picture::Title(Hide, false),
        51 => Picture::Title(Hide, true),
        52 => Picture::Title(Close, false),
        53 => Picture::Title(Close, true),
        15 => Picture::Drive,
        16 => Picture::Icon(SPTR_FILE),
        17 => Picture::Icon(SPTR_FOLDER),
        22 => Picture::Icon(SPTR_PROGRAM),
        18 => Picture::Expander { open: false },
        19 => Picture::Expander { open: true },
        24 => Picture::SizeBox,
        47 => Picture::DropDown,
        _ => return None,
    }))
}

/// A picture drawn already: its size in pels, the picture at one pixel a
/// pel and at the session's scale.
type Drawn = ((i32, i32), HostImage, HostImage);

impl Picture {
    /// The pictures that are not drawn by a control's own painter.
    fn drawn(self, dp: f32) -> Option<Drawn> {
        match self {
            Picture::Title(glyph, pressed) => {
                let (size, pels) = title_button_picture(glyph, pressed, 1.0);
                Some((size, pels, title_button_picture(glyph, pressed, dp).1))
            }
            Picture::Menu { cascade } => Some(((MENU_MARK_SIDE, MENU_MARK_SIDE), menu_mark(cascade, 1.0), menu_mark(cascade, dp))),
            Picture::Icon(sptr) => {
                let side = MINI_ICON_SIZE;
                let argb = mini_icon_argb(sptr)?.to_vec();
                let large = icon_host_image(sptr).map(|i| (*i).clone()).or_else(|| Some(HostImage {
                    w: crate::gui::assets::ICON_SIZE, h: crate::gui::assets::ICON_SIZE, argb: icon_argb(sptr)?.to_vec(),
                }))?;
                Some(((side as i32, side as i32), HostImage { w: side, h: side, argb }, large))
            }
            _ => None,
        }
    }

    /// The size in pels of the pictures a control's painter draws.
    fn size(self) -> (i32, i32) {
        let square = |n| (n, n);
        match self {
            Picture::CheckBoxes => (SHEET.0 * INDICATOR_SIZE, SHEET.1 * INDICATOR_SIZE),
            Picture::Expander { .. } => square(pm_container::EXPANDER),
            Picture::Drive => square(MINI_ICON_SIZE as i32),
            _ => square(super::pm_frame::FRAME_SCROLLBAR_W),
        }
    }

    fn paint(self, p: &Painter, (w, h): (i32, i32)) {
        let ground = |clr| p.fill((0, 0, w - 1, h - 1), p.sys_color(clr));
        match self {
            Picture::Arrow { vertical, first, look } =>
                pm_scrollbar::draw_arrow_button(p, (0, 0, w, h), (vertical, first), look == Look::Down, look != Look::Disabled),
            Picture::DropDown => {
                pm_scrollbar::draw_button(p, (0, 0, w, h), false);
                pm_combo::draw_dropdown_glyph(p, (0, 0, w, h), p.fg);
            }
            Picture::CheckBoxes => {
                ground(SYSCLR_DIALOGBACKGROUND);
                for (row, (radio, on)) in [(false, CHECK_INDETERMINATE), (true, CHECK_ON), (false, CHECK_ON)].into_iter().enumerate() {
                    for (col, (state, pressed)) in [(CHECK_OFF, false), (on, false), (CHECK_OFF, true), (on, true)].into_iter().enumerate() {
                        draw_indicator(p, (col as i32 * INDICATOR_SIZE, row as i32 * INDICATOR_SIZE), radio, state, pressed);
                    }
                }
            }
            Picture::Expander { open } => {
                ground(SYSCLR_WINDOW);
                pm_container::draw_expander(p, (0, 0), open, p.fg);
            }
            Picture::Drive => {
                // A drive's front: its slot and its lamp.
                ground(SYSCLR_WINDOW);
                pm_scrollbar::draw_button(p, (0, 4, w, h - 8), false);
                p.fill((3, h / 2, w - 4, h / 2), p.fg);
                p.fill((w - 5, 6, w - 4, 6), p.fg);
            }
            Picture::SizeBox => {
                ground(SYSCLR_DIALOGBACKGROUND);
                // Three grooves across the lower right corner.
                for k in 1..=3 {
                    let from = (w - 4 * k) as f32;
                    for (shift, clr) in [(0.0, SYSCLR_BUTTONDARK), (-1.2, SYSCLR_BUTTONLIGHT)] {
                        super::smooth(p, SmoothShape::Stroke { x1: from + shift, y1: 0.0, x2: w as f32, y2: (4 * k) as f32 - shift, width: 1.2 },
                                      p.sys_color(clr));
                    }
                }
            }
            // `drawn` makes these.
            Picture::Title(..) | Picture::Menu { .. } | Picture::Icon(_) => {}
        }
    }
}

impl Loader {
    /// `WinGetSysBitmap(hwndDesktop, ibm)`: a new bitmap with the picture,
    /// the program's to delete.
    pub(super) fn win_get_sys_bitmap(&self, tid: u32, desktop: u32, ibm: u32) -> ApiResult {
        if !self.check_desktop_arg(tid, desktop) { return ApiResult::Normal(0); }
        let pic = match picture(ibm) {
            Some(Some(p)) => p,
            Some(None) => return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND),
            None => return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE),
        };
        let dp = self.shared.window_mgr.lock_or_recover().session_scale.dp;
        let drawn = pic.drawn(dp);
        let (cx, cy) = drawn.as_ref().map_or_else(|| pic.size(), |d| d.0);
        let depth = if matches!(pic, Picture::Menu { .. }) { 1 } else { DISPLAY_BIT_COUNT };
        let hbm = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.bitmap_room(cx as u32, cy as u32) {
                drop(wm);
                return self.pm_fail(tid, PMERR_INSUFFICIENT_MEMORY);
            }
            wm.create_bitmap(Surface::new(cx as u32, cy as u32), depth, 1)
        };
        let p = Painter::on_bitmap(self, hbm);
        match drawn {
            Some((_, pels, larger)) => {
                p.fill((0, 0, cx - 1, cy - 1), p.sys_color(SYSCLR_WINDOW));
                let argb = pels.argb.chunks(cx as usize).rev().flatten().copied().collect();
                p.op(DrawOp::BlitAlpha { x: 0, y: 0, w: cx as u32, h: cy as u32, argb, hi: Some(Arc::new(larger)) });
            }
            None => pic.paint(&p, (cx, cy)),
        }
        ApiResult::Normal(hbm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every number of `<pmwin.h>` has its picture (but the push button's
    /// corners), of its size and with something on it.
    #[test]
    fn every_system_bitmap_has_a_picture() {
        let l = Loader::new_mock();
        let get = |ibm: u32| match l.win_get_sys_bitmap(0, HWND_DESKTOP, ibm) { ApiResult::Normal(v) => v, _ => 0 };
        let mut made = std::collections::HashSet::new();
        for ibm in (1..=7).chain(9..=12).chain(15..=19).chain(22..=48).chain(50..=53) {
            let hbm = get(ibm);
            assert!(hbm != 0 && made.insert(hbm), "SBMP {ibm}: a new bitmap each time");
            let wm = l.shared.window_mgr.lock_or_recover();
            let b = &wm.bitmaps[&hbm];
            let s = b.surface.lock_or_recover();
            assert!((8..=60).contains(&s.width) && (8..=60).contains(&s.height), "SBMP {ibm}: {} x {}", s.width, s.height);
            assert!(s.buffer.iter().any(|&p| p != s.buffer[0]), "SBMP {ibm} is empty");
            if b.bit_count == 1 {
                assert!(s.buffer.iter().all(|&p| matches!(p & 0xFF_FFFF, 0 | 0xFF_FFFF)), "SBMP {ibm}: two colours");
            }
        }
        for (ibm, error) in [(8, PMERR_RESOURCE_NOT_FOUND), (0, PMERR_PARAMETER_OUT_OF_RANGE), (13, PMERR_PARAMETER_OUT_OF_RANGE),
                             (49, PMERR_PARAMETER_OUT_OF_RANGE), (54, PMERR_PARAMETER_OUT_OF_RANGE)] {
            assert_eq!((get(ibm), l.shared.pm_errors.take(0) & 0xFFFF), (0, error), "SBMP {ibm}");
        }
    }

    /// A button held down looks otherwise than one that is not, and a
    /// disabled arrow otherwise than both.
    #[test]
    fn a_pressed_button_looks_pressed() {
        let l = Loader::new_mock();
        let pels = |ibm: u32| {
            let ApiResult::Normal(hbm) = l.win_get_sys_bitmap(0, HWND_DESKTOP, ibm) else { panic!() };
            let s = std::sync::Arc::clone(&l.shared.window_mgr.lock_or_recover().bitmaps[&hbm].surface);
            s.lock_or_recover().buffer.clone()
        };
        for (up, down) in [(25, 30), (26, 31), (27, 32), (28, 33), (35, 39), (36, 40), (37, 41), (38, 42), (50, 51), (52, 53)] {
            assert_ne!(pels(up), pels(down), "SBMP {up} and {down}");
        }
        assert_ne!(pels(35), pels(43));
        assert_ne!(pels(39), pels(43));
        assert_ne!(pels(18), pels(19), "plus and minus");
    }

    #[test]
    fn a_full_process_has_no_room_for_a_system_bitmap() {
        let l = Loader::new_mock();
        let side = 4096;
        for _ in 0..super::super::pm_types::MAX_PROCESS_BITMAP_PELS / (side * side) {
            l.shared.window_mgr.lock_or_recover().create_bitmap(Surface::new(side as u32, side as u32), 24, 1);
        }
        assert!(matches!(l.win_get_sys_bitmap(0, HWND_DESKTOP, 35), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INSUFFICIENT_MEMORY);
    }
}
