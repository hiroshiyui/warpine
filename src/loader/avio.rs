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
// A handle a VIO call does not know is the screen, as before AVIO. At most
// `MAX_SPACES` spaces a process. The attribute byte's colours are the
// CGA palette's, the high bit a bright background (no blinking).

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

/// One VIO presentation space.
pub struct Space {
    /// Its cells, cursor and TTY state, as the screen's.
    pub vio: VioManager,
    /// The window whose device context it is associated with.
    pub hwnd: Option<u32>,
    /// The cell drawn at the window's top-left corner (`VioSetOrg`).
    pub origin: (u16, u16),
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
        vio.enable_sdl_mode();
        vio.resize(rows, cols);
        let mut h = self.last;
        loop {
            h = h.wrapping_add(1);
            if h != 0 && !self.spaces.contains_key(&h) { break; }
        }
        self.last = h;
        self.spaces.insert(h, Space { vio, hwnd: None, origin: (0, 0) });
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
}

impl Deref for VioTarget<'_> {
    type Target = VioManager;
    fn deref(&self) -> &VioManager {
        match self {
            VioTarget::Screen(g) => g,
            // The handle was looked up under this same guard.
            VioTarget::Space(t, h) => &t.get(*h).expect("a space held under the table's lock").vio,
        }
    }
}

impl DerefMut for VioTarget<'_> {
    fn deref_mut(&mut self) -> &mut VioManager {
        match self {
            VioTarget::Screen(g) => g,
            VioTarget::Space(t, h) => &mut t.get_mut(*h).expect("a space held under the table's lock").vio,
        }
    }
}

/// The pels of `rows` × `cols` cells of `vio` from cell `origin` on, bottom
/// row first (a blit's source), `glyph` giving each character's 16 rows.
pub fn cell_pels(vio: &VioManager, origin: (u16, u16), (rows, cols): (u16, u16), glyph: impl Fn(char) -> [u8; 16]) -> Vec<Option<u32>> {
    use crate::gui::text_renderer::CGA_PALETTE;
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
    /// The screen, or the presentation space `hvio` names (a handle no
    /// space has is the screen: unverified, see the module comment).
    pub(super) fn vio_of(&self, hvio: u32) -> VioTarget<'_> {
        let h = hvio as u16;
        if h != 0 {
            let table = self.shared.avio.lock_or_recover();
            if table.get(h).is_some() { return VioTarget::Space(table, h); }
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
        match table.get(hvps as u16) {
            None => ERROR_VIO_INVALID_HANDLE,
            Some(s) if s.hwnd.is_some() => ERROR_VIO_ASSOCIATED_DC,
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

    /// After a VIO call on `hvio`: an associated space shows what it did.
    pub(super) fn avio_after_call(&self, hvio: u32) {
        let h = hvio as u16;
        if h == 0 { return; }
        let associated = self.shared.avio.lock_or_recover().get(h).is_some_and(|s| s.hwnd.is_some());
        if associated { self.avio_paint(h); }
    }

    /// Draw space `h`'s cells into its window from the window's top-left,
    /// as many as fit.
    fn avio_paint(&self, h: u16) {
        let (hwnd, pels, w, rows) = {
            let table = self.shared.avio.lock_or_recover();
            let Some(s) = table.get(h) else { return };
            let Some(hwnd) = s.hwnd else { return };
            let Some((cx, cy)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| (w.cx, w.cy)) else { return };
            let rows = (cy.max(0) as u32).div_ceil(u32::from(CELL.1)).min(u32::from(s.vio.rows - s.origin.0)) as u16;
            let cols = (cx.max(0) as u32).div_ceil(u32::from(CELL.0)).min(u32::from(s.vio.cols - s.origin.1)) as u16;
            if rows == 0 || cols == 0 { return; }
            let pels = cell_pels(&s.vio, s.origin, (rows, cols), crate::gui::text_renderer::get_glyph_for_char);
            (hwnd, pels, u32::from(cols) * u32::from(CELL.0), (rows, cy))
        };
        let (rows, cy) = rows;
        let height = u32::from(rows) * u32::from(CELL.1);
        let target = self.shared.window_mgr.lock_or_recover().window_draw_target(hwnd);
        self.draw_clipped(target, DrawOp::Blit {
            x: 0, y: cy - height as i32, w, h: height, src: Some(pels),
            rop: ROP_SRCCOPY as u8, pattern: Pattern::solid(0), hi_src: None,
        }, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        use crate::gui::text_renderer::CGA_PALETTE;
        assert_eq!(pels.len(), 8 * 16);
        // Bottom row first: the glyph's top row is the last pel row.
        assert!(pels[15 * 8..].iter().all(|&p| p == Some(CGA_PALETTE[0xE])), "yellow on the top row");
        assert!(pels[..8].iter().all(|&p| p == Some(CGA_PALETTE[1])), "blue below");
        // Past the space: the black of an empty window.
        let wide = cell_pels(vio, (1, 2), (2, 2), glyph);
        assert_eq!(wide[0], Some(CGA_PALETTE[0]));
    }
}
