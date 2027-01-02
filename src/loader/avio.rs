// SPDX-License-Identifier: GPL-3.0-or-later
//
// Advanced VIO (AVIO): VIO presentation spaces of a PM program, drawn into
// a window (round eight C9).
//
// `VioCreatePS` makes a presentation space of `Rows` × `Columns` character
// cells; the VIO calls given its handle (`hvio`) write and read it in
// place of the screen (`Loader::vio_of`); `VioAssociate` ties it to a
// window's device context (`WinOpenWindowDC`), after which "subsequent VIO
// calls to this VIO presentation space will direct output to the specified
// device context" (Control Program Reference, VioAssociate remarks): the
// cells are drawn into the window after each call, and again by
// `VioShowPS`. `VioDestroyPS` frees it, refused while it is associated.
//
// Sources: the Control Program Reference's VioAssociate, VioCreatePS,
// VioDestroyPS, VioGetDeviceCellSize, VioSetDeviceCellSize and VioShowPS
// pages (komh/komh.github.io, os2tk45/cp1), and Open Watcom's `pmavio.h`
// for the 16-bit prototypes and VIOCALLS's ordinals (55 VioAssociate, 56
// VioCreatePS, 58 VioGetDeviceCellSize, 59 VioGetOrg, 61 VioDestroyPS, 63
// VioSetOrg, 65 VioSetDeviceCellSize, 66 VioShowPS).
//
// Warpine's own choices (unverified, `doc/unverified.md`): only the
// VGA-compatible format with one attribute byte (format 0, `AttrBytes`
// 1); another is `ERROR_VIO_INVALID_PARMS`. Cells are 8 × 16 pels, the
// screen's, whatever `VioSetDeviceCellSize` asks ("the cell size closest
// to the specified size is used"). `VioSetOrg` names the cell of the space
// drawn at the window's top-left corner (the reference has no page for it).
// At most
// `MAX_SPACES` spaces a process. The attribute byte's colours are the
// CGA palette's, the high bit a bright background (no blinking).
//
// After the code review of round eight group C: a call repaints only after
// it wrote cells (`WRITE_CALLS`), and only the cells changed since the last
// paint (`changed_cells`); `VioAssociate`, `VioSetOrg` and `VioShowPS`
// repaint the whole. The calls that would change the screen in place of a
// space (`SCREEN_ONLY_CALLS`: `VioSetMode`, `VioGetBuf`, `VioShowBuf`,
// `VioSetFont`, `VioSetState`, `VioSetCp`) refuse a space's handle with
// `ERROR_VIO_INVALID_HANDLE`, and a space draws no cursor: unverified.
// A handle that is neither 0 nor a space's is refused by every call
// (ADR-0251).
// A space whose window was destroyed is no longer associated.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::MutexGuard;

use log::debug;

use super::console::VioManager;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::DeviceContext;
use super::Loader;
use crate::gui::surface::{DrawOp, Pattern};

/// Most presentation spaces a process holds at once (Warpine's bound).
pub const MAX_SPACES: usize = 64;
/// The largest `Rows` and `Columns` ("The maximum value allowed is 255").
pub const MAX_EXTENT: u32 = 255;
/// The cell size in pels: (width, height).
pub const CELL: (u16, u16) = (8, 16);
/// `VioCreatePS`'s VGA-compatible format, with one attribute byte.
pub const FORMAT_VGA: u32 = 0;

