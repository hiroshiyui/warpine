// SPDX-License-Identifier: GPL-3.0-or-later
//
// `KbdStringIn`'s line editing in ASCII mode: the keys a line is read
// from, and the template a program passes back.
//
// After the KBD reference's `KbdStringIn` (as EDM/2 gives it): "On the
// next KbdStringIn call the received input length indicates the length of
// the input buffer that can be recalled by the user using the
// line-editing keys. A value of 0 inhibits the line-editing function";
// in binary mode "the extended keys are returned as two-byte strings with
// a leading 0x00 or 0xe0 character". The reference names no editing keys:
// Warpine's are DOS's (unverified, `doc/unverified.md`) — F1 and → copy
// the template's next character, F3 the rest of it, Del skips the
// template's next character, Ins toggles insertion (typed characters then
// leave the template position where it is, until Ins again or the line
// ends), Esc cancels the line, Backspace takes the last character back (and
// the template position with it). Keys come as `KBDKEYINFO`'s character and scan code
// (`key_codes.rs`), a window's and standard input's alike.

#![forbid(unsafe_code)]

/// The editing keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    /// F1 or →: the template's next character.
    CopyOne,
    /// F3: the rest of the template.
    CopyRest,
    /// Del: the template's next character is skipped.
    Skip,
    /// Ins: insertion on or off.
    Insert,
    /// Esc: the line is cancelled.
    Cancel,
}

/// One key for `KbdStringIn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyIn {
    /// A character byte.
    Byte(u8),
    /// An extended key: its lead byte (0x00 or 0xE0) and scan code.
    Ext(u8, u8),
    Edit(EditKey),
    /// No key yet.
    Empty,
    /// Piped input at its end.
    End,
}

/// The scan codes of the editing keys (an SDL window's extended keys).
const SCAN_F1: u8 = 0x3B;
const SCAN_F3: u8 = 0x3D;
const SCAN_RIGHT: u8 = 0x4D;
const SCAN_INS: u8 = 0x52;
const SCAN_DEL: u8 = 0x53;
const ESC: u8 = 0x1B;

/// Whether a key's character and scan code are an extended key: 0x00, or
/// 0xE0 with a scan code. 0xE0 with scan code 0 is a character byte — a
/// UTF-8 or DBCS lead byte typed as text, or CP437's α typed by its code.
pub fn is_extended(ch: u8, scan: u8) -> bool { ch == 0 || (ch == 0xE0 && scan != 0) }

/// An SDL window's key (`KbdKeyInfo`'s character and scan code) as
/// `KbdStringIn` reads it: in ASCII mode the editing keys, other extended
/// keys dropped (`None`); in binary mode every key, extended ones as their
/// two bytes.
pub fn sdl_key(ch: u8, scan: u8, binary: bool) -> Option<KeyIn> {
    let extended = is_extended(ch, scan);
    if binary {
        return Some(if extended { KeyIn::Ext(ch, scan) } else { KeyIn::Byte(ch) });
    }
    match (extended, ch, scan) {
        (true, _, SCAN_F1 | SCAN_RIGHT) => Some(KeyIn::Edit(EditKey::CopyOne)),
        (true, _, SCAN_F3) => Some(KeyIn::Edit(EditKey::CopyRest)),
        (true, _, SCAN_DEL) => Some(KeyIn::Edit(EditKey::Skip)),
        (true, _, SCAN_INS) => Some(KeyIn::Edit(EditKey::Insert)),
        (true, _, _) => None,
        (false, ESC, _) => Some(KeyIn::Edit(EditKey::Cancel)),
        (false, c, _) => Some(KeyIn::Byte(c)),
    }
}

/// The bytes of a UTF-8 sequence its first byte `b` starts (1 for ASCII
/// and for a byte that starts none).
fn utf8_len(b: u8) -> usize {
    match b {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    }
}

fn is_continuation(b: u8) -> bool { (0x80..=0xBF).contains(&b) }

/// How the bytes of a line make characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chars {
    /// A byte each.
    Bytes,
    Utf8,
    /// A double-byte code page (this one), each character as many cells
    /// wide as it has bytes.
    Dbcs(u32),
}

impl Chars {
    fn of(cp: u32) -> Self {
        if cp == super::codepage::CP_UTF8 { Chars::Utf8 }
        else if super::locale::dbcs_lead_ranges(cp).is_empty() { Chars::Bytes }
        else { Chars::Dbcs(cp) }
    }

