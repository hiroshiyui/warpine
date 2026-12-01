// SPDX-License-Identifier: GPL-3.0-or-later
//
// Keyboard layouts for `KbdXlate` (ADR-0139): scan codes (set 1) to
// characters, per national layout, as CONFIG.SYS `DEVINFO=KBD,…` and
// CMD's `KEYB` choose them (IBM's *Command Reference*). OS/2 keeps its
// layouts in `KEYBOARD.DCP`, which Warpine does not read: these tables are
// Warpine's own, from public descriptions of the layouts (QWERTZ, AZERTY,
// British keyboards; README Sources). Typed keys are not translated here:
// they arrive translated by the host's layout.
//
// Warpine's own (unverified, `doc/unverified.md`): dead keys give their
// spacing characters (the KBD reference's interim state is for DBCS input
// conversion, `bNlsShift`, and says nothing of accent keys); Caps Lock capitalizes a key whose shifted character
// is its plain one in capitals; the subcountry codes accepted.

#![forbid(unsafe_code)]

use super::term_keys::{KBDSTF_ALT, KBDSTF_CAPSLOCK_ON, KBDSTF_CONTROL, KBDSTF_LEFTSHIFT};

/// `KBDSTF_RIGHTSHIFT` (<bsesub.h>).
const KBDSTF_RIGHTSHIFT: u16 = 0x0001;
/// `KBDSTF_RIGHTALT`: AltGr.
pub const KBDSTF_RIGHTALT: u16 = 0x0800;

/// One key: scan code, plain, shifted and AltGr characters ('\0': none).
type KeyDef = (u8, char, char, char);

/// A keyboard layout.
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    /// The layout code (`US`, `GR` …).
    pub code: &'static str,
    /// The subcountry codes it answers to; the first is its default.
    pub subcountries: &'static [u16],
    keys: &'static [KeyDef],
}

/// Keys every layout shares: Esc, Backspace, Tab, Enter, Space.
const COMMON: &[KeyDef] = &[
    (0x01, '\x1B', '\x1B', '\0'), (0x0E, '\x08', '\x08', '\0'), (0x0F, '\t', '\0', '\0'),
    (0x1C, '\r', '\r', '\0'), (0x39, ' ', ' ', '\0'),
];

/// Letters a–z at their US places, for the layouts that keep them.
macro_rules! letter {
    ($sc:expr, $c:expr) => { ($sc, $c, $c.to_ascii_uppercase(), '\0') };
}

