// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A terminal's keys as OS/2 keys (`KBDKEYINFO`'s character, scan code
//! and shift state): characters, and the escape sequences a terminal
//! sends for function, cursor and editing keys decoded into extended keys
//! — character 0x00 and the PC BIOS's extended scan code.
//!
//! Sources:
//! - the sequences, xterm's *Control Sequences*
//!   (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>): F1–F4
//!   `SS3 P`–`S`, F5–F12 `CSI 15~` … `CSI 24~`, the cursor keys `CSI A`–`D`
//!   (`SS3 A`–`D` in application mode), Home / End `CSI H` / `F` or
//!   `CSI 1~` / `4~`, Ins / Del / PgUp / PgDn `CSI 2~` / `3~` / `5~` / `6~`,
//!   and the modifiers as a parameter before the final byte (2 Shift,
//!   3 Alt, 5 Control …: one plus Shift 1, Alt 2, Control 4); also the
//!   Linux console's F1–F5, `CSI [ A`–`E`;
//! - the codes, the PC BIOS's extended keys (HelpPC's *Keyboard Scan
//!   Codes*, <https://www.stanislavs.org/helppc/scan_codes.html>): F1–F10
//!   0x3B–0x44, with Shift 0x54–, Control 0x5E–, Alt 0x68–; F11 / F12
//!   0x85 / 0x86, 0x87 / 0x88, 0x89 / 0x8A, 0x8B / 0x8C; the cursor and
//!   editing keys plain, with Control and with Alt;
//! - the shift state bits, `KBDSTF_LEFTSHIFT` 0x0002, `KBDSTF_CONTROL`
//!   0x0004, `KBDSTF_ALT` 0x0008 (Open Watcom's `bsesub.h`).
//!
//! Warpine's own (unverified, `doc/unverified.md`): a cursor or editing
//! key with Shift has its plain code (HelpPC's shifted column is the
//! keypad's digits) and the shift state; an `ESC` followed by a byte that
//! starts no sequence is Esc, the byte read next; a sequence Warpine does
//! not know is dropped.

#![forbid(unsafe_code)]

pub const KBDSTF_LEFTSHIFT: u16 = 0x0002;
pub const KBDSTF_CONTROL: u16 = 0x0004;
pub const KBDSTF_ALT: u16 = 0x0008;
pub const KBDSTF_SCROLLLOCK_ON: u16 = 0x0010;
pub const KBDSTF_NUMLOCK_ON: u16 = 0x0020;
pub const KBDSTF_CAPSLOCK_ON: u16 = 0x0040;
/// The lock keys' "on" bits of the shift state.
pub const KBDSTF_LOCKS: u16 = KBDSTF_SCROLLLOCK_ON | KBDSTF_NUMLOCK_ON | KBDSTF_CAPSLOCK_ON;

/// The shift state's lock bits for the host's lock keys.
pub fn lock_bits(caps: bool, num: bool, scroll: bool) -> u16 {
    (if caps { KBDSTF_CAPSLOCK_ON } else { 0 })
        | (if num { KBDSTF_NUMLOCK_ON } else { 0 })
        | (if scroll { KBDSTF_SCROLLLOCK_ON } else { 0 })
}

const ESC: u8 = 0x1B;
/// The longest parameter string of a sequence Warpine reads.
const MAX_PARAMS: usize = 16;

/// One key: `KBDKEYINFO`'s `chChar`, `chScan` and `fsState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub ch: u8,
    pub scan: u8,
    pub state: u16,
}

impl Key {
    /// An extended key (character 0x00, or 0xE0 with a scan code:
    /// `kbd_line::is_extended`).
    pub fn is_ext(&self) -> bool { super::kbd_line::is_extended(self.ch, self.scan) }
}