    /// The bytes of the character `b` starts.
    fn len(self, b: u8) -> usize {
        match self {
            Chars::Bytes => 1,
            Chars::Utf8 => utf8_len(b),
            Chars::Dbcs(cp) => 1 + usize::from(super::locale::is_dbcs_lead_byte(b, cp)),
        }
    }
}

/// A line being typed in ASCII mode.
///
/// In UTF-8 (codepage 1208, ADR-0184) and the double-byte code pages it
/// works by character: a character's
/// bytes go in whole or not at all (one that does not fit is dropped),
/// Backspace takes a whole character back and the template is copied and
/// skipped a character at a time; echoes rub out as many cells as the
/// character took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEditor {
    pub line: Vec<u8>,
    template: Vec<u8>,
    /// The template's next character for F1 / F3.
    pos: usize,
    max: usize,
    /// Ins: typed characters are inserted before the template's next one.
    inserting: bool,
    /// Per byte of `line`: how far it moved the template position.
    advanced: Vec<usize>,
    chars: Chars,
    /// Continuation bytes still to drop of a character that did not fit.
    dropping: usize,
}

impl LineEditor {
    pub fn new(template: Vec<u8>, max: usize) -> Self {
        LineEditor { line: Vec::new(), template, pos: 0, max, inserting: false, advanced: Vec::new(), chars: Chars::Bytes, dropping: 0 }
    }

    /// Characters as codepage `cp` has them, instead of a byte each.
    pub fn codepage(mut self, cp: u32) -> Self {
        self.chars = Chars::of(cp);
        self
    }

    pub fn full(&self) -> bool { self.line.len() >= self.max }

    /// The bytes of the template's character at `pos`.
    fn template_char_len(&self) -> usize {
        let Some(&b) = self.template.get(self.pos) else { return 0 };
        let n = self.chars.len(b);
        if self.chars != Chars::Utf8 { return n.min(self.template.len() - self.pos); }
        let whole = self.template[self.pos..].iter().take(n).skip(1).take_while(|&&c| is_continuation(c)).count() + 1;
        whole.min(n)
    }

    /// Appends `b`, moving the template position by `advance`.
    fn push(&mut self, b: u8, advance: usize, echo: &mut Vec<u8>) {
        if self.full() { return; }
        self.line.push(b);
        self.advanced.push(advance);
        self.pos += advance;
        echo.push(b);
    }

    /// A character typed; what to echo.
    pub fn char(&mut self, b: u8) -> Vec<u8> {
        let mut echo = Vec::new();
        let goes_on = match self.chars {
            Chars::Bytes => false,
            Chars::Utf8 => is_continuation(b),
            // A trail byte can be one that starts a character elsewhere.
            Chars::Dbcs(_) => self.dropping > 0 || self.half_a_character(),
        };
        if goes_on {
            if self.dropping > 0 {
                self.dropping -= 1;
            } else {
                self.push(b, 0, &mut echo);
            }
            return echo;
        }
        self.dropping = 0;
        let n = self.chars.len(b);
        if self.line.len() + n > self.max {
            self.dropping = n - 1;
            return echo;
        }
        let advance = if self.inserting { 0 } else { self.template_char_len().max(1) };
        self.push(b, advance, &mut echo);
        echo
    }