const US: &[KeyDef] = &[
    (0x02, '1', '!', '\0'), (0x03, '2', '@', '\0'), (0x04, '3', '#', '\0'), (0x05, '4', '$', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '^', '\0'), (0x08, '7', '&', '\0'), (0x09, '8', '*', '\0'),
    (0x0A, '9', '(', '\0'), (0x0B, '0', ')', '\0'), (0x0C, '-', '_', '\0'), (0x0D, '=', '+', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), letter!(0x12, 'e'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '[', '{', '\0'), (0x1B, ']', '}', '\0'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, ';', ':', '\0'), (0x28, '\'', '"', '\0'), (0x29, '`', '~', '\0'), (0x2B, '\\', '|', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', '<', '\0'), (0x34, '.', '>', '\0'), (0x35, '/', '?', '\0'),
];

/// The United Kingdom: US letters, its own symbols and the ISO key (0x56).
const UK: &[KeyDef] = &[
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '\0'), (0x04, '3', '£', '\0'), (0x05, '4', '$', '€'),
    (0x06, '5', '%', '\0'), (0x07, '6', '^', '\0'), (0x08, '7', '&', '\0'), (0x09, '8', '*', '\0'),
    (0x0A, '9', '(', '\0'), (0x0B, '0', ')', '\0'), (0x0C, '-', '_', '\0'), (0x0D, '=', '+', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), letter!(0x12, 'e'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '[', '{', '\0'), (0x1B, ']', '}', '\0'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, ';', ':', '\0'), (0x28, '\'', '@', '\0'), (0x29, '`', '¬', '¦'), (0x2B, '#', '~', '\0'),
    (0x56, '\\', '|', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', '<', '\0'), (0x34, '.', '>', '\0'), (0x35, '/', '?', '\0'),
];

/// Germany (QWERTZ): Y and Z swapped, umlauts, AltGr for the brackets.
const GR: &[KeyDef] = &[
    (0x29, '^', '°', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '²'), (0x04, '3', '§', '³'), (0x05, '4', '$', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '{'), (0x09, '8', '(', '['),
    (0x0A, '9', ')', ']'), (0x0B, '0', '=', '}'), (0x0C, 'ß', '?', '\\'), (0x0D, '´', '`', '\0'),
    (0x10, 'q', 'Q', '@'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ü', 'Ü', '\0'), (0x1B, '+', '*', '~'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ö', 'Ö', '\0'), (0x28, 'ä', 'Ä', '\0'), (0x2B, '#', '\'', '\0'),
    (0x56, '<', '>', '|'),
    letter!(0x2C, 'y'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), (0x32, 'm', 'M', 'µ'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// France (AZERTY): A/Q and Z/W swapped, M beside L, digits shifted.
const FR: &[KeyDef] = &[
    (0x29, '²', '\0', '\0'),
    (0x02, '&', '1', '\0'), (0x03, 'é', '2', '~'), (0x04, '"', '3', '#'), (0x05, '\'', '4', '{'),
    (0x06, '(', '5', '['), (0x07, '-', '6', '|'), (0x08, 'è', '7', '`'), (0x09, '_', '8', '\\'),
    (0x0A, 'ç', '9', '^'), (0x0B, 'à', '0', '@'), (0x0C, ')', '°', ']'), (0x0D, '=', '+', '}'),
    letter!(0x10, 'a'), letter!(0x11, 'z'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '^', '¨', '\0'), (0x1B, '$', '£', '¤'),
    letter!(0x1E, 'q'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    letter!(0x27, 'm'), (0x28, 'ù', '%', '\0'), (0x2B, '*', 'µ', '\0'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'w'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'),
    (0x32, ',', '?', '\0'), (0x33, ';', '.', '\0'), (0x34, ':', '/', '\0'), (0x35, '!', '§', '\0'),
];

/// Spain (QWERTY): ñ beside L, inverted marks, dead accents.
const SP: &[KeyDef] = &[
    (0x29, 'º', 'ª', '\\'),
    (0x02, '1', '!', '|'), (0x03, '2', '"', '@'), (0x04, '3', '·', '#'), (0x05, '4', '$', '~'),
    (0x06, '5', '%', '€'), (0x07, '6', '&', '¬'), (0x08, '7', '/', '\0'), (0x09, '8', '(', '\0'),
    (0x0A, '9', ')', '\0'), (0x0B, '0', '=', '\0'), (0x0C, '\'', '?', '\0'), (0x0D, '¡', '¿', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '`', '^', '['), (0x1B, '+', '*', ']'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ñ', 'Ñ', '\0'), (0x28, '´', '¨', '{'), (0x2B, 'ç', 'Ç', '}'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Italy (QWERTY): accented vowels on the right.
const IT: &[KeyDef] = &[
    (0x29, '\\', '|', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '\0'), (0x04, '3', '£', '\0'), (0x05, '4', '$', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '\0'), (0x09, '8', '(', '\0'),
    (0x0A, '9', ')', '\0'), (0x0B, '0', '=', '\0'), (0x0C, '\'', '?', '\0'), (0x0D, 'ì', '^', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'è', 'é', '['), (0x1B, '+', '*', ']'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ò', 'ç', '@'), (0x28, 'à', '°', '#'), (0x2B, 'ù', '§', '\0'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Sweden (QWERTY): å, ö and ä; AltGr for the brackets.
const SV: &[KeyDef] = &[
    (0x29, '§', '½', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '@'), (0x04, '3', '#', '£'), (0x05, '4', '¤', '$'),
    (0x06, '5', '%', '€'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '{'), (0x09, '8', '(', '['),
    (0x0A, '9', ')', ']'), (0x0B, '0', '=', '}'), (0x0C, '+', '?', '\\'), (0x0D, '´', '`', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'å', 'Å', '\0'), (0x1B, '¨', '^', '~'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ö', 'Ö', '\0'), (0x28, 'ä', 'Ä', '\0'), (0x2B, '\'', '*', '\0'),
    (0x56, '<', '>', '|'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Switzerland, German (QWERTZ): umlauts with the French accents shifted.
const SG: &[KeyDef] = &[
    (0x29, '§', '°', '\0'),
    (0x02, '1', '+', '¦'), (0x03, '2', '"', '@'), (0x04, '3', '*', '#'), (0x05, '4', 'ç', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '&', '¬'), (0x08, '7', '/', '|'), (0x09, '8', '(', '¢'),
    (0x0A, '9', ')', '\0'), (0x0B, '0', '=', '\0'), (0x0C, '\'', '?', '´'), (0x0D, '^', '`', '~'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ü', 'è', '['), (0x1B, '¨', '!', ']'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ö', 'é', '\0'), (0x28, 'ä', 'à', '{'), (0x2B, '$', '£', '}'),
    (0x56, '<', '>', '\\'),
    letter!(0x2C, 'y'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// The layouts Warpine has, US first (the default).
pub static LAYOUTS: [Layout; 8] = [
    Layout { code: "US", subcountries: &[], keys: US },
    Layout { code: "UK", subcountries: &[166], keys: UK },
    Layout { code: "GR", subcountries: &[], keys: GR },
    Layout { code: "FR", subcountries: &[189], keys: FR },
    Layout { code: "SP", subcountries: &[], keys: SP },
    Layout { code: "IT", subcountries: &[141], keys: IT },
    Layout { code: "SV", subcountries: &[], keys: SV },
    Layout { code: "SG", subcountries: &[], keys: SG },
];

/// The default layout (`DEVINFO` absent).
pub fn us() -> &'static Layout {
    &LAYOUTS[0]
}

/// Why a layout cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutError {
    /// A layout code Warpine has no table for.
    Unknown,
    /// A subcountry code the layout does not have here.
    Subcountry,
}

/// The layout `code` (case-insensitive) with an optional subcountry.
pub fn find(code: &str, subcountry: Option<u16>) -> Result<&'static Layout, LayoutError> {
    let layout = LAYOUTS.iter().find(|l| l.code.eq_ignore_ascii_case(code)).ok_or(LayoutError::Unknown)?;
    match subcountry {
        Some(s) if !layout.subcountries.contains(&s) => Err(LayoutError::Subcountry),
        _ => Ok(layout),
    }
}

/// A layout name as `DEVINFO` writes it (`FR`, `FR189`): its code and
/// subcountry. `None` for one that is not letters then digits.
pub fn split_name(name: &str) -> Option<(&str, Option<u16>)> {
    let digits = name.find(|c: char| c.is_ascii_digit()).unwrap_or(name.len());
    let (code, sub) = name.split_at(digits);
    if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphabetic()) { return None; }
    let sub = if sub.is_empty() { None } else { Some(sub.parse().ok()?) };
    Some((code, sub))
}

/// The layout named by a CONFIG.SYS `DEVINFO` value (`KBD,GR,C:\…`);
/// `None` for another device or a layout Warpine has no table for.
pub fn from_devinfo(value: &str) -> Option<&'static Layout> {
    let mut parts = value.split(',').map(str::trim);
    if !parts.next()?.eq_ignore_ascii_case("KBD") { return None; }
    let (code, sub) = split_name(parts.next()?)?;
    find(code, sub).ok()
}

impl Layout {
    /// The character of scan code `scan` in shift state `state`: `None`
    /// for a key the layout does not have, `Some('\0')` for one without a
    /// character in that state (Alt, Ctrl on a non-letter).
    pub fn translate(&self, scan: u8, state: u16) -> Option<char> {
        let &(_, plain, shifted, altgr) = COMMON.iter().chain(self.keys).find(|k| k.0 == scan)?;
        if state & KBDSTF_RIGHTALT != 0 { return Some(altgr); }
        if state & KBDSTF_ALT != 0 { return Some('\0'); }
        if state & KBDSTF_CONTROL != 0 {
            return Some(if plain.is_ascii_lowercase() { (plain as u8 - b'a' + 1) as char } else { '\0' });
        }
        let shift = state & (KBDSTF_LEFTSHIFT | KBDSTF_RIGHTSHIFT) != 0;
        let capital = plain.is_lowercase() && plain.to_uppercase().eq(std::iter::once(shifted));
        let caps = capital && state & KBDSTF_CAPSLOCK_ON != 0;
        Some(if shift != caps { shifted } else { plain })
    }
}

/// `c` as one byte of codepage `cp`; `None` when the codepage lacks it.
pub fn encode(c: char, cp: u32) -> Option<u8> {
    let mut buf = [0u8; 4];
    let bytes = super::codepage::cp_encode(c.encode_utf8(&mut buf), cp);
    match bytes[..] {
        [b] if b != b'?' || c == '?' => Some(b),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_keeps_the_old_table() {
        let us = us();
        assert_eq!(us.translate(0x1E, 0), Some('a'));
        assert_eq!(us.translate(0x1E, KBDSTF_LEFTSHIFT), Some('A'));
        assert_eq!(us.translate(0x1E, KBDSTF_CAPSLOCK_ON), Some('A'));
        assert_eq!(us.translate(0x1E, KBDSTF_CAPSLOCK_ON | KBDSTF_RIGHTSHIFT), Some('a'));
        assert_eq!(us.translate(0x02, KBDSTF_CAPSLOCK_ON), Some('1'), "Caps Lock only changes letters");
        assert_eq!(us.translate(0x02, KBDSTF_LEFTSHIFT), Some('!'));
        assert_eq!(us.translate(0x2E, KBDSTF_CONTROL), Some('\x03'), "Ctrl+C");
        assert_eq!(us.translate(0x1E, KBDSTF_ALT), Some('\0'), "Alt: an extended key");
        assert_eq!(us.translate(0x1C, 0), Some('\r'));
        assert_eq!(us.translate(0x56, 0), None, "no ISO key");
    }

    #[test]
    fn national_layouts() {
        let gr = find("gr", None).unwrap();
        assert_eq!(gr.translate(0x15, 0), Some('z'), "Y and Z swapped");
        assert_eq!(gr.translate(0x2C, KBDSTF_LEFTSHIFT), Some('Y'));
        assert_eq!(gr.translate(0x08, KBDSTF_LEFTSHIFT), Some('/'));
        assert_eq!(gr.translate(0x10, KBDSTF_RIGHTALT | KBDSTF_ALT), Some('@'), "AltGr+Q");
        assert_eq!(gr.translate(0x1A, KBDSTF_CAPSLOCK_ON), Some('Ü'), "Caps Lock on an umlaut");
        assert_eq!(gr.translate(0x0C, KBDSTF_CAPSLOCK_ON), Some('ß'), "ß has no capital here");
        let fr = find("FR", Some(189)).unwrap();
        assert_eq!(fr.translate(0x10, 0), Some('a'));
        assert_eq!(fr.translate(0x03, 0), Some('é'));
        assert_eq!(fr.translate(0x03, KBDSTF_CAPSLOCK_ON), Some('é'), "its shifted key is a digit");
        assert_eq!(fr.translate(0x03, KBDSTF_LEFTSHIFT), Some('2'));
        assert_eq!(find("UK", None).unwrap().translate(0x04, KBDSTF_LEFTSHIFT), Some('£'));
        assert_eq!(find("FR", Some(120)), Err(LayoutError::Subcountry));
        let sp = find("sp", None).unwrap();
        assert_eq!((sp.translate(0x27, 0), sp.translate(0x27, KBDSTF_CAPSLOCK_ON)), (Some('ñ'), Some('Ñ')));
        assert_eq!(sp.translate(0x0D, KBDSTF_LEFTSHIFT), Some('¿'));
        let it = find("IT", Some(141)).unwrap();
        assert_eq!((it.translate(0x28, 0), it.translate(0x27, KBDSTF_RIGHTALT)), (Some('à'), Some('@')));
        assert_eq!(find("IT", Some(142)), Err(LayoutError::Subcountry), "the alternate keyboard is not described publicly");
        let sv = find("SV", None).unwrap();
        assert_eq!((sv.translate(0x1A, KBDSTF_CAPSLOCK_ON), sv.translate(0x08, KBDSTF_RIGHTALT)), (Some('Å'), Some('{')));
        let sg = find("SG", None).unwrap();
        assert_eq!((sg.translate(0x15, 0), sg.translate(0x1A, 0), sg.translate(0x1A, KBDSTF_LEFTSHIFT)),
                   (Some('z'), Some('ü'), Some('è')), "QWERTZ, ü shifting to è");
        assert_eq!(sg.translate(0x1A, KBDSTF_CAPSLOCK_ON), Some('ü'), "its shifted key is no capital");
        assert_eq!(find("RU", None), Err(LayoutError::Unknown));
    }

    #[test]
    fn devinfo_and_names() {
        assert_eq!(split_name("FR189"), Some(("FR", Some(189))));
        assert_eq!(split_name("GR"), Some(("GR", None)));
        assert_eq!(split_name("1FR"), None);
        assert_eq!(split_name("FR1x"), None);
        assert_eq!(from_devinfo("KBD,GR,C:\\OS2\\BOOT\\KEYBOARD.DCP").map(|l| l.code), Some("GR"));
        assert_eq!(from_devinfo(" kbd , uk166 , x").map(|l| l.code), Some("UK"));
        assert_eq!(from_devinfo("SCR,VGA,C:\\VIOTBL.DCP"), None);
        assert_eq!(from_devinfo("KBD,XX,f"), None);
        assert_eq!(from_devinfo("KBD"), None);
    }

    #[test]
    fn characters_in_the_codepage() {
        assert_eq!(encode('ü', 850), Some(0x81));
        assert_eq!(encode('a', 850), Some(b'a'));
        assert_eq!(encode('?', 850), Some(b'?'));
        assert_eq!(encode('€', 437), None);
    }
}