/// The scan code of a character key (the US layout's make code).
fn char_scan(b: u8) -> u8 {
    const LETTERS: [u8; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24,
        0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14,
        0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    match b {
        0x0D => 0x1C,
        0x09 => 0x0F,
        0x08 | 0x7F => 0x0E,
        ESC => 0x01,
        b' ' => 0x39,
        b'1'..=b'9' => b - b'1' + 0x02,
        b'0' => 0x0B,
        b'a'..=b'z' => LETTERS[usize::from(b - b'a')],
        b'A'..=b'Z' => LETTERS[usize::from(b - b'A')],
        // Ctrl+A … Ctrl+Z: their letter's key.
        0x01..=0x1A => LETTERS[usize::from(b - 1)],
        b'-' | b'_' => 0x0C,
        b'=' | b'+' => 0x0D,
        b'[' | b'{' => 0x1A,
        b']' | b'}' => 0x1B,
        b';' | b':' => 0x27,
        b'\'' | b'"' => 0x28,
        b'`' | b'~' => 0x29,
        b'\\' | b'|' => 0x2B,
        b',' | b'<' => 0x33,
        b'.' | b'>' => 0x34,
        b'/' | b'?' => 0x35,
        b'!' => 0x02, b'@' => 0x03, b'#' => 0x04, b'$' => 0x05, b'%' => 0x06,
        b'^' => 0x07, b'&' => 0x08, b'*' => 0x09, b'(' => 0x0A, b')' => 0x0B,
        _ => 0,
    }
}

/// A character byte as a key (DEL 0x7F is Backspace).
pub fn char_key(b: u8) -> Key {
    let ch = if b == 0x7F { 0x08 } else { b };
    Key { ch, scan: char_scan(b), state: 0 }
}

/// The function, cursor and editing keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named { F(u8), Home, End, PgUp, PgDn, Up, Down, Left, Right, Ins, Del }

/// A named key with modifiers (xterm's: Shift 1, Alt 2, Control 4) as an
/// OS/2 extended key; `None` for a key the BIOS has no code for.
pub fn named_key(k: Named, mods: u8) -> Option<Key> {
    let (shift, alt, ctrl) = (mods & 1 != 0, mods & 2 != 0, mods & 4 != 0);
    let state = if shift { KBDSTF_LEFTSHIFT } else { 0 } | if ctrl { KBDSTF_CONTROL } else { 0 } | if alt { KBDSTF_ALT } else { 0 };
    // (plain, Control, Alt) for the cursor and editing keys.
    let edit = |p: u8, c: u8, a: u8| if alt { a } else if ctrl { c } else { p };
    let scan = match k {
        Named::F(n @ 1..=10) => {
            let base = if alt { 0x68 } else if ctrl { 0x5E } else if shift { 0x54 } else { 0x3B };
            base + n - 1
        }
        Named::F(n @ 11..=12) => (if alt { 0x8B } else if ctrl { 0x89 } else if shift { 0x87 } else { 0x85 }) + n - 11,
        Named::F(_) => return None,
        Named::Home => edit(0x47, 0x77, 0x97),
        Named::End => edit(0x4F, 0x75, 0x9F),
        Named::PgUp => edit(0x49, 0x84, 0x99),
        Named::PgDn => edit(0x51, 0x76, 0xA1),
        Named::Up => edit(0x48, 0x8D, 0x98),
        Named::Down => edit(0x50, 0x91, 0xA0),
        Named::Left => edit(0x4B, 0x73, 0x9B),
        Named::Right => edit(0x4D, 0x74, 0x9D),
        Named::Ins => edit(0x52, 0x92, 0xA2),
        Named::Del => edit(0x53, 0x93, 0xA3),
    };
    Some(Key { ch: 0, scan, state })
}

/// The named key of a Set-1 make code (an SDL window's extended keys:
/// F1–F12, the cursor and editing keys).
pub fn named_from_set1(scan: u8) -> Option<Named> {
    Some(match scan {
        0x3B..=0x44 => Named::F(scan - 0x3B + 1),
        0x57 => Named::F(11),
        0x58 => Named::F(12),
        0x47 => Named::Home, 0x4F => Named::End, 0x49 => Named::PgUp, 0x51 => Named::PgDn,
        0x48 => Named::Up, 0x50 => Named::Down, 0x4B => Named::Left, 0x4D => Named::Right,
        0x52 => Named::Ins, 0x53 => Named::Del,
        _ => return None,
    })
}

/// What followed an `ESC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Escape {
    /// A sequence of a key.
    Key(Key),
    /// `ESC` alone: Esc.
    Esc,
    /// `ESC` and a byte that starts no sequence: Esc, then that byte.
    EscThen(u8),
    /// A sequence of no key Warpine knows (dropped).
    Unknown,
}

