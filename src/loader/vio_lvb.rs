// SPDX-License-Identifier: GPL-3.0-or-later
//
// The logical video buffer (LVB): `VioGetBuf`, `VioShowBuf` and
// `VioGetPhysBuf` (ADR-0135).
//
// After the pages of IBM's Control Program Programming Reference (16-bit
// calls): `VioGetBuf` returns
// the 16:16 address and length of a buffer holding the screen's cells
// (character, attribute), which the program changes directly;
// `VioShowBuf(off, cb)` shows the cells `off..off + cb` of it on the
// screen. The buffer gets a tile of its own and an LDT selector
// (ADR-0134); 32-bit programs reach it through the tiling formula (`DosSelToFlat`).
//
// Warpine's own choices (unverified, `doc/unverified.md`): the buffer
// follows what other VIO output does to the screen — after each VIO call,
// and before `VioShowBuf`, the cells the screen changed since the buffer
// last saw them are copied into it, so a program's own writes elsewhere
// in the buffer stay until it shows them; output by other means (`DosWrite`
// to the screen) reaches the buffer at the next VIO call. An offset past the
// buffer is `ERROR_VIO_INVALID_PARMS`; a length past its end is cut there.
// `VioGetPhysBuf` is refused with `ERROR_VIO_EXTENDED_SG`: Warpine's
// screens are windows, never a full-screen session's video memory.

#![forbid(unsafe_code)]

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;

/// One screen cell as the buffer holds it: (character byte, attribute).
type Cell = (u8, u8);

/// A process's logical video buffer.
#[derive(Debug, Clone)]
pub struct Lvb {
    /// Its first byte, at the start of a tile.
    pub base: u32,
    /// The cells the buffer got from the screen at the last sync.
    pub seen: Vec<Cell>,
}

/// The cells of `screen` that differ from `seen`, by index; all of them when
/// the screen's size changed.
fn changed_cells(seen: &[Cell], screen: &[Cell]) -> Vec<(usize, Cell)> {
    if seen.len() != screen.len() {
        return screen.iter().copied().enumerate().collect();
    }
    screen.iter().zip(seen).enumerate()
        .filter(|(_, (now, was))| now != was)
        .map(|(i, (now, _))| (i, *now))
        .collect()
}

/// The most bytes the buffer holds: whole cells within a tile whose length
/// a USHORT (`VioGetBuf`'s `pcbLVB`) can give (code review 2026-12-08: a
/// screen of 32,768 cells or more filled the tile, 65,536 bytes, and its
/// length was given as 0).
const MAX_LVB_BYTES: u32 = u16::MAX as u32 & !1;
const _: () = assert!(MAX_LVB_BYTES <= TILE_SIZE);

/// The buffer's length for a screen of `cells` cells: two bytes a cell, at
/// most [`MAX_LVB_BYTES`].
fn lvb_bytes(cells: usize) -> u32 {
    u32::try_from(cells).unwrap_or(u32::MAX).saturating_mul(2).min(MAX_LVB_BYTES)
}

/// The cells `off..off + cb` of a buffer of `len` bytes, as the range of
/// whole cells to show: `None` for an offset past the end; the length is
/// cut at the end and an odd offset starts at its cell.
fn show_range(off: u32, cb: u32, len: u32) -> Option<std::ops::Range<usize>> {
    if off >= len { return None; }
    let first = off / 2;
    let end = off.saturating_add(cb).min(len).div_ceil(2);
    Some(first as usize..end as usize)
}

