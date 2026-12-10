// SPDX-License-Identifier: GPL-3.0-or-later
//
// VIO in codepage 1208 (UTF-8), for programs that opted in (ADR-0184 step 2).
//
// The screen keeps one character a cell. A string written in UTF-8 is split
// into characters, not bytes; a wide character (East Asian Wide or
// Fullwidth) takes two cells, its second holding `WIDE_TAIL`, as a DBCS
// character takes a lead and a trail cell. Reads give the cells' characters
// back in UTF-8, so a cell's text may be up to 4 bytes.
//
// Warpine's own (unverified): OS/2 has no UTF-8 process codepage; the width
// table is a coarse one of the Wide / Fullwidth ranges of Unicode's
// `EastAsianWidth.txt` (UAX #11), and combining marks take a cell of their own.

use super::console::VioManager;

/// The character of a wide character's second cell. U+FFFF is a Unicode
/// noncharacter, "reserved for internal use", so no program's text holds it:
/// a written U+FFFF shows as U+FFFD.
pub const WIDE_TAIL: char = '\u{FFFF}';
/// The raw byte kept for a wide character's second cell: a UTF-8
/// continuation byte, never a character of its own.
pub const WIDE_TAIL_RAW: u8 = 0x80;

/// Ranges of characters two cells wide (UAX #11's W and F classes, merged
/// into blocks; Warpine's own approximation).
const WIDE_RANGES: &[(u32, u32)] = &[
    (0x1100, 0x115F),   // Hangul Jamo initial consonants
    (0x231A, 0x231B),   // watch, hourglass
    (0x2329, 0x232A),   // angle brackets
    (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3),
    (0x25FD, 0x25FE), (0x2614, 0x2615), (0x2648, 0x2653), (0x267F, 0x267F),
    (0x2693, 0x2693), (0x26A1, 0x26A1), (0x26AA, 0x26AB), (0x26BD, 0x26BE),
    (0x26C4, 0x26C5), (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA),
    (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26FA, 0x26FA), (0x26FD, 0x26FD),
    (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728), (0x274C, 0x274C),
    (0x274E, 0x274E), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C), (0x2B50, 0x2B50),
    (0x2B55, 0x2B55),
    (0x2E80, 0x303E),   // CJK radicals, Kangxi, ideographic description, CJK symbols
    (0x3041, 0x33FF),   // kana, Bopomofo, Hangul compatibility Jamo, CJK compatibility
    (0x3400, 0x4DBF),   // CJK extension A
    (0x4E00, 0x9FFF),   // CJK unified ideographs
    (0xA000, 0xA4CF),   // Yi
    (0xA960, 0xA97F),   // Hangul Jamo extended A
    (0xAC00, 0xD7A3),   // Hangul syllables
    (0xF900, 0xFAFF),   // CJK compatibility ideographs
    (0xFE10, 0xFE19),   // vertical forms
    (0xFE30, 0xFE6F),   // CJK compatibility forms, small forms
    (0xFF00, 0xFF60),   // fullwidth forms
    (0xFFE0, 0xFFE6),   // fullwidth signs
    (0x16FE0, 0x16FE4), (0x17000, 0x18CFF), (0x1B000, 0x1B2FF),
    (0x1F004, 0x1F004), (0x1F0CF, 0x1F0CF), (0x1F18E, 0x1F18E), (0x1F191, 0x1F19A),
    (0x1F200, 0x1F202), (0x1F210, 0x1F23B), (0x1F240, 0x1F248), (0x1F250, 0x1F251),
    (0x1F260, 0x1F265),
    (0x1F300, 0x1F64F), // pictographs, emoticons
    (0x1F680, 0x1F6FF), // transport and map symbols
    (0x1F7E0, 0x1F7EB),
    (0x1F90C, 0x1F9FF), // supplemental symbols and pictographs
    (0x1FA70, 0x1FAFF),
    (0x20000, 0x2FFFD), // CJK extensions B–F, compatibility supplement
    (0x30000, 0x3FFFD), // CJK extensions G, H
];