/// Decode what follows an `ESC`, reading its bytes with `next` (`None`:
/// no byte now).
pub fn decode_escape(mut next: impl FnMut() -> Option<u8>) -> Escape {
    let key = |k: Named, mods: u8| named_key(k, mods).map_or(Escape::Unknown, Escape::Key);
    let cursor = |b: u8| match b {
        b'A' => Some(Named::Up), b'B' => Some(Named::Down), b'C' => Some(Named::Right), b'D' => Some(Named::Left),
        b'H' => Some(Named::Home), b'F' => Some(Named::End),
        _ => None,
    };
    match next() {
        None => Escape::Esc,
        Some(b'O') => match next() {
            Some(b @ b'P'..=b'S') => key(Named::F(b - b'P' + 1), 0),
            Some(b) => cursor(b).map_or(Escape::Unknown, |k| key(k, 0)),
            None => Escape::EscThen(b'O'),
        },
        Some(b'[') => {
            // Parameters (digits and `;`), then the final byte.
            let mut params: Vec<u8> = Vec::new();
            loop {
                match next() {
                    // The Linux console's F1–F5: `ESC [ [ A`–`E`.
                    Some(b'[') if params.is_empty() => {
                        return match next() {
                            Some(b @ b'A'..=b'E') => key(Named::F(b - b'A' + 1), 0),
                            _ => Escape::Unknown,
                        };
                    }
                    Some(b) if b.is_ascii_digit() || b == b';' => {
                        if params.len() >= MAX_PARAMS { return Escape::Unknown; }
                        params.push(b);
                    }
                    Some(b) if (0x40..=0x7E).contains(&b) => return csi_key(&params, b),
                    _ => return Escape::Unknown,
                }
            }
        }
        Some(b) => Escape::EscThen(b),
    }
}