    /// Where the characters of the line start, the last one perhaps without
    /// its trail byte (double-byte code pages).
    fn starts(&self) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(0), |&at| self.line.get(at).map(|&b| at + self.chars.len(b)))
            .take_while(|&at| at < self.line.len())
    }

    /// Whether the line ends in a lead byte whose trail byte is to come.
    fn half_a_character(&self) -> bool {
        self.starts().last().is_some_and(|at| at + self.chars.len(self.line[at]) > self.line.len())
    }

    /// The cells the last character of the line takes on the screen.
    fn last_char_cells(&self, bytes: &[u8]) -> usize {
        if self.chars != Chars::Utf8 { return bytes.len(); }
        std::str::from_utf8(bytes).ok().and_then(|s| s.chars().next())
            .map_or(1, super::vio_utf8::char_cells)
    }

    /// Echo that rubs out `cells` cells.
    fn rub_out(cells: usize) -> Vec<u8> {
        let mut echo = Vec::new();
        echo.extend(std::iter::repeat_n(0x08, cells));
        echo.extend(std::iter::repeat_n(b' ', cells));
        echo.extend(std::iter::repeat_n(0x08, cells));
        echo
    }

    /// Backspace; what to echo.
    pub fn backspace(&mut self) -> Vec<u8> {
        if self.line.is_empty() { return Vec::new(); }
        let n = match self.chars {
            Chars::Bytes => 1,
            Chars::Utf8 => {
                let mut n = 1;
                while n < self.line.len() && n < 4 && is_continuation(self.line[self.line.len() - n]) { n += 1; }
                n
            }
            Chars::Dbcs(_) => self.line.len() - self.starts().last().unwrap_or(0),
        };
        let start = self.line.len() - n;
        let cells = self.last_char_cells(&self.line[start..]);
        self.line.truncate(start);
        let back: usize = self.advanced.drain(start..).sum();
        self.pos = self.pos.saturating_sub(back);
        Self::rub_out(cells)
    }

    /// Copy the template's next character; false at its end or when the
    /// character does not fit.
    fn copy_one(&mut self, echo: &mut Vec<u8>) -> bool {
        let n = self.template_char_len();
        if n == 0 || self.line.len() + n > self.max { return false; }
        let bytes = self.template[self.pos..self.pos + n].to_vec();
        for (i, b) in bytes.into_iter().enumerate() {
            self.push(b, if i == 0 { n } else { 0 }, echo);
        }
        true
    }

    /// An editing key; what to echo.
    pub fn edit(&mut self, key: EditKey) -> Vec<u8> {
        let mut echo = Vec::new();
        match key {
            EditKey::CopyOne => { self.copy_one(&mut echo); }
            EditKey::CopyRest => while self.copy_one(&mut echo) {},
            EditKey::Skip => self.pos += self.template_char_len(),
            EditKey::Insert => self.inserting = !self.inserting,
            EditKey::Cancel => {
                let cells = if self.chars == Chars::Utf8 {
                    String::from_utf8_lossy(&self.line).chars().map(super::vio_utf8::char_cells).sum()
                } else {
                    self.line.len()
                };
                for _ in 0..cells { echo.extend_from_slice(b"\x08 \x08"); }
                self.line.clear();
                self.advanced.clear();
                self.pos = 0;
                self.inserting = false;
                self.dropping = 0;
            }
        }
        echo
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f1_and_f3_copy_the_template() {
        let mut e = LineEditor::new(b"dir c:".to_vec(), 40);
        assert_eq!(e.edit(EditKey::CopyOne), b"d");
        assert_eq!(e.char(b'X'), b"X", "typing takes the template's place");
        assert_eq!(e.edit(EditKey::CopyRest), b"r c:");
        assert_eq!(e.line, b"dXr c:");
        assert!(e.edit(EditKey::CopyOne).is_empty(), "the template is used up");
    }

    #[test]
    fn backspace_moves_back_in_the_template_and_esc_cancels() {
        let mut e = LineEditor::new(b"abc".to_vec(), 40);
        e.edit(EditKey::CopyRest);
        assert_eq!(e.backspace(), b"\x08 \x08");
        assert_eq!(e.edit(EditKey::CopyOne), b"c");
        assert_eq!(e.edit(EditKey::Cancel).len(), 3 * 3);
        assert!(e.line.is_empty());
        assert_eq!(e.edit(EditKey::CopyOne), b"a", "the template from its start again");
    }

    #[test]
    fn del_skips_and_ins_inserts() {
        let mut e = LineEditor::new(b"dir c:".to_vec(), 40);
        e.edit(EditKey::CopyOne);
        assert!(e.edit(EditKey::Skip).is_empty(), "Del echoes nothing");
        assert_eq!(e.edit(EditKey::CopyOne), b"r", "the 'i' was skipped");
        e.edit(EditKey::Insert);
        assert_eq!(e.char(b'/'), b"/");
        assert_eq!(e.char(b'w'), b"w");
        assert_eq!(e.backspace(), b"\x08 \x08", "an inserted byte leaves the template where it is");
        e.edit(EditKey::Insert);
        assert_eq!(e.edit(EditKey::CopyRest), b" c:");
        assert_eq!(e.line, b"dr/ c:");
        assert!(e.edit(EditKey::Skip).is_empty(), "Del past the template's end does nothing");
    }

    #[test]
    fn the_buffer_limits_copies() {
        let mut e = LineEditor::new(b"abcdef".to_vec(), 4);
        e.edit(EditKey::CopyRest);
        assert_eq!(e.line, b"abcd");
        assert!(e.full());
    }

    #[test]
    fn utf8_lines_are_edited_by_character() {
        let mut e = LineEditor::new("é日x".as_bytes().to_vec(), 40).codepage(super::super::codepage::CP_UTF8);
        assert_eq!(e.edit(EditKey::CopyOne), "é".as_bytes(), "a whole character");
        for &b in "本".as_bytes() { e.char(b); }
        assert_eq!(e.line, "é本".as_bytes());
        assert_eq!(e.edit(EditKey::CopyOne), b"x", "typing 本 took 日's place");
        assert_eq!(e.backspace(), b"\x08 \x08");
        assert_eq!(e.backspace(), b"\x08\x08  \x08\x08", "a wide character rubs out two cells");
        assert_eq!(e.line, "é".as_bytes());
        assert_eq!(e.edit(EditKey::CopyRest), "日x".as_bytes(), "the template position went back with it");
        assert_eq!(e.edit(EditKey::Cancel).len(), 4 * 3, "é, 日 (two cells) and x");
        // A character that does not fit is dropped whole.
        let mut e = LineEditor::new(Vec::new(), 3).codepage(super::super::codepage::CP_UTF8);
        e.char(b'a');
        for &b in "日".as_bytes() { e.char(b); }
        assert_eq!(e.line, b"a");
        for &b in "é".as_bytes() { e.char(b); }
        assert_eq!(e.line, "aé".as_bytes());
        assert!(e.full());
    }

    /// A double-byte character is one, whatever its trail byte is.
    #[test]
    fn dbcs_lines_are_edited_by_character() {
        // Shift-JIS: U+8868 is 95 5C, its trail byte a backslash.
        let mut e = LineEditor::new(b"\x95\x5Cx".to_vec(), 6).codepage(932);
        assert_eq!(e.edit(EditKey::CopyOne), b"\x95\x5C", "a whole character");
        for b in *b"a\x83\x81" { e.char(b); }
        assert_eq!(e.line, b"\x95\x5Ca\x83\x81", "a trail byte that is a lead byte elsewhere");
        for b in *b"\x95\x5C" { e.char(b); }
        assert_eq!(e.line, b"\x95\x5Ca\x83\x81", "one that does not fit is dropped whole");
        assert_eq!(e.backspace(), b"\x08\x08  \x08\x08");
        assert_eq!(e.backspace(), b"\x08 \x08");
        assert_eq!(e.line, b"\x95\x5C");
        assert_eq!(e.edit(EditKey::Cancel).len(), 2 * 3);
    }

    #[test]
    fn e0_is_an_extended_key_only_with_a_scan_code() {
        assert!(is_extended(0xE0, SCAN_RIGHT) && is_extended(0, 0));
        assert!(!is_extended(0xE0, 0), "a UTF-8 or DBCS lead byte, or CP437's α");
        assert_eq!(sdl_key(0xE0, 0, false), Some(KeyIn::Byte(0xE0)));
        assert_eq!(sdl_key(0xE0, 0, true), Some(KeyIn::Byte(0xE0)));
    }

    #[test]
    fn sdl_keys_by_scan_code() {
        assert_eq!(sdl_key(0, SCAN_F1, false), Some(KeyIn::Edit(EditKey::CopyOne)));
        assert_eq!(sdl_key(0xE0, SCAN_RIGHT, false), Some(KeyIn::Edit(EditKey::CopyOne)));
        assert_eq!(sdl_key(0, SCAN_F3, false), Some(KeyIn::Edit(EditKey::CopyRest)));
        assert_eq!(sdl_key(ESC, 1, false), Some(KeyIn::Edit(EditKey::Cancel)));
        assert_eq!(sdl_key(0, SCAN_DEL, false), Some(KeyIn::Edit(EditKey::Skip)));
        assert_eq!(sdl_key(0xE0, SCAN_INS, false), Some(KeyIn::Edit(EditKey::Insert)));
        assert_eq!(sdl_key(0, 0x48, false), None, "↑ is no editing key");
        assert_eq!(sdl_key(0, 0x48, true), Some(KeyIn::Ext(0, 0x48)), "binary: both bytes");
        assert_eq!(sdl_key(b'a', 0x1E, false), Some(KeyIn::Byte(b'a')));
    }
}
