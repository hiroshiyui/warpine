// SPDX-License-Identifier: GPL-3.0-or-later
//
// `VioGetFont` / `VioSetFont`: the text screen's font (ADR-0012 addendum).
//
// After Open Watcom's `bsesub.h` (`VIOFONTINFO`: `cb`, `type`, `cxCell`,
// `cyCell`, `pbData` as a 16:16 pointer, `cbData`; `VGFI_GETCURFONT` 0,
// `VGFI_GETROMFONT` 1) and `bseerr.h` (`ERROR_VIO_FONT` 467). A font is the
// glyphs of the 256 byte values of the screen's code page, one byte a row
// of 8 pels.
//
// Warpine's own choices (unverified, `doc/unverified.md`): the screen's
// cells are 8 × 16 (GNU Unifont, ADR-0012) up to 30 rows, 8 × 14 up to 34
// and 8 × 8 beyond, as VGA's 480 scan lines fit them, or the height a
// `VioSetMode` record's vertical resolution names (`vres / row`, of 8, 14
// or 16); DBCS code pages keep 8 × 16 (round nine C1). The current font
// and `VioSetFont` are of the screen's cells; another size is
// `ERROR_VIO_FONT`. Cells of 8 and 14 pels draw the ROM fonts' glyphs. The ROM fonts
// (`VGFI_GETROMFONT`) come in 8 × 8 (unscii-8), 8 × 14 (Terminus Font) and
// 8 × 16 cells (ADR-0012 addendum 2026-12-16), a character either lacks
// blank. The 8 × 16 "ROM" font is Unifont's glyphs for the code page's
// bytes as the screen draws them; DBCS lead bytes are blank in it, and a
// program's font changes only single-byte characters — DBCS characters keep
// Unifont's 16 × 16 glyphs. A `pbData` of 0 for `VioGetFont` reports the
// size only; `cbData` smaller than the font is `ERROR_VIO_INVALID_LENGTH`.
// The font lasts until the process ends (a code-page change keeps it).

#![forbid(unsafe_code)]

use std::sync::Arc;

use log::debug;

use super::constants::*;
use super::mutex_ext::MutexExt;

/// The ROM fonts of 8 × 8 and 8 × 14 cells (`build.rs`: `ROM_8X8`,
/// `ROM_8X14`).
mod rom {
    include!(concat!(env!("OUT_DIR"), "/font_rom.rs"));
}

/// Cell width and height of the screen's font.
pub const FONT_CELL: (u16, u16) = (8, 16);
/// The cell sizes of the ROM fonts.
pub const ROM_CELLS: [(u16, u16); 3] = [(8, 8), (8, 14), FONT_CELL];
/// The scan lines a text mode's rows fill at most (VGA's 480).
const MAX_SCAN_LINES: u32 = 480;
/// The cell heights a screen has, tallest first.
pub const SCREEN_CELL_HEIGHTS: [u8; 3] = [16, 14, 8];

/// The cells' height of a text mode of `rows` rows: the one `vres` names
/// (`vres / rows`, when it is one of [`SCREEN_CELL_HEIGHTS`]), else the
/// tallest whose rows fit [`MAX_SCAN_LINES`]; 16 for a DBCS code page,
/// whose characters have no smaller glyphs.
pub fn cell_height_for(rows: u16, vres: Option<u16>, dbcs: bool) -> u8 {
    if dbcs || rows == 0 { return FONT_CELL.1 as u8; }
    if let Some(v) = vres.filter(|&v| v != 0 && v % rows == 0)
        && let Ok(h) = u8::try_from(v / rows)
        && SCREEN_CELL_HEIGHTS.contains(&h) {
        return h;
    }
    SCREEN_CELL_HEIGHTS.into_iter().find(|&h| u32::from(rows) * u32::from(h) <= MAX_SCAN_LINES).unwrap_or(8)
}

