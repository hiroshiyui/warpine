// SPDX-License-Identifier: GPL-3.0-or-later
//
// The records `VioGetMode`, `VioSetMode`, `VioGetConfig` and the cursor
// type calls give and take (ADR-0251).
//
// A record begins with its length `cb`. The call writes "the number of
// bytes of complete fields" that fit, and says how many; a length of 2
// asks for the size of the whole record (Control Program Reference,
// VioGetMode and VioGetConfig).
//
// Warpine's own choices (unverified, `doc/unverified.md`): a mode's fields
// past the vertical resolution and a configuration's buffer sizes are 0,
// as there is no video memory to address or to save; a mode request
// without columns or rows keeps the screen's; its resolution is a hint for
// the cells' height, never an error; its later fields are not looked at.
#![forbid(unsafe_code)]

use super::constants::*;
use super::we_structs::VIOMODEINFO;

/// The length that asks for the record's whole size.
const ASK_SIZE: u16 = 2;
/// `VioSetMode` needs the length and the type at least.
const MODE_REQUEST_MIN: u16 = 3;
/// `VIOMODEINFO.fbType`: not monochrome; graphics. (Bit 2, no colour
/// burst, "is recorded and returned … but otherwise is ignored".)
pub(super) const VGMT_OTHER: u8 = 0x01;
const VGMT_GRAPHICS: u8 = 0x02;
/// Bit 3, a mode native to an adapter, and the reserved bits 4 to 7.
const VGMT_NATIVE: u8 = 0x08;
const VGMT_RESERVED: u8 = 0xF0;
/// `VIOMODEINFO.color` of 16 colours, a power of two: every text mode's.
const COLORS_16: u8 = 4;
/// The most rows and columns of a text mode.
const MAX_EXTENT: u16 = 255;
/// Where the fields of a `VIOMODEINFO` end, the last one by the program's
/// width.
const MODE_ENDS: [usize; 13] = [2, 3, 4, 6, 8, 10, 12, 13, 14, 18, 22, 26, 30];
/// Where the fields of a `VIOCONFIGINFO` end, its two lists of emulated
/// adapters and displays (a count and one word of bits each) included.
const CONFIG_ENDS: [usize; 16] = [2, 4, 6, 10, 12, 14, 16, 20, 24, 28, 30, 32, 34, 36, 38, 40];
/// `VIOCONFIGINFO`: a VGA with a colour display and 64 KB.
const ADAPTER_VGA: u16 = 3;
const DISPLAY_VGA_COLOR: u16 = 4;
const ADAPTER_MEMORY: u32 = 0x1_0000;
/// The bits of the emulated adapters (CGA, EGA, VGA) and displays (5153,
/// 5154, 8512).
const EMULATED_ADAPTERS: u16 = 0b1110;
const EMULATED_DISPLAYS: u16 = 0b1_0110;
/// `VIOCURSORINFO`: a hidden cursor, the last scan line a cursor may have.
const CURSOR_HIDDEN: u16 = 0xFFFF;
const MAX_CURSOR_LINE: i16 = 31;

/// The size of a `VIOMODEINFO` in the program's memory.
pub(super) fn mode_size(we: bool) -> usize {
    (if we { VIOMODEINFO.size64 } else { VIOMODEINFO.size32 }) as usize
}

/// What of `record`, whose fields end at `ends`, is written for a program
/// that gave the length `cb`.
fn whole_fields(mut record: Vec<u8>, ends: &[usize], cb: u16) -> Result<Vec<u8>, u32> {
    if cb < ASK_SIZE { return Err(ERROR_VIO_INVALID_LENGTH); }
    let room = if cb == ASK_SIZE { 0 } else { usize::from(cb) };
    let size = record.len();
    let fit = ends.iter().copied().chain([size]).filter(|&end| end <= room).max();
    record[..2].copy_from_slice(&(fit.unwrap_or(size) as u16).to_le_bytes());
    record.truncate(fit.unwrap_or(usize::from(ASK_SIZE)));
    Ok(record)
}

/// A text mode: what `VioGetMode` reports and `VioSetMode` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TextMode {
    /// `fbType`: [`VGMT_OTHER`], and bit 2 as it was set.
    pub kind: u8,
    pub cols: u16,
    pub rows: u16,
    /// The vertical resolution; None when a request does not give it.
    pub vres: Option<u16>,
}