/// The cells `ch` takes on a VIO screen: 2 for a wide character, else 1.
pub fn char_cells(ch: char) -> usize {
    let c = ch as u32;
    if c < WIDE_RANGES[0].0 { return 1; }
    let i = WIDE_RANGES.partition_point(|&(_, last)| last < c);
    if WIDE_RANGES.get(i).is_some_and(|&(first, _)| first <= c) { 2 } else { 1 }
}

/// The character a cell keeps for `ch` written by a program: `WIDE_TAIL`
/// is Warpine's, so a written one is U+FFFD.
fn screen_char(ch: char) -> char {
    if ch == WIDE_TAIL { char::REPLACEMENT_CHARACTER } else { ch }
}

/// The raw byte kept for a cell holding `ch`: its UTF-8 encoding's first.
fn lead_byte(ch: char) -> u8 {
    let mut buf = [0u8; 4];
    ch.encode_utf8(&mut buf).as_bytes()[0]
}

/// What feeding a byte to a [`Utf8Assembler`] gave.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Utf8Step {
    /// A sequence was cut short by this byte: show a U+FFFD for it first.
    pub broken: bool,
    /// The character this byte completed (U+FFFD for a byte that starts
    /// none and continues none).
    pub ch: Option<char>,
}

/// UTF-8 bytes arriving one at a time (TTY output split across writes),
/// assembled into characters; an invalid sequence is U+FFFD.
#[derive(Debug, Default, Clone)]
pub struct Utf8Assembler {
    buf: [u8; 4],
    len: usize,
    need: usize,
}

impl Utf8Assembler {
    /// Whether a sequence is waiting for its continuation bytes.
    pub fn pending(&self) -> bool { self.len > 0 }

    /// Drop a waiting sequence, telling whether there was one (to be shown
    /// as U+FFFD).
    pub fn flush(&mut self) -> bool {
        let was = self.pending();
        self.len = 0;
        was
    }

    /// Take one byte.
    pub fn feed(&mut self, b: u8) -> Utf8Step {
        let need = match b {
            0x00..=0x7F => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            0x80..=0xBF if self.pending() => {
                self.buf[self.len] = b;
                self.len += 1;
                if self.len < self.need { return Utf8Step::default(); }
                let ch = std::str::from_utf8(&self.buf[..self.len]).ok().and_then(|s| s.chars().next());
                self.len = 0;
                return Utf8Step { broken: false, ch: Some(ch.unwrap_or(char::REPLACEMENT_CHARACTER)) };
            }
            _ => 0,
        };
        let broken = self.flush();
        match need {
            0 => Utf8Step { broken, ch: Some(char::REPLACEMENT_CHARACTER) },
            1 => Utf8Step { broken, ch: Some(b as char) },
            _ => {
                self.buf[0] = b;
                self.len = 1;
                self.need = need;
                Utf8Step { broken, ch: None }
            }
        }
    }
}

/// The characters of UTF-8 `text` as a screen keeps them (invalid bytes
/// U+FFFD).
pub fn screen_chars(text: &[u8]) -> Vec<char> {
    String::from_utf8_lossy(text).chars().map(screen_char).collect()
}

impl VioManager {
    /// Whether the cell at `idx` is the second cell of a wide character.
    pub(super) fn is_tail(&self, idx: usize) -> bool {
        idx > 0 && self.buffer.get(idx).is_some_and(|c| c.0 == WIDE_TAIL)
            && !idx.is_multiple_of(self.cols.max(1) as usize)
            && self.buffer[idx - 1].0 != WIDE_TAIL && char_cells(self.buffer[idx - 1].0) == 2
    }

    /// Put `ch` into the cell at `idx` (and its tail into the next one when
    /// `wide`), in `attr` or keeping the cells' attributes.
    /// A wide character at the screen's last cell has no room for its tail:
    /// it is put alone.
    fn set_utf8_cell(&mut self, idx: usize, ch: char, wide: bool, attr: Option<u8>) {
        if idx >= self.buffer.len() { return; }
        let wide = wide && idx + 1 < self.buffer.len();
        let a = attr.unwrap_or(self.buffer[idx].1);
        self.buffer[idx] = (ch, a);
        self.raw_bytes[idx] = lead_byte(ch);
        if wide {
            let a = attr.unwrap_or(self.buffer[idx + 1].1);
            self.buffer[idx + 1] = (WIDE_TAIL, a);
            self.raw_bytes[idx + 1] = WIDE_TAIL_RAW;
        }
    }

