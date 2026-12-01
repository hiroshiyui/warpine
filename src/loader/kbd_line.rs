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
// the template's next character, F3 the rest of it, Esc cancels the line,
// Backspace takes the last character back (and the template position with
// it). A terminal sends the keys as escape sequences (`ESC O P` / `ESC [ 1
// 1 ~` F1, `ESC O R` / `ESC [ 1 3 ~` F3, `ESC [ C` →; an `ESC` with
// nothing after it is Esc); the SDL windows as scan codes.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use super::console::HostInput;

/// The editing keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    /// F1 or →: the template's next character.
    CopyOne,
    /// F3: the rest of the template.
    CopyRest,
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
        (true, _, _) => None,
        (false, ESC, _) => Some(KeyIn::Edit(EditKey::Cancel)),
        (false, c, _) => Some(KeyIn::Byte(c)),
    }
}

/// A terminal's bytes as keys: the editing keys' escape sequences decoded,
/// other sequences dropped.
pub struct TermKeys<F: FnMut() -> HostInput> {
    read: F,
    pending: VecDeque<u8>,
}

impl<F: FnMut() -> HostInput> TermKeys<F> {
    pub fn new(read: F) -> Self { TermKeys { read, pending: VecDeque::new() } }

    fn byte(&mut self) -> HostInput {
        match self.pending.pop_front() {
            Some(b) => HostInput::Byte(b),
            None => (self.read)(),
        }
    }

    /// The next byte as it is (binary mode).
    pub fn next_byte(&mut self) -> KeyIn {
        match self.byte() {
            HostInput::Byte(b) => KeyIn::Byte(b),
            HostInput::Empty => KeyIn::Empty,
            HostInput::EndOfInput => KeyIn::End,
        }
    }

    /// The next key.
    pub fn next_key(&mut self) -> KeyIn {
        match self.byte() {
            HostInput::Byte(ESC) => self.escape(),
            HostInput::Byte(b) => KeyIn::Byte(b),
            HostInput::Empty => KeyIn::Empty,
            HostInput::EndOfInput => KeyIn::End,
        }
    }

    /// After an `ESC`: a sequence's key, Esc alone, or nothing (`Empty`)
    /// for a sequence that is no editing key.
    fn escape(&mut self) -> KeyIn {
        let key = |k| KeyIn::Edit(k);
        match self.byte() {
            HostInput::Byte(b'O') => match self.byte() {
                HostInput::Byte(b'P') => key(EditKey::CopyOne),
                HostInput::Byte(b'R') => key(EditKey::CopyRest),
                HostInput::Byte(b'C') => key(EditKey::CopyOne),
                _ => KeyIn::Empty,
            },
            HostInput::Byte(b'[') => {
                // Parameters, then the final byte (0x40–0x7E).
                let mut params = Vec::new();
                loop {
                    match self.byte() {
                        HostInput::Byte(b) if (0x40..=0x7E).contains(&b) => {
                            return match (params.as_slice(), b) {
                                (b"", b'C') => key(EditKey::CopyOne),
                                (b"11", b'~') => key(EditKey::CopyOne),
                                (b"13", b'~') => key(EditKey::CopyRest),
                                _ => KeyIn::Empty,
                            };
                        }
                        HostInput::Byte(b) if params.len() < 16 => params.push(b),
                        _ => return KeyIn::Empty,
                    }
                }
            }
            HostInput::Byte(b) => {
                self.pending.push_back(b);
                key(EditKey::Cancel)
            }
            HostInput::Empty | HostInput::EndOfInput => key(EditKey::Cancel),
        }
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
}

impl LineEditor {
    pub fn new(template: Vec<u8>, max: usize) -> Self {
        LineEditor { line: Vec::new(), template, pos: 0, max }
    }

    pub fn full(&self) -> bool { self.line.len() >= self.max }

    fn push(&mut self, b: u8, echo: &mut Vec<u8>) {
        if self.full() { return; }
        self.line.push(b);
        self.pos += 1;
        echo.push(b);
    }

    /// A character typed; what to echo.
    pub fn char(&mut self, b: u8) -> Vec<u8> {
        let mut echo = Vec::new();
        self.push(b, &mut echo);
        echo
    }

    /// Backspace; what to echo.
    pub fn backspace(&mut self) -> Vec<u8> {
        if self.line.pop().is_none() { return Vec::new(); }
        self.pos = self.pos.saturating_sub(1);
        b"\x08 \x08".to_vec()
    }

    /// An editing key; what to echo.
    pub fn edit(&mut self, key: EditKey) -> Vec<u8> {
        let mut echo = Vec::new();
        match key {
            EditKey::CopyOne => {
                if let Some(&b) = self.template.get(self.pos) { self.push(b, &mut echo); }
            }
            EditKey::CopyRest => {
                while let Some(&b) = self.template.get(self.pos) {
                    if self.full() { break; }
                    self.push(b, &mut echo);
                }
            }
            EditKey::Cancel => {
                for _ in 0..self.line.len() { echo.extend_from_slice(b"\x08 \x08"); }
                self.line.clear();
                self.pos = 0;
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
    fn the_buffer_limits_copies() {
        let mut e = LineEditor::new(b"abcdef".to_vec(), 4);
        e.edit(EditKey::CopyRest);
        assert_eq!(e.line, b"abcd");
        assert!(e.full());
    }

    fn keys(bytes: &[u8]) -> Vec<KeyIn> {
        let mut it = bytes.iter().copied();
        let mut t = TermKeys::new(move || it.next().map_or(HostInput::EndOfInput, HostInput::Byte));
        let mut out = Vec::new();
        loop {
            match t.next_key() {
                KeyIn::End => return out,
                k => out.push(k),
            }
        }
    }

    #[test]
    fn terminal_sequences_are_the_editing_keys() {
        use EditKey::*;
        assert_eq!(keys(b"a\x1bOPb"), [KeyIn::Byte(b'a'), KeyIn::Edit(CopyOne), KeyIn::Byte(b'b')]);
        assert_eq!(keys(b"\x1b[13~\x1b[C\x1b[11~\x1bOR"),
                   [KeyIn::Edit(CopyRest), KeyIn::Edit(CopyOne), KeyIn::Edit(CopyOne), KeyIn::Edit(CopyRest)]);
        assert_eq!(keys(b"\x1b[A\x1b[2;5~x"), [KeyIn::Empty, KeyIn::Empty, KeyIn::Byte(b'x')], "other keys dropped");
        assert_eq!(keys(b"\x1bx"), [KeyIn::Edit(Cancel), KeyIn::Byte(b'x')], "Esc, then a key");
        assert_eq!(keys(b"\x1b"), [KeyIn::Edit(Cancel)]);
    }

    #[test]
    fn sdl_keys_by_scan_code() {
        assert_eq!(sdl_key(0, SCAN_F1, false), Some(KeyIn::Edit(EditKey::CopyOne)));
        assert_eq!(sdl_key(0xE0, SCAN_RIGHT, false), Some(KeyIn::Edit(EditKey::CopyOne)));
        assert_eq!(sdl_key(0, SCAN_F3, false), Some(KeyIn::Edit(EditKey::CopyRest)));
        assert_eq!(sdl_key(ESC, 1, false), Some(KeyIn::Edit(EditKey::Cancel)));
        assert_eq!(sdl_key(0, 0x48, false), None, "↑ is no editing key");
        assert_eq!(sdl_key(0, 0x48, true), Some(KeyIn::Ext(0, 0x48)), "binary: both bytes");
        assert_eq!(sdl_key(b'a', 0x1E, false), Some(KeyIn::Byte(b'a')));
    }
}