/// The glyph of `ch` in cells of `rows` pels (8, 14 or 16), a row a byte,
/// in the first `rows` bytes: the ROM font's, or Unifont's reduced when it
/// has none.
pub fn screen_glyph(ch: char, rows: usize) -> [u8; 16] {
    let unifont = crate::gui::text_renderer::get_glyph_for_char(ch);
    let mut out = [0u8; 16];
    let key = ch as u32;
    let found: Option<&[u8]> = match rows {
        8 => rom::ROM_8X8.binary_search_by_key(&key, |e| e.0).ok().map(|i| &rom::ROM_8X8[i].1[..]),
        14 => rom::ROM_8X14.binary_search_by_key(&key, |e| e.0).ok().map(|i| &rom::ROM_8X14[i].1[..]),
        _ => { return unifont; }
    };
    match found {
        Some(g) => out[..rows].copy_from_slice(g),
        None => out[..rows].copy_from_slice(&reduced(&unifont, rows)),
    }
    out
}

/// Bytes of a font of the screen's 8 × 16 cells: 256 glyphs of 16 rows.
pub const FONT_BYTES: usize = 256 * FONT_CELL.1 as usize;
/// `VIOFONTINFO`'s size (packed).
const FONT_INFO_BYTES: u16 = 14;

/// The glyphs the screen draws for the bytes of code page `cp`: blank for a
/// DBCS lead byte.
pub fn rom_font(cp: u32) -> Vec<u8> {
    let mut font = vec![0u8; FONT_BYTES];
    for b in 0..=255u8 {
        if super::locale::is_dbcs_lead_byte(b, cp) { continue; }
        let ch = super::console::VioManager::decode_vio_byte(b, cp);
        let glyph = crate::gui::text_renderer::get_glyph_for_char(ch);
        font[b as usize * 16..][..16].copy_from_slice(&glyph);
    }
    font
}

/// The ROM font of `cell` for code page `cp`: 256 glyphs of `cell.1` rows,
/// blank for a DBCS lead byte or a character the font lacks; None for a
/// cell size without one.
pub fn rom_font_of(cp: u32, cell: (u16, u16)) -> Option<Vec<u8>> {
    fn lookup<const N: usize>(table: &[(u32, [u8; N])], ch: char) -> Option<&[u8; N]> {
        table.binary_search_by_key(&(ch as u32), |e| e.0).ok().map(|i| &table[i].1)
    }
    let rows = match cell {
        FONT_CELL => return Some(rom_font(cp)),
        (8, 8) => 8,
        (8, 14) => 14,
        _ => return None,
    };
    let mut font = vec![0u8; 256 * rows];
    for b in 0..=255u8 {
        if super::locale::is_dbcs_lead_byte(b, cp) { continue; }
        let ch = super::console::VioManager::decode_vio_byte(b, cp);
        let glyph: Option<&[u8]> = if rows == 8 { lookup(rom::ROM_8X8, ch).map(|g| &g[..]) } else { lookup(rom::ROM_8X14, ch).map(|g| &g[..]) };
        let cell = &mut font[b as usize * rows..][..rows];
        match glyph {
            Some(g) => cell.copy_from_slice(g),
            None => cell.copy_from_slice(&reduced(&crate::gui::text_renderer::get_glyph_for_char(ch), rows)),
        }
    }
    Some(font)
}

/// Whether the native ROM font of `rows` rows has `ch` (else it is
/// [`reduced`] from Unifont's); for the coverage test.
#[cfg(test)]
fn rom_font_has(ch: char, rows: usize) -> bool {
    let key = ch as u32;
    match rows {
        8 => rom::ROM_8X8.binary_search_by_key(&key, |e| e.0).is_ok(),
        14 => rom::ROM_8X14.binary_search_by_key(&key, |e| e.0).is_ok(),
        _ => true,
    }
}

/// An 8 × 16 glyph reduced to `rows` rows: each row the OR of the rows it
/// covers, so no stroke is lost.
fn reduced(glyph: &[u8], rows: usize) -> Vec<u8> {
    let src = glyph.len();
    (0..rows).map(|i| {
        let (from, to) = (i * src / rows, ((i + 1) * src).div_ceil(rows).min(src));
        glyph[from..to.max(from + 1)].iter().fold(0, |a, &r| a | r)
    }).collect()
}

/// A `VIOFONTINFO` as read from the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontInfo {
    kind: u16,
    cell: (u16, u16),
    data: u32,
    cb_data: u16,
}

/// Check a request: its size, then the cell size. `Err` is the return code.
fn check_request(cb: u16, cell: (u16, u16), screen: (u16, u16)) -> Result<(), u32> {
    if cb < FONT_INFO_BYTES { return Err(ERROR_VIO_INVALID_LENGTH); }
    if cell != screen { return Err(ERROR_VIO_FONT); }
    Ok(())
}