    /// Blank the halves of wide characters that a write over `start..end`
    /// cut in two; returns the span to show again.
    fn mend_wide(&mut self, start: usize, end: usize) -> std::ops::Range<usize> {
        let (mut from, mut to) = (start, end);
        if start >= end { return start..end; }
        let cols = self.cols.max(1) as usize;
        if start > 0 && start < self.buffer.len() && self.buffer[start].0 != WIDE_TAIL
            && self.buffer[start - 1].0 != WIDE_TAIL && char_cells(self.buffer[start - 1].0) == 2
            && !start.is_multiple_of(cols)
        {
            // The first cell written was a wide character's tail.
            self.buffer[start - 1].0 = ' ';
            self.raw_bytes[start - 1] = b' ';
            from -= 1;
        }
        if end < self.buffer.len() && self.buffer[end].0 == WIDE_TAIL
            && (end == 0 || self.buffer[end - 1].0 == WIDE_TAIL || char_cells(self.buffer[end - 1].0) != 2
                || end.is_multiple_of(cols))
        {
            // A tail whose character the write replaced.
            self.buffer[end].0 = ' ';
            self.raw_bytes[end] = b' ';
            to += 1;
        }
        from..to
    }

    /// Write `chars` from cell `start` on, going on at the next row and
    /// stopping at the end of the screen; a wide character that does not
    /// fit at a row's end leaves a blank there and goes to the next row.
    /// `attr`: the cells' new attribute, else each its own; a slice gives
    /// each character its own. Returns the cells written.
    fn place_utf8(&mut self, start: usize, chars: &[char], attrs: Utf8Attrs) -> std::ops::Range<usize> {
        let cols = self.cols.max(1) as usize;
        let len = self.buffer.len();
        let mut idx = start;
        for (i, &ch) in chars.iter().enumerate() {
            if idx >= len { break; }
            let attr = match attrs {
                Utf8Attrs::Keep => None,
                Utf8Attrs::All(a) => Some(a),
                Utf8Attrs::Each(a) => a.get(i).copied(),
            };
            let ch = screen_char(ch);
            let wide = char_cells(ch) == 2;
            if wide && (idx % cols == cols - 1 || idx + 1 >= len) {
                self.set_utf8_cell(idx, ' ', false, attr);
                idx += 1;
                if idx + 1 >= len { break; }
            }
            self.set_utf8_cell(idx, ch, wide, attr);
            idx += if wide { 2 } else { 1 };
        }
        start..idx.min(len)
    }

    /// `VioWrtCharStrAtt` in UTF-8.
    pub(super) fn write_utf8_att(&mut self, start: usize, text: &[u8], attr: u8) -> std::ops::Range<usize> {
        let written = self.place_utf8(start, &screen_chars(text), Utf8Attrs::All(attr));
        self.mend_wide(written.start, written.end)
    }

    /// `VioWrtCharStr` in UTF-8: the cells keep their attributes.
    pub(super) fn write_utf8_chars(&mut self, start: usize, text: &[u8]) -> std::ops::Range<usize> {
        let written = self.place_utf8(start, &screen_chars(text), Utf8Attrs::Keep);
        self.mend_wide(written.start, written.end)
    }

    /// `VioWrtCellStr` in UTF-8: a character's bytes are spread over
    /// several (byte, attribute) pairs; it takes the first one's attribute.
    pub(super) fn write_utf8_cells(&mut self, start: usize, cells: &[(u8, u8)]) -> std::ops::Range<usize> {
        let mut asm = Utf8Assembler::default();
        let (mut chars, mut attrs) = (Vec::new(), Vec::new());
        let mut first_attr = None;
        for &(b, a) in cells {
            if !asm.pending() { first_attr = Some(a); }
            let step = asm.feed(b);
            if step.broken {
                chars.push(char::REPLACEMENT_CHARACTER);
                attrs.push(first_attr.unwrap_or(a));
                first_attr = Some(a);
            }
            if let Some(ch) = step.ch {
                chars.push(ch);
                attrs.push(first_attr.take().unwrap_or(a));
            }
        }
        if asm.flush() {
            chars.push(char::REPLACEMENT_CHARACTER);
            attrs.push(first_attr.unwrap_or(0x07));
        }
        let written = self.place_utf8(start, &chars, Utf8Attrs::Each(&attrs));
        self.mend_wide(written.start, written.end)
    }