/// The VIO calls that write a space's cells, after which an associated
/// space is drawn (their last argument is the handle): VioScrollUp,
/// VioWrtCellStr, VioScrollRt, VioWrtCharStr, VioWrtTTY, VioWrtNAttr,
/// VioScrollLf, VioScrollDn, VioWrtCharStrAtt, VioWrtNCell, VioWrtNChar.
pub const WRITE_CALLS: &[u32] = &[7, 10, 12, 13, 19, 26, 44, 47, 48, 52, 53];
/// The VIO calls whose handle names the screen only, refused a space's:
/// VioSetMode, VioGetBuf, VioSetFont, VioSetCp, VioShowBuf, VioSetState.
pub const SCREEN_ONLY_CALLS: &[u32] = &[22, 31, 33, 42, 43, 51];
/// The VIO calls taking the screen's handle or a space's: VioGetAnsi,
/// VioSetAnsi, VioGetCurPos, VioSetCurPos, VioGetMode, VioReadCellStr,
/// VioGetCurType, VioGetFont, VioReadCharStr, VioSetCurType, VioGetCp,
/// VioGetConfig, VioGetState, VioCheckCharType; and [`WRITE_CALLS`].
pub const ANY_SCREEN_CALLS: &[u32] = &[3, 5, 9, 15, 21, 24, 27, 29, 30, 32, 40, 46, 49, 75];

/// What a space last drew into its window.
struct Shown {
    origin: (u16, u16),
    extent: (u16, u16),
    height: i32,
    cells: Vec<(char, u8)>,
}

/// One VIO presentation space.
pub struct Space {
    /// Its cells, cursor and TTY state, as the screen's.
    pub vio: VioManager,
    /// The window whose device context it is associated with.
    pub hwnd: Option<u32>,
    /// The cell drawn at the window's top-left corner (`VioSetOrg`).
    pub origin: (u16, u16),
    /// What it last drew, for drawing only what changed.
    shown: Option<Shown>,
}

/// A process's presentation spaces by handle.
#[derive(Default)]
pub struct AvioTable {
    spaces: HashMap<u16, Space>,
    last: u16,
}

impl AvioTable {
    /// A new space of `rows` × `cols` cells, its handle; `None` when the
    /// process holds [`MAX_SPACES`].
    pub fn create(&mut self, rows: u16, cols: u16) -> Option<u16> {
        if self.spaces.len() >= MAX_SPACES { return None; }
        let mut vio = VioManager::new();
        vio.resize(rows, cols);
        let mut h = self.last;
        loop {
            h = h.wrapping_add(1);
            if h != 0 && !self.spaces.contains_key(&h) { break; }
        }
        self.last = h;
        self.spaces.insert(h, Space { vio, hwnd: None, origin: (0, 0), shown: None });
        Some(h)
    }

    pub fn get(&self, h: u16) -> Option<&Space> { self.spaces.get(&h) }
    pub fn get_mut(&mut self, h: u16) -> Option<&mut Space> { self.spaces.get_mut(&h) }
    pub fn remove(&mut self, h: u16) -> Option<Space> { self.spaces.remove(&h) }

    /// The space associated with window `hwnd`, if any.
    pub fn of_window(&self, hwnd: u32) -> Option<u16> {
        self.spaces.iter().find(|(_, s)| s.hwnd == Some(hwnd)).map(|(&h, _)| h)
    }
}

/// The screen or a presentation space a VIO call works on, locked.
pub enum VioTarget<'a> {
    Screen(MutexGuard<'a, VioManager>),
    /// The table, locked, and the handle of a space it holds.
    Space(MutexGuard<'a, AvioTable>, u16),
    /// A space another thread destroyed since the handle was checked: a
    /// screen of its own, which nobody sees.
    Gone(Box<VioManager>),
}

impl Deref for VioTarget<'_> {
    type Target = VioManager;
    fn deref(&self) -> &VioManager {
        match self {
            VioTarget::Screen(g) => g,
            // The handle was looked up under this same guard.
            VioTarget::Gone(vio) => vio,
            VioTarget::Space(t, h) => &t.get(*h).expect("a space held under the table's lock").vio,
        }
    }
}

impl DerefMut for VioTarget<'_> {
    fn deref_mut(&mut self) -> &mut VioManager {
        match self {
            VioTarget::Screen(g) => g,
            VioTarget::Gone(vio) => vio,
            VioTarget::Space(t, h) => &mut t.get_mut(*h).expect("a space held under the table's lock").vio,
        }
    }
}