impl super::Loader {
    /// Read the `VIOFONTINFO` at `p`; its 16:16 `pbData` as a flat address
    /// (0 stays 0; a selector that is no LDT tile is `None`).
    fn read_font_info(&self, p: u32) -> Option<(u16, FontInfo)> {
        // Fields' addresses wrap rather than overflow (code review
        // 2026-12-04); a wrapped one is refused as unreadable.
        let r = |off: u32| self.guest_read::<u16>(p.wrapping_add(off));
        let far = self.guest_read::<u32>(p.wrapping_add(8))?;
        let data = if far == 0 { 0 } else { ldt_flat((far >> 16) as u16, far as u16)? };
        Some((r(0)?, FontInfo { kind: r(2)?, cell: (r(4)?, r(6)?), data, cb_data: r(12)? }))
    }

    /// VioGetFont (VIOCALLS 29): the current font (`VGFI_GETCURFONT`, of
    /// the screen's 8 × 16 cells) or a ROM font (`VGFI_GETROMFONT`, of
    /// 8 × 8, 8 × 14 or 8 × 16 cells) into `pbData`.
    pub(crate) fn vio_get_font(&self, p_info: u32) -> u32 {
        let Some((cb, info)) = self.read_font_info(p_info) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioGetFont(cb={cb}, {info:?})");
        let current = match info.kind {
            VGFI_GETCURFONT => true,
            VGFI_GETROMFONT => false,
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        // The current font's cell size is the screen's; the ROM request
        // names one of the ROM fonts'.
        if cb < FONT_INFO_BYTES { return ERROR_VIO_INVALID_LENGTH; }
        let screen = (FONT_CELL.0, u16::from(self.shared.console_mgr.lock_or_recover().cell_h));
        let cell = if current { screen } else { info.cell };
        if !current && !ROM_CELLS.contains(&cell) { return ERROR_VIO_FONT; }
        let bytes = 256 * usize::from(cell.1);
        let w = |off: u32, v: u16| self.guest_write::<u16>(p_info.wrapping_add(off), v);
        if w(4, cell.0).is_none() || w(6, cell.1).is_none() { return ERROR_VIO_INVALID_PARMS; }
        if info.data != 0 {
            if (info.cb_data as usize) < bytes { return ERROR_VIO_INVALID_LENGTH; }
            let (own, cp) = {
                let console = self.shared.console_mgr.lock_or_recover();
                (console.font.clone().filter(|_| current), u32::from(console.codepage))
            };
            let font = match own {
                Some(f) => f.to_vec(),
                None => rom_font_of(cp, cell).unwrap_or_else(|| vec![0; bytes]),
            };
            if self.guest_write_bytes(info.data, &font).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        if w(12, bytes as u16).is_none() { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// VioSetFont (VIOCALLS 33): draw single-byte characters with the
    /// program's font at `pbData`, of the screen's cells.
    pub(crate) fn vio_set_font(&self, p_info: u32) -> u32 {
        let Some((cb, info)) = self.read_font_info(p_info) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioSetFont(cb={cb}, {info:?})");
        let h = self.shared.console_mgr.lock_or_recover().cell_h;
        if let Err(e) = check_request(cb, info.cell, (FONT_CELL.0, u16::from(h))) { return e; }
        let bytes = 256 * usize::from(h);
        if (info.cb_data as usize) < bytes { return ERROR_VIO_INVALID_LENGTH; }
        if info.data == 0 { return ERROR_VIO_INVALID_PARMS; }
        let Some(font) = self.guest_read_bytes(info.data, bytes) else { return ERROR_VIO_INVALID_PARMS };
        let mut console = self.shared.console_mgr.lock_or_recover();
        // A mode change in between: the font no longer fits the cells.
        if console.cell_h != h { return ERROR_VIO_FONT; }
        console.font = Some(Arc::from(font));
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_is_of_the_screens_cells() {
        assert_eq!(check_request(14, (8, 16), FONT_CELL), Ok(()));
        assert_eq!(check_request(14, (8, 8), FONT_CELL), Err(ERROR_VIO_FONT));
        assert_eq!(check_request(14, (8, 8), (8, 8)), Ok(()), "a 50-row screen's");
        assert_eq!(check_request(14, (16, 16), FONT_CELL), Err(ERROR_VIO_FONT), "no double-cell fonts");
        assert_eq!(check_request(12, (8, 16), FONT_CELL), Err(ERROR_VIO_INVALID_LENGTH));
    }

    /// Round nine C1: 25 and 30 rows in 8 × 16 cells, 34 in 8 × 14, 43 and
    /// 50 in 8 × 8; a vertical resolution names its own; DBCS keeps 16.
    #[test]
    fn a_text_modes_rows_choose_its_cells() {
        for (rows, h) in [(25, 16), (30, 16), (34, 14), (43, 8), (50, 8), (60, 8), (120, 8)] {
            assert_eq!(cell_height_for(rows, None, false), h, "{rows} rows");
        }
        assert_eq!(cell_height_for(28, Some(392), false), 14, "vres 392 over 28 rows");
        assert_eq!(cell_height_for(43, Some(350), false), 8, "vres not a multiple: by the rows");
        assert_eq!(cell_height_for(25, Some(250), false), 16, "10-pel cells do not exist");
        assert_eq!(cell_height_for(50, None, true), 16, "DBCS");
        assert_eq!(screen_glyph('A', 16), crate::gui::text_renderer::get_glyph_for_char('A'));
        let a8 = screen_glyph('A', 8);
        assert!(a8[..8].iter().any(|&r| r != 0) && a8[8..].iter().all(|&r| r == 0));
        assert_eq!(&a8[..8], &rom_font_of(437, (8, 8)).unwrap()[usize::from(b'A') * 8..][..8]);
    }

    /// The ROM fonts of 8 × 8 and 8 × 14 cells (ADR-0012 addendum
    /// 2026-12-16) cover every character of the screen's usual code pages
    /// but the control pictures, as Unifont's does.
    #[test]
    fn rom_fonts_of_other_cells_cover_the_code_pages() {
        for cell in [(8, 8), (8, 14)] {
            for cp in [437u32, 850] {
                let font = rom_font_of(cp, cell).unwrap();
                let rows = usize::from(cell.1);
                assert_eq!(font.len(), 256 * rows);
                // Space, DEL (Terminus draws it blank) and 0xFF (no-break space) are blank.
                let blank: Vec<u8> = (0x20..=0xFFu8).filter(|&b| b != 0x20 && b != 0x7F && b != 0xFF
                    && font[b as usize * rows..][..rows].iter().all(|&r| r == 0)).collect();
                assert!(blank.is_empty(), "{cell:?} cp{cp}: blank glyphs for {blank:02X?}");
                // The native font has all but a few; those are Unifont's, reduced.
                let missing = (0x20..=0xFFu8).filter(|&b| !rom_font_has(super::super::console::VioManager::decode_vio_byte(b, cp), rows)).count();
                assert!(missing <= 4, "{cell:?} cp{cp}: {missing} characters from Unifont");
            }
            let font = rom_font_of(437, cell).unwrap();
            assert!(font[0xDB * usize::from(cell.1)..][..usize::from(cell.1)].iter().all(|&r| r == 0xFF), "{cell:?}: the full block");
        }
        assert_eq!(rom_font_of(437, (8, 16)), Some(rom_font(437)));
        assert_eq!(reduced(&[1, 2, 4, 8, 16, 32, 64, 128, 0, 0, 0, 0, 0, 0, 0, 0x80], 8), vec![3, 12, 48, 192, 0, 0, 0, 0x80]);
        assert_eq!(rom_font_of(437, (8, 10)), None);
    }

    #[test]
    fn the_rom_font_is_the_screens_glyphs() {
        let font = rom_font(437);
        assert_eq!(font.len(), FONT_BYTES);
        let a = &font[b'A' as usize * 16..][..16];
        assert_eq!(a, crate::gui::text_renderer::get_glyph_for_char('A'));
        // CP437 0xDB is the full block.
        assert!(font[0xDB * 16..][..16].iter().all(|&r| r == 0xFF));
    }

    #[test]
    fn dbcs_lead_bytes_are_blank_in_the_rom_font() {
        let font = rom_font(932);
        assert!(font[0x82 * 16..][..16].iter().all(|&r| r == 0));
        assert!(font[b'A' as usize * 16..][..16].iter().any(|&r| r != 0));
    }
}