    /// Mend the wide characters a byte write (`VioWrtNCell`, `VioWrtNChar`,
    /// a scroll's fill) cut in two, in UTF-8.
    pub(super) fn mend_utf8(&mut self, span: std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.mend_wide(span.start, span.end)
    }

    /// The cells from `start` on as UTF-8 bytes, each with its cell's
    /// attribute, a wide character's tail cell giving none, up to `max`
    /// bytes (a character that does not fit whole is left out)
    /// (`VioReadCellStr`, `VioReadCharStr`).
    pub(super) fn read_utf8(&self, start: usize, max: usize) -> Vec<(u8, u8)> {
        let mut out = Vec::new();
        for idx in start..self.buffer.len() {
            let (ch, attr) = self.buffer[idx];
            if self.is_tail(idx) { continue; }
            let ch = if ch == WIDE_TAIL { ' ' } else { ch };
            let mut buf = [0u8; 4];
            let bytes = ch.encode_utf8(&mut buf).as_bytes();
            if out.len() + bytes.len() > max { break; }
            out.extend(bytes.iter().map(|&b| (b, attr)));
        }
        out
    }

    /// TTY output of one character in UTF-8 at the cursor, advancing it by
    /// its width; a wide character that does not fit at the row's end
    /// blanks the last cell and goes on at the next row (with wrapping off
    /// it is shown in the last cell alone).
    pub(super) fn put_tty_utf8(&mut self, ch: char, attr: u8, out: &mut super::console::TtyOut) {
        if self.rows == 0 || self.cols == 0 { return; }
        let ch = screen_char(ch);
        self.cursor_row = self.cursor_row.min(self.rows - 1);
        self.cursor_col = self.cursor_col.min(self.cols - 1);
        let mut wide = char_cells(ch) == 2;
        if wide && self.cursor_col + 1 >= self.cols {
            // A screen one column wide has no row a wide character fits:
            // it is shown alone, as with wrapping off (code review
            // 2026-12-11: the wrap wrote its tail past the screen).
            if self.wrap && self.cols >= 2 {
                let idx = self.cursor_row as usize * self.cols as usize + self.cursor_col as usize;
                self.set_utf8_cell(idx, ' ', false, Some(attr));
                self.mend_wide(idx, idx + 1);
                out.text(' ', attr);
                self.cursor_col = 0;
                self.tty_line_feed();
            } else {
                wide = false;
            }
        }
        let idx = self.cursor_row as usize * self.cols as usize + self.cursor_col as usize;
        let width = if wide { 2 } else { 1 };
        self.set_utf8_cell(idx, ch, wide, Some(attr));
        self.mend_wide(idx, idx + width);
        out.text(ch, attr);
        if self.cursor_col as usize + width < self.cols as usize {
            self.cursor_col += width as u16;
        } else if self.wrap {
            self.cursor_col = 0;
            self.tty_line_feed();
        } else {
            out.cursor(self.cursor_row, self.cursor_col);
        }
    }

    /// Change the screen's codepage to or from UTF-8: the cells keep their
    /// characters (a UTF-8 screen has no byte to decode again); leaving
    /// UTF-8, each cell's byte becomes its character's in `cp` (`?` where
    /// it has none) and tail cells blanks.
    pub(super) fn recode_utf8(&mut self, cp: u32) {
        if cp == super::codepage::CP_UTF8 { return; }
        for idx in 0..self.buffer.len() {
            let ch = self.buffer[idx].0;
            if ch == WIDE_TAIL {
                self.buffer[idx].0 = ' ';
                self.raw_bytes[idx] = b' ';
                continue;
            }
            let bytes = super::codepage::cp_encode(ch.encode_utf8(&mut [0u8; 4]), cp);
            self.raw_bytes[idx] = if bytes.len() == 1 { bytes[0] } else { b'?' };
        }
    }
}