impl TextMode {
    /// The bytes of its `VIOMODEINFO` for a program that gave `cb`.
    pub(super) fn record(&self, cb: u16, we: bool) -> Result<Vec<u8>, u32> {
        let mut rec = vec![0, 0, self.kind, COLORS_16];
        for v in [self.cols, self.rows, self.cols.saturating_mul(8), self.vres.unwrap_or(0)] { rec.extend(v.to_le_bytes()); }
        // The format 0 with one attribute a cell.
        rec.extend([0, 1]);
        rec.resize(mode_size(we), 0);
        whole_fields(rec, &MODE_ENDS, cb)
    }

    /// The mode the `VIOMODEINFO` in `bytes` (as many as its `cb` says, or
    /// as there are fields) asks for, `self` being the screen's.
    pub(super) fn asked(self, cb: u16, bytes: &[u8]) -> Result<TextMode, u32> {
        if cb < MODE_REQUEST_MIN { return Err(ERROR_VIO_INVALID_LENGTH); }
        let bytes = &bytes[..bytes.len().min(usize::from(cb))];
        let word = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let kind = bytes.get(2).copied().ok_or(ERROR_VIO_INVALID_PARMS)?;
        if kind & VGMT_RESERVED != 0 { return Err(ERROR_VIO_INVALID_PARMS); }
        let text = kind & (VGMT_OTHER | VGMT_GRAPHICS | VGMT_NATIVE) == VGMT_OTHER;
        let extent = |at: usize, now: u16| match word(at) {
            None => Ok(now),
            Some(n) if (1..=MAX_EXTENT).contains(&n) => Ok(n),
            Some(_) => Err(ERROR_VIO_MODE),
        };
        if !text || bytes.get(3).is_some_and(|&c| c != COLORS_16) { return Err(ERROR_VIO_MODE); }
        Ok(TextMode { kind, cols: extent(4, self.cols)?, rows: extent(6, self.rows)?, vres: word(10) })
    }
}

/// The bytes of `VioGetConfig`'s `VIOCONFIGINFO` for the configuration `id`
/// (0 the current, 1 the primary, the same; there is no second one) for a
/// program that gave `cb`.
pub(super) fn config_record(id: u16, cb: u16) -> Result<Vec<u8>, u32> {
    /// The configuration's number, and the bit of the one at power-up.
    const PRIMARY: u16 = 1;
    const POWER_UP: u16 = 1;
    const LISTS_AT: u16 = 32;
    if id > PRIMARY { return Err(ERROR_VIO_INVALID_PARMS); }
    let mut rec = Vec::new();
    for v in [0, ADAPTER_VGA, DISPLAY_VGA_COLOR] { rec.extend(v.to_le_bytes()); }
    rec.extend(ADAPTER_MEMORY.to_le_bytes());
    for v in [PRIMARY, 0, POWER_UP] { rec.extend(v.to_le_bytes()); }
    // The buffers to save the hardware, the screen and a pop-up's part.
    rec.extend([0; 3 * 4]);
    for v in [LISTS_AT, LISTS_AT + 4, 1, EMULATED_ADAPTERS, 1, EMULATED_DISPLAYS] { rec.extend(v.to_le_bytes()); }
    whole_fields(rec, &CONFIG_ENDS, cb)
}

/// A cursor's type as `VIOCURSORINFO` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CursorType {
    pub start: u8,
    pub end: u8,
    pub visible: bool,
}

impl CursorType {
    /// The type in `record` for cells of `cell_h` scan lines: a line, or a
    /// percentage of the cell given as 0 to -100.
    pub(super) fn from_record(record: [u16; 4], cell_h: u8) -> Result<CursorType, u32> {
        let line = |v: u16| -> Result<u8, u32> {
            match v as i16 {
                n @ 0..=MAX_CURSOR_LINE => Ok(n as u8),
                percent @ -100..=-1 => {
                    let line = (i32::from(-percent) * i32::from(cell_h) + 50) / 100;
                    Ok(line.min(i32::from(cell_h.saturating_sub(1))) as u8)
                }
                _ => Err(ERROR_VIO_INVALID_PARMS),
            }
        };
        let [start, end, width, attr] = record;
        let (start, end) = (line(start)?, line(end)?);
        // "The maximum number supported by the OS/2 base video subsystem is 1."
        if width > 1 { return Err(ERROR_VIO_WIDTH); }
        Ok(CursorType { start, end, visible: attr != CURSOR_HIDDEN })
    }