impl super::Loader {
    /// VioGetBuf (VIOCALLS 31): the buffer's 16:16 address into `p_lvb`
    /// and its length into `p_cb`; the first call allocates it.
    pub(crate) fn vio_get_buf(&self, p_lvb: u32, p_cb: u32) -> u32 {
        if !self.guest_output_ok(p_lvb, 4) || !self.guest_output_ok(p_cb, 2) { return ERROR_VIO_INVALID_PARMS; }
        let has_lvb = self.shared.console_mgr.lock_or_recover().lvb.is_some();
        if !has_lvb {
            // Allocated outside the console lock (mem_mgr is level 2).
            let Some(base) = self.shared.mem_mgr.lock_or_recover().alloc_tile_aligned(TILE_SIZE) else {
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            let mut console = self.shared.console_mgr.lock_or_recover();
            if console.lvb.is_some() {
                drop(console);
                self.shared.mem_mgr.lock_or_recover().free(base); // another thread was first
            } else {
                console.lvb = Some(Lvb { base, seen: Vec::new() });
            }
        }
        self.lvb_sync();
        let console = self.shared.console_mgr.lock_or_recover();
        let Some(lvb) = console.lvb.as_ref() else { return ERROR_VIO_INVALID_PARMS };
        let len = lvb_bytes(lvb.seen.len());
        let far = u32::from(ldt_selector(lvb.base)) << 16;
        self.write_out::<u32>(p_lvb, far);
        self.write_out::<u16>(p_cb, len as u16);
        debug!("  VioGetBuf -> {far:#010x}, {len} bytes");
        NO_ERROR
    }

    /// Copy the screen cells changed since the last sync into the buffer;
    /// a new screen size rewrites it whole and sets its selector's limit.
    pub(crate) fn lvb_sync(&self) {
        let mut console = self.shared.console_mgr.lock_or_recover();
        let screen: Vec<Cell> = console.raw_bytes.iter().zip(&console.buffer).map(|(&b, &(_, a))| (b, a)).collect();
        let Some(lvb) = console.lvb.as_mut() else { return };
        let resized = lvb.seen.len() != screen.len();
        let max_cells = (MAX_LVB_BYTES / 2) as usize;
        for (i, (ch, attr)) in changed_cells(&lvb.seen, &screen) {
            if i >= max_cells { break; }
            // Warpine's own block (VioGetBuf allocated it); write_out logs
            // the program freeing it under us.
            self.write_out::<u16>(lvb.base.wrapping_add((i as u32).wrapping_mul(2)), u16::from_le_bytes([ch, attr]));
        }
        if resized {
            self.set_ldt_tile(lvb.base, (lvb_bytes(screen.len()).max(1) - 1) as u16, false);
        }
        lvb.seen = screen;
    }

    /// VioShowBuf (VIOCALLS 43): show the buffer's bytes `off..off + cb`.
    /// It "is ignored unless issued by a process that has previously called
    /// VioGetBuf".
    pub(crate) fn vio_show_buf(&self, off: u32, cb: u32) -> u32 {
        self.lvb_sync();
        let cp = self.vio_codepage();
        let mut console = self.shared.console_mgr.lock_or_recover();
        let Some(lvb) = console.lvb.as_ref() else { return NO_ERROR };
        let Some(range) = show_range(off, cb, lvb_bytes(lvb.seen.len())) else { return ERROR_VIO_INVALID_PARMS };
        if range.is_empty() { return NO_ERROR; }
        let Some(bytes) = self.guest_read_bytes(lvb.base.wrapping_add((range.start as u32).wrapping_mul(2)), 2 * range.len()) else {
            return ERROR_VIO_INVALID_PARMS;
        };
        let cells: Vec<Cell> = bytes.as_chunks::<2>().0.iter().map(|&[ch, attr]| (ch, attr)).collect();
        let cols = console.cols.max(1) as usize;
        let (row, col) = ((range.start / cols) as u16, (range.start % cols) as u16);
        console.write_byte_cells(row, col, &cells, cp);
        if let Some(lvb) = console.lvb.as_mut() {
            lvb.seen[range].copy_from_slice(&cells);
        }
        NO_ERROR
    }

    /// VioGetPhysBuf (VIOCALLS 2): refused — there is no full-screen video
    /// memory to give.
    pub(crate) fn vio_get_phys_buf(&self) -> u32 {
        debug!("  VioGetPhysBuf -> ERROR_VIO_EXTENDED_SG");
        ERROR_VIO_EXTENDED_SG
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Before VioGetBuf there is nothing to show, which is no error; a
    /// place that cannot be written makes no buffer.
    #[test]
    fn show_buf_waits_for_get_buf() {
        let l = super::super::Loader::new_mock();
        assert_eq!(l.vio_show_buf(0, 2), NO_ERROR);
        assert_eq!(l.vio_get_buf(0x2000, 0), ERROR_VIO_INVALID_PARMS);
        assert!(l.shared.console_mgr.lock_or_recover().lvb.is_none());
        assert_eq!(l.vio_get_buf(0x2000, 0x2010), NO_ERROR);
        assert_eq!(l.vio_show_buf(0xFFFF, 2), ERROR_VIO_INVALID_PARMS);
    }

    #[test]
    fn only_changed_cells_are_copied() {
        let seen = [(b'a', 7), (b'b', 7), (b'c', 7)];
        let screen = [(b'a', 7), (b'X', 7), (b'c', 0x1E)];
        assert_eq!(changed_cells(&seen, &screen), vec![(1, (b'X', 7)), (2, (b'c', 0x1E))]);
        assert!(changed_cells(&screen, &screen).is_empty());
    }

    #[test]
    fn a_new_screen_size_copies_every_cell() {
        let screen = [(b'a', 7), (b'b', 7)];
        assert_eq!(changed_cells(&[], &screen).len(), 2);
    }

    #[test]
    fn the_buffer_is_two_bytes_a_cell_within_a_tile() {
        assert_eq!(lvb_bytes(80 * 25), 4000);
        assert_eq!(lvb_bytes(32_767), 65_534);
        // Its length fits pcbLVB's USHORT, and is never 0 for a screen.
        for cells in [32_768, 200 * 200, 1 << 20, usize::MAX] {
            assert_eq!(lvb_bytes(cells), 65_534, "{cells} cells");
            assert_ne!(lvb_bytes(cells) as u16, 0);
        }
    }

    #[test]
    fn show_ranges_cover_whole_cells() {
        assert_eq!(show_range(0, 4000, 4000), Some(0..2000));
        assert_eq!(show_range(160, 20, 4000), Some(80..90));
        assert_eq!(show_range(3, 2, 4000), Some(1..3), "an odd offset starts at its cell");
        assert_eq!(show_range(3990, 100, 4000), Some(1995..2000), "cut at the end");
        assert_eq!(show_range(10, 0, 4000), Some(5..5));
        assert_eq!(show_range(4000, 2, 4000), None);
    }
}
