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
// Warpine's own choices (unverified, `doc/unverified.md`): only 8 × 16
// cells exist (the screen's GNU Unifont, ADR-0012); another cell size is
// `ERROR_VIO_FONT`. The "ROM" font is Unifont's glyphs for the code page's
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

/// Cell width and height of Warpine's only font.
pub const FONT_CELL: (u16, u16) = (8, 16);
/// Bytes of a font: 256 glyphs of 16 rows.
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

/// A `VIOFONTINFO` as read from the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontInfo {
    kind: u16,
    cell: (u16, u16),
    data: u32,
    cb_data: u16,
}

/// Check a request: its size, then the cell size. `Err` is the return code.
fn check_request(cb: u16, cell: (u16, u16)) -> Result<(), u32> {
    if cb < FONT_INFO_BYTES { return Err(ERROR_VIO_INVALID_LENGTH); }
    if cell != FONT_CELL { return Err(ERROR_VIO_FONT); }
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

    /// VioGetFont (VIOCALLS 29): the current font (`VGFI_GETCURFONT`) or
    /// the screen's own (`VGFI_GETROMFONT`) of 8 × 16 cells into `pbData`.
    pub(crate) fn vio_get_font(&self, p_info: u32) -> u32 {
        let Some((cb, info)) = self.read_font_info(p_info) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioGetFont(cb={cb}, {info:?})");
        let current = match info.kind {
            VGFI_GETCURFONT => true,
            VGFI_GETROMFONT => false,
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        // The current font's cell size is the only one; the ROM request names it.
        if cb < FONT_INFO_BYTES { return ERROR_VIO_INVALID_LENGTH; }
        if !current && let Err(e) = check_request(cb, info.cell) { return e; }
        let w = |off: u32, v: u16| self.guest_write::<u16>(p_info.wrapping_add(off), v);
        if w(4, FONT_CELL.0).is_none() || w(6, FONT_CELL.1).is_none() { return ERROR_VIO_INVALID_PARMS; }
        if info.data != 0 {
            if (info.cb_data as usize) < FONT_BYTES { return ERROR_VIO_INVALID_LENGTH; }
            let font = {
                let console = self.shared.console_mgr.lock_or_recover();
                match (&console.font, current) {
                    (Some(f), true) => f.to_vec(),
                    _ => rom_font(u32::from(console.codepage)),
                }
            };
            if self.guest_write_bytes(info.data, &font).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        if w(12, FONT_BYTES as u16).is_none() { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// VioSetFont (VIOCALLS 33): draw single-byte characters with the
    /// program's 8 × 16 font at `pbData`.
    pub(crate) fn vio_set_font(&self, p_info: u32) -> u32 {
        let Some((cb, info)) = self.read_font_info(p_info) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioSetFont(cb={cb}, {info:?})");
        if let Err(e) = check_request(cb, info.cell) { return e; }
        if (info.cb_data as usize) < FONT_BYTES { return ERROR_VIO_INVALID_LENGTH; }
        if info.data == 0 { return ERROR_VIO_INVALID_PARMS; }
        let Some(font) = self.guest_read_bytes(info.data, FONT_BYTES) else { return ERROR_VIO_INVALID_PARMS };
        self.shared.console_mgr.lock_or_recover().font = Some(Arc::from(font));
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_8_by_16_cells_exist() {
        assert_eq!(check_request(14, (8, 16)), Ok(()));
        assert_eq!(check_request(14, (8, 8)), Err(ERROR_VIO_FONT));
        assert_eq!(check_request(14, (16, 16)), Err(ERROR_VIO_FONT), "no double-cell fonts");
        assert_eq!(check_request(12, (8, 16)), Err(ERROR_VIO_INVALID_LENGTH));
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