    /// Its `VIOCURSORINFO`.
    pub(super) fn record(self) -> Vec<u8> {
        [u16::from(self.start), u16::from(self.end), 1, if self.visible { 0 } else { CURSOR_HIDDEN }]
            .iter().flat_map(|v| v.to_le_bytes()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: TextMode = TextMode { kind: VGMT_OTHER, cols: 80, rows: 25, vres: Some(400) };

    /// Whole fields within `cb`, the count said; 2 asks for the size; less
    /// is no length.
    #[test]
    fn a_record_is_as_long_as_the_program_said() {
        for (cb, written) in [(3, 3), (5, 4), (12, 12), (13, 13), (33, 30), (34, 34), (500, 34)] {
            let rec = SCREEN.record(cb, false).unwrap();
            assert_eq!(rec.len(), written, "cb {cb}");
            assert_eq!(u16::from_le_bytes([rec[0], rec[1]]) as usize, written);
        }
        assert_eq!(SCREEN.record(2, false), Ok(vec![34, 0]));
        assert_eq!(SCREEN.record(2, true), Ok(vec![38, 0]));
        assert_eq!(SCREEN.record(37, true).unwrap().len(), 30, "the 64-bit pointer does not fit");
        assert_eq!(SCREEN.record(38, true).unwrap().len(), 38);
        assert_eq!(SCREEN.record(1, false), Err(ERROR_VIO_INVALID_LENGTH));
        assert_eq!(config_record(0, 2), Ok(vec![40, 0]));
        assert_eq!(config_record(0, 11).unwrap().len(), 10);
        assert_eq!(config_record(1, 32).unwrap().len(), 32);
        assert_eq!(config_record(2, 32), Err(ERROR_VIO_INVALID_PARMS), "no second display");
        let all = config_record(0, 99).unwrap();
        let word = |at: usize| usize::from(u16::from_le_bytes([all[at], all[at + 1]]));
        assert_eq!((all.len(), word(word(28)), word(word(30))), (40, 1, 1), "the lists lie at their offsets");
    }

    #[test]
    fn a_mode_request_is_checked() {
        let asked = |cb: u16, f: &dyn Fn(&mut Vec<u8>)| {
            let mut rec = SCREEN.record(34, false).unwrap();
            f(&mut rec);
            SCREEN.asked(cb, &rec)
        };
        assert_eq!(asked(34, &|_| {}), Ok(SCREEN));
        assert_eq!(asked(3, &|r| { r[2] = 5; r[4] = 99 }), Ok(TextMode { kind: 5, vres: None, ..SCREEN }), "the type alone");
        assert_eq!(asked(8, &|r| r[6] = 50), Ok(TextMode { rows: 50, vres: None, ..SCREEN }));
        assert_eq!(asked(2, &|_| {}), Err(ERROR_VIO_INVALID_LENGTH));
        for kind in [0, 2, 3, 9] { assert_eq!(asked(34, &|r| r[2] = kind), Err(ERROR_VIO_MODE), "type {kind}"); }
        assert_eq!(asked(34, &|r| r[2] = 0x11), Err(ERROR_VIO_INVALID_PARMS), "a reserved bit");
        assert_eq!(asked(34, &|r| r[3] = 1), Err(ERROR_VIO_MODE), "two colours");
        assert_eq!(asked(34, &|r| r[4] = 0), Err(ERROR_VIO_MODE), "no columns");
        assert_eq!(asked(34, &|r| r[7] = 1), Err(ERROR_VIO_MODE), "281 rows");
    }

    #[test]
    fn cursor_lines_are_lines_or_percentages() {
        let of = |start: i16, end: i16, width: u16, h: u8| CursorType::from_record([start as u16, end as u16, width, 0], h);
        assert_eq!(of(6, 7, 0, 16), Ok(CursorType { start: 6, end: 7, visible: true }));
        // The page's example: the bottom 10 percent.
        assert_eq!(of(-90, -100, 1, 16), Ok(CursorType { start: 14, end: 15, visible: true }));
        assert_eq!(of(-50, -100, 1, 8), Ok(CursorType { start: 4, end: 7, visible: true }));
        assert_eq!(of(0, 31, 1, 16).map(|c| c.end), Ok(31));
        assert_eq!(of(0, 32, 1, 16), Err(ERROR_VIO_INVALID_PARMS));
        assert_eq!(of(-101, 0, 1, 16), Err(ERROR_VIO_INVALID_PARMS));
        assert_eq!(of(0, 1, 2, 16), Err(ERROR_VIO_WIDTH));
        let hidden = CursorType::from_record([0, 1, 0, CURSOR_HIDDEN], 16).unwrap();
        assert!(!hidden.visible);
        assert_eq!(hidden.record(), [0, 0, 1, 0, 1, 0, 0xFF, 0xFF]);
    }
}