/// A CSI sequence's key: its parameters and final byte.
fn csi_key(params: &[u8], fin: u8) -> Escape {
    let nums: Vec<u32> = params.split(|&b| b == b';')
        .map(|p| std::str::from_utf8(p).ok().and_then(|s| s.parse().ok()).unwrap_or(0)).collect();
    let mods = nums.get(1).map_or(0, |&m| m.saturating_sub(1).min(7) as u8);
    let named = match fin {
        b'A' => Some(Named::Up), b'B' => Some(Named::Down), b'C' => Some(Named::Right), b'D' => Some(Named::Left),
        b'H' => Some(Named::Home), b'F' => Some(Named::End),
        // xterm's F1–F4 with modifiers: `CSI 1 ; m P`–`S`.
        b'P'..=b'S' => Some(Named::F(fin - b'P' + 1)),
        b'~' => match nums.first().copied().unwrap_or(0) {
            1 | 7 => Some(Named::Home),
            2 => Some(Named::Ins),
            3 => Some(Named::Del),
            4 | 8 => Some(Named::End),
            5 => Some(Named::PgUp),
            6 => Some(Named::PgDn),
            n @ 11..=15 => Some(Named::F((n - 10) as u8)),
            n @ 17..=21 => Some(Named::F((n - 11) as u8)),
            n @ 23..=24 => Some(Named::F((n - 12) as u8)),
            _ => None,
        },
        _ => None,
    };
    named.and_then(|k| named_key(k, mods)).map_or(Escape::Unknown, Escape::Key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Escape {
        let mut it = bytes.iter().copied();
        decode_escape(move || it.next())
    }

    fn ext(scan: u8, state: u16) -> Escape { Escape::Key(Key { ch: 0, scan, state }) }

    #[test]
    fn function_keys_from_xterm_and_the_linux_console() {
        assert_eq!(decode(b"OP"), ext(0x3B, 0), "F1, SS3 P");
        assert_eq!(decode(b"OS"), ext(0x3E, 0), "F4");
        assert_eq!(decode(b"[15~"), ext(0x3F, 0), "F5");
        assert_eq!(decode(b"[21~"), ext(0x44, 0), "F10");
        assert_eq!(decode(b"[23~"), ext(0x85, 0), "F11");
        assert_eq!(decode(b"[24~"), ext(0x86, 0), "F12");
        assert_eq!(decode(b"[11~"), ext(0x3B, 0), "F1, CSI 11~");
        assert_eq!(decode(b"[[E"), ext(0x3F, 0), "F5, the Linux console");
    }

    #[test]
    fn modifiers_change_the_code_and_the_state() {
        assert_eq!(decode(b"[15;2~"), ext(0x58, KBDSTF_LEFTSHIFT), "Shift+F5 (xterm's example)");
        assert_eq!(decode(b"[1;5P"), ext(0x5E, KBDSTF_CONTROL), "Ctrl+F1");
        assert_eq!(decode(b"[1;3Q"), ext(0x69, KBDSTF_ALT), "Alt+F2");
        assert_eq!(decode(b"[24;5~"), ext(0x8A, KBDSTF_CONTROL), "Ctrl+F12");
        assert_eq!(decode(b"[1;5D"), ext(0x73, KBDSTF_CONTROL), "Ctrl+Left");
        assert_eq!(decode(b"[3;3~"), ext(0xA3, KBDSTF_ALT), "Alt+Del");
        assert_eq!(decode(b"[1;2A"), ext(0x48, KBDSTF_LEFTSHIFT), "Shift+Up: its plain code");
    }

    #[test]
    fn cursor_and_editing_keys() {
        assert_eq!(decode(b"[A"), ext(0x48, 0));
        assert_eq!(decode(b"OD"), ext(0x4B, 0), "Left, application mode");
        assert_eq!(decode(b"[H"), ext(0x47, 0));
        assert_eq!(decode(b"[4~"), ext(0x4F, 0));
        assert_eq!(decode(b"[2~"), ext(0x52, 0), "Ins");
        assert_eq!(decode(b"[3~"), ext(0x53, 0), "Del");
        assert_eq!(decode(b"[6~"), ext(0x51, 0), "PgDn");
    }

    #[test]
    fn esc_alone_esc_then_a_byte_and_unknown_sequences() {
        assert_eq!(decode(b""), Escape::Esc);
        assert_eq!(decode(b"x"), Escape::EscThen(b'x'));
        assert_eq!(decode(b"[99~"), Escape::Unknown);
        assert_eq!(decode(b"[1;2;3;4;5;6;7;8;9;0;1;2X"), Escape::Unknown, "too many parameters");
        assert_eq!(decode(b"[2"), Escape::Unknown, "cut short");
    }

    #[test]
    fn sdl_make_codes_become_bios_codes() {
        let k = |scan, mods| named_from_set1(scan).and_then(|n| named_key(n, mods)).map(|k| (k.scan, k.state));
        assert_eq!(k(0x3B, 0), Some((0x3B, 0)), "F1");
        assert_eq!(k(0x3B, 1), Some((0x54, KBDSTF_LEFTSHIFT)), "Shift+F1");
        assert_eq!(k(0x57, 0), Some((0x85, 0)), "F11: make code 0x57, BIOS 0x85");
        assert_eq!(k(0x4B, 4), Some((0x73, KBDSTF_CONTROL)), "Ctrl+Left");
        assert_eq!(k(0x1E, 0), None, "A is no extended key");
    }

    #[test]
    fn characters_keep_their_scan_codes() {
        assert_eq!(char_key(b'a'), Key { ch: b'a', scan: 0x1E, state: 0 });
        assert_eq!(char_key(0x0D), Key { ch: 0x0D, scan: 0x1C, state: 0 });
        assert_eq!(char_key(0x7F), Key { ch: 0x08, scan: 0x0E, state: 0 }, "DEL is Backspace");
        assert_eq!(char_key(0x03).scan, 0x2E, "Ctrl+C: the C key");
        assert_eq!(char_key(b'1').scan, 0x02);
        assert_eq!(char_key(b'0').scan, 0x0B);
    }
}
