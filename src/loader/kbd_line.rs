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
// the template position with it). Keys come as `KBDKEYINFO`'s character and scan code: an SDL
// window's as they are, a terminal's escape sequences decoded first
// (`term_keys.rs`), so both read the same (`sdl_key`).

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

/// An SDL window's key (`KbdKeyInfo`'s character and scan code) as
/// `KbdStringIn` reads it: in ASCII mode the editing keys, other extended
/// keys dropped (`None`); in binary mode every key, extended ones as their
/// two bytes.
pub fn sdl_key(ch: u8, scan: u8, binary: bool) -> Option<KeyIn> {
    let extended = ch == 0 || ch == 0xE0;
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

/// A line being typed in ASCII mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEditor {
    pub line: Vec<u8>,
    template: Vec<u8>,
    /// The template's next character for F1 / F3.
    pos: usize,
    max: usize,
    /// Ins: typed characters are inserted before the template's next one.
    inserting: bool,
    /// Per byte of `line`: whether it moved the template position.
    advanced: Vec<bool>,
}

impl LineEditor {
    pub fn new(template: Vec<u8>, max: usize) -> Self {
        LineEditor { line: Vec::new(), template, pos: 0, max, inserting: false, advanced: Vec::new() }
    }

    pub fn full(&self) -> bool { self.line.len() >= self.max }

    /// Appends `b`; `advance`: the template position moves with it.
    fn push(&mut self, b: u8, advance: bool, echo: &mut Vec<u8>) {
        if self.full() { return; }
        self.line.push(b);
        self.advanced.push(advance);
        if advance { self.pos += 1; }
        echo.push(b);
    }

    /// A character typed; what to echo.
    pub fn char(&mut self, b: u8) -> Vec<u8> {
        let mut echo = Vec::new();
        self.push(b, !self.inserting, &mut echo);
        echo
    }

    /// Backspace; what to echo.
    pub fn backspace(&mut self) -> Vec<u8> {
        if self.line.pop().is_none() { return Vec::new(); }
        if self.advanced.pop().unwrap_or(true) { self.pos = self.pos.saturating_sub(1); }
        b"\x08 \x08".to_vec()
    }

    /// An editing key; what to echo.
    pub fn edit(&mut self, key: EditKey) -> Vec<u8> {
        let mut echo = Vec::new();
        match key {
            EditKey::CopyOne => {
                if let Some(&b) = self.template.get(self.pos) { self.push(b, true, &mut echo); }
            }
            EditKey::CopyRest => {
                while let Some(&b) = self.template.get(self.pos) {
                    if self.full() { break; }
                    self.push(b, true, &mut echo);
                }
            }
            EditKey::Skip => {
                if self.pos < self.template.len() { self.pos += 1; }
            }
            EditKey::Insert => self.inserting = !self.inserting,
            EditKey::Cancel => {
                for _ in 0..self.line.len() { echo.extend_from_slice(b"\x08 \x08"); }
                self.line.clear();
                self.advanced.clear();
                self.pos = 0;
                self.inserting = false;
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