/// The `rows` × `cols` cells of `vio` from cell `origin` on, row by row.
fn visible_cells(vio: &VioManager, origin: (u16, u16), (rows, cols): (u16, u16)) -> Vec<(char, u8)> {
    let mut out = Vec::with_capacity(usize::from(rows) * usize::from(cols));
    for r in 0..usize::from(rows) {
        let start = (usize::from(origin.0) + r) * usize::from(vio.cols) + usize::from(origin.1);
        out.extend_from_slice(&vio.buffer[start..start + usize::from(cols)]);
    }
    out
}

/// The smallest block of cells, (first row, first column, end row, end
/// column), holding every cell that differs between `old` and `new`, both
/// `cols` wide; None when none does.
pub fn changed_cells(old: &[(char, u8)], new: &[(char, u8)], cols: u16) -> Option<(u16, u16, u16, u16)> {
    let cols = usize::from(cols.max(1));
    let mut block: Option<(usize, usize, usize, usize)> = None;
    for (i, _) in old.iter().zip(new).enumerate().filter(|(_, (a, b))| a != b) {
        let (r, c) = (i / cols, i % cols);
        block = Some(match block {
            None => (r, c, r + 1, c + 1),
            Some((r0, c0, r1, c1)) => (r0.min(r), c0.min(c), r1.max(r + 1), c1.max(c + 1)),
        });
    }
    block.map(|(r0, c0, r1, c1)| (r0 as u16, c0 as u16, r1 as u16, c1 as u16))
}

/// The pels of `rows` × `cols` cells of `vio` from cell `origin` on, bottom
/// row first (a blit's source), `glyph` giving each character's 16 rows.
pub fn cell_pels(vio: &VioManager, origin: (u16, u16), (rows, cols): (u16, u16), glyph: impl Fn(char) -> [u8; 16]) -> Vec<Option<u32>> {
    use crate::gui::text_cells::CGA_PALETTE;
    let (cw, ch) = (usize::from(CELL.0), usize::from(CELL.1));
    let (w, h) = (usize::from(cols) * cw, usize::from(rows) * ch);
    let mut pels = vec![Some(CGA_PALETTE[0]); w * h];
    for r in 0..usize::from(rows) {
        let pr = usize::from(origin.0) + r;
        if pr >= usize::from(vio.rows) { break; }
        for c in 0..usize::from(cols) {
            let pc = usize::from(origin.1) + c;
            if pc >= usize::from(vio.cols) { break; }
            let (chr, attr) = vio.buffer[pr * usize::from(vio.cols) + pc];
            let (fg, bg) = (CGA_PALETTE[usize::from(attr & 0x0F)], CGA_PALETTE[usize::from(attr >> 4)]);
            let rows_of = glyph(chr);
            for (gy, bits) in rows_of.iter().enumerate() {
                // Bottom row first: the cell's top row is the highest.
                let y = h - 1 - (r * ch + gy);
                for gx in 0..cw {
                    let on = bits & (0x80 >> gx) != 0;
                    pels[y * w + c * cw + gx] = Some(if on { fg } else { bg });
                }
            }
        }
    }
    pels
}