/// The attributes `place_utf8` writes with.
#[derive(Clone, Copy)]
enum Utf8Attrs<'a> {
    Keep,
    All(u8),
    Each(&'a [u8]),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::codepage::CP_UTF8;

    fn screen(rows: u16, cols: u16) -> VioManager {
        let mut v = VioManager::new();
        v.sdl_mode = true;
        v.resize(rows, cols);
        v.codepage = CP_UTF8 as u16;
        v
    }

    fn row_text(v: &VioManager, row: usize) -> String {
        let cols = v.cols as usize;
        v.buffer[row * cols..(row + 1) * cols].iter().map(|c| c.0).collect()
    }

    #[test]
    fn wide_characters_take_two_cells() {
        assert_eq!(char_cells('a'), 1);
        assert_eq!(char_cells('é'), 1);
        assert_eq!(char_cells('日'), 2);
        assert_eq!(char_cells('한'), 2);
        assert_eq!(char_cells('Ａ'), 2);
        assert_eq!(char_cells('😀'), 2);
        assert_eq!(char_cells('\u{3000}'), 2);
        assert_eq!(char_cells('\u{303F}'), 1);
        assert_eq!(char_cells('\u{20000}'), 2);
        // The table is sorted and its ranges do not overlap.
        assert!(WIDE_RANGES.windows(2).all(|w| w[0].1 < w[1].0 && w[0].0 <= w[0].1));
    }

    #[test]
    fn the_assembler_joins_split_sequences_and_marks_broken_ones() {
        let mut a = Utf8Assembler::default();
        let bytes = "é日".as_bytes();
        let got: Vec<Utf8Step> = bytes.iter().map(|&b| a.feed(b)).collect();
        assert_eq!(got[1].ch, Some('é'));
        assert_eq!(got[4].ch, Some('日'));
        assert!(got.iter().all(|s| !s.broken));
        // A lead byte cut short by ASCII: U+FFFD, then the ASCII.
        assert_eq!(a.feed(0xE6), Utf8Step::default());
        assert_eq!(a.feed(b'x'), Utf8Step { broken: true, ch: Some('x') });
        // A stray continuation byte and an invalid byte are U+FFFD.
        assert_eq!(a.feed(0x80).ch, Some(char::REPLACEMENT_CHARACTER));
        assert_eq!(a.feed(0xFF).ch, Some(char::REPLACEMENT_CHARACTER));
        // An overlong / surrogate sequence completes as U+FFFD.
        for b in [0xED, 0xA0] { assert_eq!(a.feed(b).ch, None); }
        assert_eq!(a.feed(0x80).ch, Some(char::REPLACEMENT_CHARACTER));
    }

    #[test]
    fn strings_are_split_into_characters_wide_ones_over_two_cells() {
        let mut v = screen(2, 6);
        v.write_char_str_att(0, 0, "a日b".as_bytes(), 0x1E, CP_UTF8);
        assert_eq!(v.buffer[0], ('a', 0x1E));
        assert_eq!(v.buffer[1], ('日', 0x1E));
        assert_eq!(v.buffer[2], (WIDE_TAIL, 0x1E));
        assert_eq!(v.buffer[3], ('b', 0x1E));
        assert_eq!(v.buffer[4].0, ' ', "only 4 cells for 5 bytes");
        // A wide character at a row's end goes to the next row.
        v.write_char_str_att(0, 5, "日".as_bytes(), 0x07, CP_UTF8);
        assert_eq!(v.buffer[5].0, ' ');
        assert_eq!(row_text(&v, 1), "日\u{FFFF}    ");
        // A written U+FFFF is not taken for a tail.
        v.write_char_str_att(1, 3, "\u{FFFF}".as_bytes(), 0x07, CP_UTF8);
        assert_eq!(v.buffer[9].0, char::REPLACEMENT_CHARACTER);
    }

    #[test]
    fn overwriting_half_a_wide_character_blanks_the_other_half() {
        let mut v = screen(1, 6);
        v.write_char_str_att(0, 0, "日本".as_bytes(), 0x07, CP_UTF8);
        v.write_char_str_att(0, 1, b"x", 0x07, CP_UTF8);
        assert_eq!(row_text(&v, 0), " x本\u{FFFF}  ");
        v.write_char_str_att(0, 2, b"y", 0x07, CP_UTF8);
        assert_eq!(row_text(&v, 0), " xy   ");
    }

    #[test]
    fn reads_give_the_characters_in_utf8_with_their_attributes() {
        let mut v = screen(1, 8);
        v.write_cell_str(0, 0, &[(b'a', 1), (0xE6, 2), (0x97, 3), (0xA5, 4), (0xC3, 5), (0xA9, 6)], CP_UTF8);
        assert_eq!(v.buffer[1], ('日', 2), "a character takes its first byte's attribute");
        assert_eq!(v.buffer[3], ('é', 5));
        let cells = v.read_raw_cells(0, 0, 6);
        assert_eq!(cells, [(b'a', 1), (0xE6, 2), (0x97, 2), (0xA5, 2), (0xC3, 5), (0xA9, 5)]);
        // A character that does not fit whole is left out.
        assert_eq!(v.read_raw_cells(0, 0, 3), [(b'a', 1)]);
        assert_eq!(v.read_chars(0, 1, 16), "日é    ".as_bytes());
    }

    #[test]
    fn tty_output_assembles_characters_across_writes() {
        let mut v = screen(2, 4);
        let bytes = "x日".as_bytes();
        v.write_tty(&bytes[..2], CP_UTF8);
        v.write_tty(&bytes[2..], CP_UTF8);
        assert_eq!(&row_text(&v, 0)[..], "x日\u{FFFF} ");
        assert_eq!((v.cursor_row, v.cursor_col), (0, 3));
        // A wide character at the row's end wraps whole.
        v.write_tty("本".as_bytes(), CP_UTF8);
        assert_eq!(v.buffer[3].0, ' ');
        assert_eq!(&row_text(&v, 1)[..], "本\u{FFFF}  ");
        assert_eq!((v.cursor_row, v.cursor_col), (1, 2));
        // A sequence cut by a carriage return is U+FFFD.
        v.write_tty(b"\xE6\r", CP_UTF8);
        assert_eq!(v.buffer[6].0, char::REPLACEMENT_CHARACTER);
    }

    #[test]
    fn leaving_utf8_gives_cells_bytes_of_the_new_codepage() {
        let mut v = screen(1, 4);
        v.write_char_str_att(0, 0, "é日".as_bytes(), 0x07, CP_UTF8);
        v.set_codepage(850);
        assert_eq!(v.raw_bytes[0], 0x82, "é in codepage 850");
        assert_eq!(v.raw_bytes[1], b'?');
        assert_eq!(v.buffer[2].0, ' ', "the tail is a blank");
    }

    /// A wide character on a screen one column wide is shown alone, on
    /// every row, the last one too, and the host does not panic.
    #[test]
    fn a_wide_character_on_a_one_column_screen() {
        for rows in [1u16, 3] {
            let mut v = screen(rows, 1);
            v.write_tty("日".as_bytes(), CP_UTF8);
            // (One row: its wrap scrolls it away at once.)
            if rows > 1 { assert_eq!(v.buffer[0].0, '日', "{rows} rows: shown alone"); }
            // On to the last row and past it (scrolling): no tail anywhere.
            for _ in 0..rows + 2 { v.write_tty("日".as_bytes(), CP_UTF8); }
            assert!(v.buffer.iter().all(|c| c.0 == '日' || c.0 == ' '), "{rows} rows");
        }
        // A line feed on a screen one row high scrolls it, in any codepage
        // (it underflowed in `shift_up`).
        let mut v = screen(1, 4);
        v.codepage = 437;
        v.write_tty(b"ab\r\ncd\r\n", 437);
        assert!(v.buffer.iter().all(|c| c.0 == ' '));
    }
}