impl Loader {
    /// The screen, or the presentation space `hvio` names, which
    /// [`Self::vio_handle_refusal`] found.
    pub(super) fn vio_of(&self, hvio: u32) -> VioTarget<'_> {
        let h = hvio as u16;
        if h != 0 {
            let table = self.shared.avio.lock_or_recover();
            return if table.get(h).is_some() { VioTarget::Space(table, h) } else { VioTarget::Gone(Box::default()) };
        }
        VioTarget::Screen(self.shared.console_mgr.lock_or_recover())
    }

    /// The presentation space `hvio`, if it is one: its handle.
    fn space_handle(&self, hvio: u32) -> Option<u16> {
        let h = hvio as u16;
        (h != 0 && self.shared.avio.lock_or_recover().get(h).is_some()).then_some(h)
    }

    /// VioCreatePS (VIOCALLS 56): a presentation space of `rows` × `cols`.
    pub(super) fn vio_create_ps(&self, phvps: u32, rows: u32, cols: u32, format: u32, attr_bytes: u32, reserved: u32) -> u32 {
        let (rows, cols, format, attr_bytes, reserved) = (rows & 0xFFFF, cols & 0xFFFF, format & 0xFFFF, attr_bytes & 0xFFFF, reserved & 0xFFFF);
        debug!("  VioCreatePS({rows} x {cols}, format {format}, {attr_bytes} attribute bytes)");
        if reserved != 0 || !(1..=MAX_EXTENT).contains(&rows) || !(1..=MAX_EXTENT).contains(&cols)
            || format != FORMAT_VGA || attr_bytes != 1 || !self.guest_output_ok(phvps, 2) {
            return ERROR_VIO_INVALID_PARMS;
        }
        let Some(h) = self.shared.avio.lock_or_recover().create(rows as u16, cols as u16) else {
            return ERROR_VIO_INVALID_PARMS;
        };
        self.write_out::<u16>(phvps, h);
        NO_ERROR
    }

    /// VioDestroyPS (VIOCALLS 61).
    pub(super) fn vio_destroy_ps(&self, hvps: u32) -> u32 {
        let mut table = self.shared.avio.lock_or_recover();
        // The table before the window manager, as `avio_paint`.
        let live = |hwnd: u32| self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some();
        match table.get(hvps as u16) {
            None => ERROR_VIO_INVALID_HANDLE,
            Some(s) if s.hwnd.is_some_and(live) => ERROR_VIO_ASSOCIATED_DC,
            Some(_) => { table.remove(hvps as u16); NO_ERROR }
        }
    }

    /// VioAssociate (VIOCALLS 55): tie `hvps` to a window's device context,
    /// or (`hdc` 0) untie it.
    pub(super) fn vio_associate(&self, hdc: u32, hvps: u32) -> u32 {
        let h = hvps as u16;
        if self.space_handle(hvps).is_none() { return ERROR_VIO_INVALID_HANDLE; }
        if hdc == 0 {
            if let Some(s) = self.shared.avio.lock_or_recover().get_mut(h) { s.hwnd = None; }
            return NO_ERROR;
        }
        // "The screen device context is the only kind of device that can be
        // associated": a window's.
        let hwnd = match self.shared.window_mgr.lock_or_recover().dcs.get(&hdc) {
            Some(&DeviceContext::Window(hwnd)) => hwnd,
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        {
            let mut table = self.shared.avio.lock_or_recover();
            // "An associated presentation space or device context cannot be associated."
            if table.of_window(hwnd).is_some() { return ERROR_VIO_ASSOCIATED_DC; }
            match table.get_mut(h) {
                Some(s) if s.hwnd.is_some() => return ERROR_VIO_ASSOCIATED_DC,
                Some(s) => s.hwnd = Some(hwnd),
                None => return ERROR_VIO_INVALID_HANDLE,
            }
        }
        self.avio_paint(h);
        NO_ERROR
    }

    /// VioGetDeviceCellSize (VIOCALLS 58): the cell's height and width in pels.
    pub(super) fn vio_get_device_cell_size(&self, p_height: u32, p_width: u32, hvps: u32) -> u32 {
        // "In OS/2 2.x, hvps cannot be 0."
        if self.space_handle(hvps).is_none() { return ERROR_VIO_INVALID_HANDLE; }
        if !self.guest_output_ok(p_height, 2) || !self.guest_output_ok(p_width, 2) { return ERROR_VIO_INVALID_PARMS; }
        self.write_out::<u16>(p_height, CELL.1);
        self.write_out::<u16>(p_width, CELL.0);
        NO_ERROR
    }

    /// VioSetDeviceCellSize (VIOCALLS 65): "the cell size closest to the
    /// specified size is used" — the only one, 8 × 16.
    pub(super) fn vio_set_device_cell_size(&self, height: u32, width: u32, hvps: u32) -> u32 {
        if self.space_handle(hvps).is_none() { return ERROR_VIO_INVALID_HANDLE; }
        if height & 0xFFFF == 0 || width & 0xFFFF == 0 { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// VioGetOrg (VIOCALLS 59): the cell drawn at the window's top-left.
    pub(super) fn vio_get_org(&self, p_row: u32, p_col: u32, hvps: u32) -> u32 {
        let Some(origin) = self.shared.avio.lock_or_recover().get(hvps as u16).map(|s| s.origin) else {
            return ERROR_VIO_INVALID_HANDLE;
        };
        if !self.guest_output_ok(p_row, 2) || !self.guest_output_ok(p_col, 2) { return ERROR_VIO_INVALID_PARMS; }
        self.write_out::<u16>(p_row, origin.0);
        self.write_out::<u16>(p_col, origin.1);
        NO_ERROR
    }

    /// VioSetOrg (VIOCALLS 63): draw the space from cell (row, col) on.
    pub(super) fn vio_set_org(&self, row: u32, col: u32, hvps: u32) -> u32 {
        let h = hvps as u16;
        {
            let mut table = self.shared.avio.lock_or_recover();
            let Some(s) = table.get_mut(h) else { return ERROR_VIO_INVALID_HANDLE };
            if row & 0xFFFF >= u32::from(s.vio.rows) { return ERROR_VIO_ROW; }
            if col & 0xFFFF >= u32::from(s.vio.cols) { return ERROR_VIO_COL; }
            s.origin = (row as u16, col as u16);
        }
        self.avio_paint(h);
        NO_ERROR
    }

    /// VioShowPS (VIOCALLS 66): draw the space again ("the same function
    /// as VioShowBuf"); the screen (`hvps` 0) draws itself.
    pub(super) fn vio_show_ps(&self, depth: u32, width: u32, cell: u32, hvps: u32) -> u32 {
        if hvps as u16 == 0 { return NO_ERROR; }
        let h = hvps as u16;
        let cells = match self.shared.avio.lock_or_recover().get(h) {
            Some(s) => u32::from(s.vio.rows) * u32::from(s.vio.cols),
            None => return ERROR_VIO_INVALID_HANDLE,
        };
        if cell & 0xFFFF >= cells || depth & 0xFFFF == 0 || width & 0xFFFF == 0 { return ERROR_VIO_INVALID_PARMS; }
        self.avio_paint(h);
        NO_ERROR
    }

    /// Before VIO call `ordinal` on `hvio`: its answer when the handle is
    /// neither the screen's nor a space's, or a space's and the call works
    /// on the screen only (see the module comment).
    pub(super) fn vio_handle_refusal(&self, ordinal: u32, hvio: u32) -> Option<u32> {
        let any = WRITE_CALLS.contains(&ordinal) || ANY_SCREEN_CALLS.contains(&ordinal);
        if (!any && !SCREEN_ONLY_CALLS.contains(&ordinal)) || hvio as u16 == 0 { return None; }
        (!any || self.space_handle(hvio).is_none()).then_some(ERROR_VIO_INVALID_HANDLE)
    }

    /// After VIO call `ordinal` on `hvio`: an associated space shows the
    /// cells it wrote.
    pub(super) fn avio_after_call(&self, ordinal: u32, hvio: u32) {
        if !WRITE_CALLS.contains(&ordinal) { return; }
        let h = hvio as u16;
        if h == 0 { return; }
        let associated = self.shared.avio.lock_or_recover().get(h).is_some_and(|s| s.hwnd.is_some());
        if associated { self.avio_paint_changes(h); }
    }

    /// Draw space `h`'s cells into its window from the window's top-left,
    /// as many as fit.
    fn avio_paint(&self, h: u16) { self.avio_draw(h, true); }

    /// Draw the cells of space `h` changed since it last drew.
    fn avio_paint_changes(&self, h: u16) { self.avio_draw(h, false); }

    fn avio_draw(&self, h: u16, whole: bool) {
        let (hwnd, pels, x, w, top, height) = {
            let mut table = self.shared.avio.lock_or_recover();
            let Some(s) = table.get_mut(h) else { return };
            let Some(hwnd) = s.hwnd else { return };
            // The table before the window manager; a destroyed window is
            // no longer associated (code review).
            let Some((cx, cy)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| (w.cx, w.cy)) else {
                s.hwnd = None;
                s.shown = None;
                return;
            };
            // A mode the program's output set (ESC[=0h) may have left the
            // origin past the space.
            s.origin = (s.origin.0.min(s.vio.rows.saturating_sub(1)), s.origin.1.min(s.vio.cols.saturating_sub(1)));
            let rows = (cy.max(0) as u32).div_ceil(u32::from(CELL.1)).min(u32::from(s.vio.rows - s.origin.0)) as u16;
            let cols = (cx.max(0) as u32).div_ceil(u32::from(CELL.0)).min(u32::from(s.vio.cols - s.origin.1)) as u16;
            if rows == 0 || cols == 0 { s.shown = None; return; }
            let cells = visible_cells(&s.vio, s.origin, (rows, cols));
            let block = match &s.shown {
                Some(was) if !whole && was.origin == s.origin && was.extent == (rows, cols) && was.height == cy => {
                    changed_cells(&was.cells, &cells, cols)
                }
                _ => Some((0, 0, rows, cols)),
            };
            s.shown = Some(Shown { origin: s.origin, extent: (rows, cols), height: cy, cells });
            let Some((r0, c0, r1, c1)) = block else { return };
            let from = (s.origin.0 + r0, s.origin.1 + c0);
            let pels = cell_pels(&s.vio, from, (r1 - r0, c1 - c0), crate::gui::text_cells::get_glyph_for_char);
            let x = i32::from(c0) * i32::from(CELL.0);
            let w = u32::from(c1 - c0) * u32::from(CELL.0);
            let top = cy - i32::from(r1) * i32::from(CELL.1);
            (hwnd, pels, x, w, top, u32::from(r1 - r0) * u32::from(CELL.1))
        };
        let target = self.shared.window_mgr.lock_or_recover().window_draw_target(hwnd);
        self.draw_clipped(target, DrawOp::Blit {
            x, y: top, w, h: height, src: Some(pels),
            rop: ROP_SRCCOPY as u8, pattern: Pattern::solid(0), hi_src: None,
        }, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A space and a window go together one to one, and a space goes only
    /// without its window (`VioAssociate`, `VioDestroyPS`).
    #[test]
    fn an_associated_space_is_neither_destroyed_nor_tied_again() {
        const AT: u32 = 0x0020_0000;
        let l = super::super::Loader::new_mock();
        let space = || { assert_eq!(l.vio_create_ps(AT, 10, 20, 0, 1, 0), NO_ERROR); u32::from(l.guest_read::<u16>(AT).unwrap()) };
        let (a, b) = (space(), space());
        let [first, second] = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.set_handle_slot(1);
            wm.register_class("App".into(), 0x1000, 0);
            let hmq = wm.create_mq(437);
            [0; 2].map(|_| { let hwnd = wm.create_window("App".into(), HWND_DESKTOP, hmq); wm.open_dc(DeviceContext::Window(hwnd)) })
        };
        assert_eq!(l.vio_associate(first, a), NO_ERROR);
        assert_eq!(l.vio_associate(first, b), ERROR_VIO_ASSOCIATED_DC, "the window");
        assert_eq!(l.vio_associate(second, a), ERROR_VIO_ASSOCIATED_DC, "the space");
        assert_eq!(l.vio_destroy_ps(a), ERROR_VIO_ASSOCIATED_DC);
        assert_eq!(l.vio_associate(0, a), NO_ERROR);
        assert_eq!(l.vio_destroy_ps(a), NO_ERROR);
        assert_eq!(l.vio_associate(first, b), NO_ERROR);
    }

    /// Output can set a smaller mode than the origin was given for.
    #[test]
    fn a_smaller_mode_moves_the_origin_into_the_space() {
        const AT: u32 = 0x0020_0000;
        let l = super::super::Loader::new_mock();
        assert_eq!(l.vio_create_ps(AT, 25, 80, 0, 1, 0), NO_ERROR);
        let h = u32::from(l.guest_read::<u16>(AT).unwrap());
        let hdc = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.set_handle_slot(1);
            wm.register_class("App".into(), 0x1000, 0);
            let hmq = wm.create_mq(437);
            let hwnd = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            if let Some(w) = wm.get_window_mut(hwnd) { (w.cx, w.cy) = (100, 100); }
            wm.open_dc(DeviceContext::Window(hwnd))
        };
        assert_eq!(l.vio_associate(hdc, h), NO_ERROR);
        assert_eq!(l.vio_set_org(20, 70, h), NO_ERROR);
        l.shared.avio.lock_or_recover().get_mut(h as u16).unwrap().vio.set_text_mode(10, 40, None);
        l.avio_paint(h as u16);
        assert_eq!(l.shared.avio.lock_or_recover().get(h as u16).unwrap().origin, (9, 39));
    }

    #[test]
    fn spaces_get_their_own_handles_up_to_the_bound() {
        let mut t = AvioTable::default();
        let a = t.create(25, 80).unwrap();
        let b = t.create(10, 40).unwrap();
        assert!(a != 0 && b != 0 && a != b);
        assert_eq!((t.get(b).unwrap().vio.rows, t.get(b).unwrap().vio.cols), (10, 40));
        t.remove(a);
        for _ in 1..MAX_SPACES { t.create(1, 1).unwrap(); }
        assert!(t.create(1, 1).is_none(), "the bound");
        t.get_mut(b).unwrap().hwnd = Some(7);
        assert_eq!(t.of_window(7), Some(b));
    }

    #[test]
    fn cells_become_pels_in_their_colours_from_the_origin() {
        let mut t = AvioTable::default();
        let h = t.create(2, 3).unwrap();
        let vio = &mut t.get_mut(h).unwrap().vio;
        vio.write_cell_str(1, 2, &[(b'A', 0x1E)], 437);
        // A glyph of one full top row.
        let glyph = |c: char| { let mut g = [0u8; 16]; if c == 'A' { g[0] = 0xFF; } g };
        let pels = cell_pels(vio, (1, 2), (1, 1), glyph);
        use crate::gui::text_cells::CGA_PALETTE;
        assert_eq!(pels.len(), 8 * 16);
        // Bottom row first: the glyph's top row is the last pel row.
        assert!(pels[15 * 8..].iter().all(|&p| p == Some(CGA_PALETTE[0xE])), "yellow on the top row");
        assert!(pels[..8].iter().all(|&p| p == Some(CGA_PALETTE[1])), "blue below");
        // Past the space: the black of an empty window.
        let wide = cell_pels(vio, (1, 2), (2, 2), glyph);
        assert_eq!(wide[0], Some(CGA_PALETTE[0]));
    }

    /// Code review of round eight group C: only what changed is drawn.
    #[test]
    fn only_the_changed_block_of_cells_is_drawn_again() {
        let old = vec![(' ', 7u8); 12];
        assert_eq!(changed_cells(&old, &old, 4), None);
        let mut new = old.clone();
        new[5] = ('x', 7);
        assert_eq!(changed_cells(&old, &new, 4), Some((1, 1, 2, 2)), "one cell");
        new[11] = ('y', 7);
        new[2] = (' ', 0x1F);
        assert_eq!(changed_cells(&old, &new, 4), Some((0, 1, 3, 4)), "the block around three");
    }
}
