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
// Dead keys (ADR-0139 addendum 2026-12-16): the *Programming Reference*'s
// `KbdXlate` takes "several calls to complete a translation because of
// accent key combinations", its state in `xlatestate1` (`fsShift`), zero at
// the start; the *Control Program Reference*'s `KBD_SETTRANSTABLE` gives
// the accent's rules: the next key's accented character, the accent itself
// for Space, otherwise the accent followed by the key (`xlate_step`).
//
// Warpine's own (unverified, `doc/unverified.md`): which accents are dead
// in each layout; the state's values; the accented letters (Latin-1's, and
// Latin Extended-A's for the Latin-2 layouts of round nine C2, in code page
// 852); Shift with AltGr giving an AltGr letter's capital;
// Caps Lock capitalizes a key whose shifted character
// is its plain one in capitals; the subcountry codes accepted.

#![forbid(unsafe_code)]

use super::key_codes::{KBDSTF_ALT, KBDSTF_CAPSLOCK_ON, KBDSTF_CONTROL, KBDSTF_LEFTSHIFT};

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
    /// The accents that are dead keys in this layout.
    dead: &'static [Accent],
}

/// A dead key's accent; its number is the translation state (`fsShift`)
/// between the dead key's call and the next key's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Accent {
    Grave = 1,
    Acute = 2,
    Circumflex = 3,
    Diaeresis = 4,
    Tilde = 5,
    // Round nine C2: the Latin-2 layouts' accents (ADR-0139 addendum).
    Caron = 6,
    Ogonek = 7,
    Breve = 8,
    DoubleAcute = 9,
    DotAbove = 10,
    Cedilla = 11,
    Ring = 12,
}

impl Accent {
    const ALL: [Accent; 12] = [Accent::Grave, Accent::Acute, Accent::Circumflex, Accent::Diaeresis, Accent::Tilde,
                               Accent::Caron, Accent::Ogonek, Accent::Breve, Accent::DoubleAcute, Accent::DotAbove,
                               Accent::Cedilla, Accent::Ring];

    /// The accent of a spacing character.
    fn of(c: char) -> Option<Accent> {
        Accent::ALL.into_iter().find(|a| a.spacing() == c)
    }

    fn from_state(state: u16) -> Option<Accent> {
        Accent::ALL.into_iter().find(|&a| a as u16 == state)
    }

    /// The accent's own character: what Space, or a key it does not
    /// change, gives after it.
    pub fn spacing(self) -> char {
        match self {
            Accent::Grave => '`',
            Accent::Acute => '´',
            Accent::Circumflex => '^',
            Accent::Diaeresis => '¨',
            Accent::Tilde => '~',
            Accent::Caron => 'ˇ',
            Accent::Ogonek => '˛',
            Accent::Breve => '˘',
            Accent::DoubleAcute => '˝',
            Accent::DotAbove => '˙',
            Accent::Cedilla => '¸',
            // The degree sign the Czech and Slovak keys show (code page 852
            // has no spacing ring above).
            Accent::Ring => '°',
        }
    }

    /// `base` with this accent: Latin-1's letters, and Latin Extended-A's
    /// of the Latin-2 languages.
    pub fn compose(self, base: char) -> Option<char> {
        let (from, to): (&str, &str) = match self {
            Accent::Grave => ("aeiouAEIOU", "àèìòùÀÈÌÒÙ"),
            Accent::Acute => ("aeiouycnszlrACNSZLREIOUY", "áéíóúýćńśźĺŕÁĆŃŚŹĹŔÉÍÓÚÝ"),
            Accent::Circumflex => ("aeiouAEIOU", "âêîôûÂÊÎÔÛ"),
            Accent::Diaeresis => ("aeiouyAEIOU", "äëïöüÿÄËÏÖÜ"),
            Accent::Tilde => ("anoANO", "ãñõÃÑÕ"),
            Accent::Caron => ("cdelnrstzCDELNRSTZ", "čďěľňřšťžČĎĚĽŇŘŠŤŽ"),
            Accent::Ogonek => ("aeiuAEIU", "ąęįųĄĘĮŲ"),
            Accent::Breve => ("aguAGU", "ăğŭĂĞŬ"),
            Accent::DoubleAcute => ("ouOU", "őűŐŰ"),
            Accent::DotAbove => ("zecgZECGI", "żėċġŻĖĊĠİ"),
            Accent::Cedilla => ("cstCST", "çşţÇŞŢ"),
            Accent::Ring => ("uaUA", "ůåŮÅ"),
        };
        from.chars().position(|c| c == base).and_then(|i| to.chars().nth(i))
    }
}

/// `fsShift` after the key that follows an accent it does not change: the
/// accent was given, the key's own character comes at the next call.
pub const XLATE_STATE_KEY_FOLLOWS: u16 = 0x0100;

/// One `KbdXlate` call's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XlateStep {
    /// The character (`'\0'`: none in this state); `None` for an unknown
    /// scan code.
    pub ch: Option<char>,
    /// The translation is complete (`fsXlate` bit 0).
    pub complete: bool,
    /// The state for the next call (`fsShift`).
    pub state: u16,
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

/// Denmark (QWERTY): å, æ and ø; AltGr for the brackets.
const DK: &[KeyDef] = &[
    (0x29, '½', '§', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '@'), (0x04, '3', '#', '£'), (0x05, '4', '¤', '$'),
    (0x06, '5', '%', '€'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '{'), (0x09, '8', '(', '['),
    (0x0A, '9', ')', ']'), (0x0B, '0', '=', '}'), (0x0C, '+', '?', '\0'), (0x0D, '´', '`', '|'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'å', 'Å', '\0'), (0x1B, '¨', '^', '~'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'æ', 'Æ', '\0'), (0x28, 'ø', 'Ø', '\0'), (0x2B, '\'', '*', '\0'),
    (0x56, '<', '>', '\\'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), (0x32, 'm', 'M', 'µ'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Norway (QWERTY): ø and æ in Denmark's places swapped; the backslash
/// beside the plus.
const NO: &[KeyDef] = &[
    (0x29, '|', '§', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '@'), (0x04, '3', '#', '£'), (0x05, '4', '¤', '$'),
    (0x06, '5', '%', '€'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '{'), (0x09, '8', '(', '['),
    (0x0A, '9', ')', ']'), (0x0B, '0', '=', '}'), (0x0C, '+', '?', '\0'), (0x0D, '\\', '`', '´'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'å', 'Å', '\0'), (0x1B, '¨', '^', '~'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ø', 'Ø', '\0'), (0x28, 'æ', 'Æ', '\0'), (0x2B, '\'', '*', '\0'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), (0x32, 'm', 'M', 'µ'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// The Netherlands (QWERTY): the symbols moved, accents on the right.
const NL: &[KeyDef] = &[
    (0x29, '@', '§', '¬'),
    (0x02, '1', '!', '¹'), (0x03, '2', '"', '²'), (0x04, '3', '#', '³'), (0x05, '4', '$', '¼'),
    (0x06, '5', '%', '½'), (0x07, '6', '&', '¾'), (0x08, '7', '_', '£'), (0x09, '8', '(', '{'),
    (0x0A, '9', ')', '}'), (0x0B, '0', '\'', '\0'), (0x0C, '/', '?', '\\'), (0x0D, '°', '~', '¸'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '¨', '^', '\0'), (0x1B, '*', '|', '\0'),
    letter!(0x1E, 'a'), (0x1F, 's', 'S', 'ß'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, '+', '±', '\0'), (0x28, '´', '`', '\0'), (0x2B, '<', '>', '\0'),
    (0x56, ']', '[', '¦'),
    (0x2C, 'z', 'Z', '«'), (0x2D, 'x', 'X', '»'), (0x2E, 'c', 'C', '¢'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), (0x32, 'm', 'M', 'µ'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '·'), (0x35, '-', '=', '\0'),
];

/// Belgium (AZERTY): France's letters, other symbols, AltGr on the digits.
const BE: &[KeyDef] = &[
    (0x29, '²', '³', '\0'),
    (0x02, '&', '1', '|'), (0x03, 'é', '2', '@'), (0x04, '"', '3', '#'), (0x05, '\'', '4', '\0'),
    (0x06, '(', '5', '\0'), (0x07, '§', '6', '^'), (0x08, 'è', '7', '\0'), (0x09, '!', '8', '\0'),
    (0x0A, 'ç', '9', '{'), (0x0B, 'à', '0', '}'), (0x0C, ')', '°', '\0'), (0x0D, '-', '_', '\0'),
    letter!(0x10, 'a'), letter!(0x11, 'z'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '^', '¨', '['), (0x1B, '$', '*', ']'),
    letter!(0x1E, 'q'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    letter!(0x27, 'm'), (0x28, 'ù', '%', '´'), (0x2B, 'µ', '£', '`'),
    (0x56, '<', '>', '\\'),
    letter!(0x2C, 'w'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'),
    (0x32, ',', '?', '\0'), (0x33, ';', '.', '\0'), (0x34, ':', '/', '\0'), (0x35, '=', '+', '~'),
];

/// Portugal (QWERTY): ç, º / ª, and the accents beside them.
const PO: &[KeyDef] = &[
    (0x29, '\\', '|', '\0'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '@'), (0x04, '3', '#', '£'), (0x05, '4', '$', '§'),
    (0x06, '5', '%', '€'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '{'), (0x09, '8', '(', '['),
    (0x0A, '9', ')', ']'), (0x0B, '0', '=', '}'), (0x0C, '\'', '?', '\0'), (0x0D, '«', '»', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '+', '*', '¨'), (0x1B, '´', '`', '\0'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ç', 'Ç', '\0'), (0x28, 'º', 'ª', '\0'), (0x2B, '~', '^', '\0'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Switzerland, French (QWERTZ): Switzerland German's keys with the
/// French accented letters plain and the umlauts shifted.
const SF: &[KeyDef] = &[
    (0x29, '§', '°', '\0'),
    (0x02, '1', '+', '¦'), (0x03, '2', '"', '@'), (0x04, '3', '*', '#'), (0x05, '4', 'ç', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '&', '¬'), (0x08, '7', '/', '|'), (0x09, '8', '(', '¢'),
    (0x0A, '9', ')', '\0'), (0x0B, '0', '=', '\0'), (0x0C, '\'', '?', '´'), (0x0D, '^', '`', '~'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'è', 'ü', '['), (0x1B, '¨', '!', ']'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'é', 'ö', '\0'), (0x28, 'à', 'ä', '{'), (0x2B, '$', '£', '}'),
    (0x56, '<', '>', '\\'),
    letter!(0x2C, 'y'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Latin America (QWERTY): ñ beside L, the brackets on the right.
const LA: &[KeyDef] = &[
    (0x29, '|', '°', '¬'),
    (0x02, '1', '!', '\0'), (0x03, '2', '"', '\0'), (0x04, '3', '#', '\0'), (0x05, '4', '$', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '&', '\0'), (0x08, '7', '/', '\0'), (0x09, '8', '(', '\0'),
    (0x0A, '9', ')', '\0'), (0x0B, '0', '=', '\0'), (0x0C, '\'', '?', '\\'), (0x0D, '¿', '¡', '\0'),
    (0x10, 'q', 'Q', '@'), letter!(0x11, 'w'), letter!(0x12, 'e'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '´', '¨', '\0'), (0x1B, '+', '*', '~'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ñ', 'Ñ', '\0'), (0x28, '{', '[', '^'), (0x2B, '}', ']', '`'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Brazil (ABNT2, QWERTY): ç beside L, the accents on the right, and the
/// extra key (scan code 0x73) beside the right Shift.
const BR: &[KeyDef] = &[
    (0x29, '\'', '"', '\0'),
    (0x02, '1', '!', '¹'), (0x03, '2', '@', '²'), (0x04, '3', '#', '³'), (0x05, '4', '$', '£'),
    (0x06, '5', '%', '¢'), (0x07, '6', '¨', '¬'), (0x08, '7', '&', '\0'), (0x09, '8', '*', '\0'),
    (0x0A, '9', '(', '\0'), (0x0B, '0', ')', '\0'), (0x0C, '-', '_', '\0'), (0x0D, '=', '+', '§'),
    (0x10, 'q', 'Q', '/'), (0x11, 'w', 'W', '?'), letter!(0x12, 'e'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, '´', '`', '\0'), (0x1B, '[', '{', 'ª'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ç', 'Ç', '\0'), (0x28, '~', '^', '\0'), (0x2B, ']', '}', 'º'),
    (0x56, '\\', '|', '\0'),
    letter!(0x2C, 'z'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    letter!(0x31, 'n'), letter!(0x32, 'm'),
    (0x33, ',', '<', '\0'), (0x34, '.', '>', '\0'), (0x35, ';', ':', '\0'), (0x73, '/', '?', '°'),
];

/// Every dead accent of Latin-1, for the layouts whose accent keys are all
/// dead.
const ALL_DEAD: &[Accent] = &[Accent::Grave, Accent::Acute, Accent::Circumflex, Accent::Diaeresis, Accent::Tilde];

/// Every dead accent, for the Latin-2 layouts: their AltGr digit row is
/// `~ ˇ ^ ˘ ° ˛ \` ˙ ´ ˝ ¨ ¸`, every one dead.
const LATIN2_DEAD: &[Accent] = &Accent::ALL;

// The Latin-2 layouts (round nine C2): Warpine's own tables of the public
// descriptions (QWERTZ's Czech, Slovak, Hungarian, Croatian / Slovene and
// Polish keyboards, QWERTY's Polish programmers' and Romanian, Wikipedia),
// their accents dead as on the usual layouts of those countries, in code
// page 852.

/// Czechia (QWERTZ): háčky and čárky on the digits, ů and ú beside them.
const CZ: &[KeyDef] = &[
    (0x29, ';', '°', '\0'),
    (0x02, '+', '1', '~'), (0x03, 'ě', '2', 'ˇ'), (0x04, 'š', '3', '^'), (0x05, 'č', '4', '˘'),
    (0x06, 'ř', '5', '°'), (0x07, 'ž', '6', '˛'), (0x08, 'ý', '7', '`'), (0x09, 'á', '8', '˙'),
    (0x0A, 'í', '9', '´'), (0x0B, 'é', '0', '˝'), (0x0C, '=', '%', '¨'), (0x0D, '´', 'ˇ', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ú', '/', '÷'), (0x1B, ')', '(', '×'),
    letter!(0x1E, 'a'), (0x1F, 's', 'S', 'đ'), (0x20, 'd', 'D', 'Đ'), (0x21, 'f', 'F', '['), (0x22, 'g', 'G', ']'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), (0x25, 'k', 'K', 'ł'), (0x26, 'l', 'L', 'Ł'),
    (0x27, 'ů', '"', '$'), (0x28, '§', '!', 'ß'), (0x2B, '¨', '\'', '¤'),
    (0x56, '\\', '|', '\0'),
    letter!(0x2C, 'y'), (0x2D, 'x', 'X', '#'), (0x2E, 'c', 'C', '&'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), letter!(0x32, 'm'),
    (0x33, ',', '?', '<'), (0x34, '.', ':', '>'), (0x35, '-', '_', '*'),
];

/// Slovakia (QWERTZ): Czechia's keys with ľ, ť, ä, ô and ň.
const SK: &[KeyDef] = &[
    (0x29, ';', '°', '\0'),
    (0x02, '+', '1', '~'), (0x03, 'ľ', '2', 'ˇ'), (0x04, 'š', '3', '^'), (0x05, 'č', '4', '˘'),
    (0x06, 'ť', '5', '°'), (0x07, 'ž', '6', '˛'), (0x08, 'ý', '7', '`'), (0x09, 'á', '8', '˙'),
    (0x0A, 'í', '9', '´'), (0x0B, 'é', '0', '˝'), (0x0C, '=', '%', '¨'), (0x0D, '´', 'ˇ', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ú', '/', '÷'), (0x1B, 'ä', '(', '×'),
    letter!(0x1E, 'a'), (0x1F, 's', 'S', 'đ'), (0x20, 'd', 'D', 'Đ'), (0x21, 'f', 'F', '['), (0x22, 'g', 'G', ']'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), (0x25, 'k', 'K', 'ł'), (0x26, 'l', 'L', 'Ł'),
    (0x27, 'ô', '"', '$'), (0x28, '§', '!', 'ß'), (0x2B, 'ň', ')', '¤'),
    (0x56, '&', '*', '<'),
    letter!(0x2C, 'y'), (0x2D, 'x', 'X', '#'), (0x2E, 'c', 'C', '&'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), letter!(0x32, 'm'),
    (0x33, ',', '?', '<'), (0x34, '.', ':', '>'), (0x35, '-', '_', '*'),
];

/// Hungary (QWERTZ): ö, ü and ó after the digits, ő, ú, é, á and ű on
/// the right, í beside the left Shift.
const HU: &[KeyDef] = &[
    (0x29, '0', '§', '\0'),
    (0x02, '1', '\'', '~'), (0x03, '2', '"', 'ˇ'), (0x04, '3', '+', '^'), (0x05, '4', '!', '˘'),
    (0x06, '5', '%', '°'), (0x07, '6', '/', '˛'), (0x08, '7', '=', '`'), (0x09, '8', '(', '˙'),
    (0x0A, '9', ')', '´'), (0x0B, 'ö', 'Ö', '˝'), (0x0C, 'ü', 'Ü', '¨'), (0x0D, 'ó', 'Ó', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ő', 'Ő', '÷'), (0x1B, 'ú', 'Ú', '×'),
    (0x1E, 'a', 'A', 'ä'), (0x1F, 's', 'S', 'đ'), (0x20, 'd', 'D', 'Đ'), (0x21, 'f', 'F', '['), (0x22, 'g', 'G', ']'),
    letter!(0x23, 'h'), (0x24, 'j', 'J', 'í'), (0x25, 'k', 'K', 'ł'), (0x26, 'l', 'L', 'Ł'),
    (0x27, 'é', 'É', '$'), (0x28, 'á', 'Á', 'ß'), (0x2B, 'ű', 'Ű', '¤'),
    (0x56, 'í', 'Í', '<'),
    (0x2C, 'y', 'Y', '>'), (0x2D, 'x', 'X', '#'), (0x2E, 'c', 'C', '&'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), letter!(0x32, 'm'),
    (0x33, ',', '?', ';'), (0x34, '.', ':', '>'), (0x35, '-', '_', '*'),
];

/// Croatia and Slovenia (QWERTZ): š, đ, č, ć and ž on the right, the
/// cedilla and diaeresis dead left of the digits.
const HR: &[KeyDef] = &[
    (0x29, '¸', '¨', '\0'),
    (0x02, '1', '!', '~'), (0x03, '2', '"', 'ˇ'), (0x04, '3', '#', '^'), (0x05, '4', '$', '˘'),
    (0x06, '5', '%', '°'), (0x07, '6', '&', '˛'), (0x08, '7', '/', '`'), (0x09, '8', '(', '˙'),
    (0x0A, '9', ')', '´'), (0x0B, '0', '=', '˝'), (0x0C, '\'', '?', '¨'), (0x0D, '+', '*', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'š', 'Š', '÷'), (0x1B, 'đ', 'Đ', '×'),
    letter!(0x1E, 'a'), letter!(0x1F, 's'), letter!(0x20, 'd'), (0x21, 'f', 'F', '['), (0x22, 'g', 'G', ']'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), (0x25, 'k', 'K', 'ł'), (0x26, 'l', 'L', 'Ł'),
    (0x27, 'č', 'Č', '\0'), (0x28, 'ć', 'Ć', 'ß'), (0x2B, 'ž', 'Ž', '¤'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'y'), letter!(0x2D, 'x'), letter!(0x2E, 'c'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), (0x32, 'm', 'M', '§'),
    (0x33, ',', ';', '\0'), (0x34, '.', ':', '\0'), (0x35, '-', '_', '\0'),
];

/// Poland, the typists' keyboard (214, QWERTZ): ż, ś, ł, ą and ó on the
/// right, their pairs shifted; the ogonek dead left of the digits (its
/// shifted `·`, which code page 852 lacks, left out).
const PL214: &[KeyDef] = &[
    (0x29, '˛', '\0', '\0'),
    (0x02, '1', '!', '~'), (0x03, '2', '"', 'ˇ'), (0x04, '3', '#', '^'), (0x05, '4', '¤', '˘'),
    (0x06, '5', '%', '°'), (0x07, '6', '&', '˛'), (0x08, '7', '/', '`'), (0x09, '8', '(', '˙'),
    (0x0A, '9', ')', '´'), (0x0B, '0', '=', '˝'), (0x0C, '+', '?', '¨'), (0x0D, '\'', '*', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ż', 'ń', '÷'), (0x1B, 'ś', 'ć', '×'),
    letter!(0x1E, 'a'), (0x1F, 's', 'S', 'đ'), (0x20, 'd', 'D', 'Đ'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), letter!(0x26, 'l'),
    (0x27, 'ł', 'Ł', '$'), (0x28, 'ą', 'ę', 'ß'), (0x2B, 'ó', 'ź', '¤'),
    (0x56, '<', '>', '\0'),
    letter!(0x2C, 'y'), (0x2D, 'x', 'X', '#'), (0x2E, 'c', 'C', '&'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), letter!(0x32, 'm'),
    (0x33, ',', ';', '<'), (0x34, '.', ':', '>'), (0x35, '-', '_', '\0'),
];

/// Poland, the programmers' keyboard (457): the US keys, the Polish
/// letters with AltGr (their capitals with Shift too).
const PL457: &[KeyDef] = &[
    (0x02, '1', '!', '\0'), (0x03, '2', '@', '\0'), (0x04, '3', '#', '\0'), (0x05, '4', '$', '\0'),
    (0x06, '5', '%', '\0'), (0x07, '6', '^', '\0'), (0x08, '7', '&', '\0'), (0x09, '8', '*', '\0'),
    (0x0A, '9', '(', '\0'), (0x0B, '0', ')', '\0'), (0x0C, '-', '_', '\0'), (0x0D, '=', '+', '\0'),
    letter!(0x10, 'q'), letter!(0x11, 'w'), (0x12, 'e', 'E', 'ę'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'y'), (0x16, 'u', 'U', '€'), letter!(0x17, 'i'), (0x18, 'o', 'O', 'ó'), letter!(0x19, 'p'),
    (0x1A, '[', '{', '\0'), (0x1B, ']', '}', '\0'),
    (0x1E, 'a', 'A', 'ą'), (0x1F, 's', 'S', 'ś'), letter!(0x20, 'd'), letter!(0x21, 'f'), letter!(0x22, 'g'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), letter!(0x25, 'k'), (0x26, 'l', 'L', 'ł'),
    (0x27, ';', ':', '\0'), (0x28, '\'', '"', '\0'), (0x29, '`', '~', '\0'), (0x2B, '\\', '|', '\0'),
    (0x2C, 'z', 'Z', 'ż'), (0x2D, 'x', 'X', 'ź'), (0x2E, 'c', 'C', 'ć'), letter!(0x2F, 'v'), letter!(0x30, 'b'),
    (0x31, 'n', 'N', 'ń'), letter!(0x32, 'm'),
    (0x33, ',', '<', '\0'), (0x34, '.', '>', '\0'), (0x35, '/', '?', '\0'),
];

/// Romania (QWERTZ, the older standard): ă, î, ş, ţ and â on the right,
/// with the cedilla forms code page 852 has.
const RO: &[KeyDef] = &[
    (0x29, ']', '[', '\0'),
    (0x02, '1', '!', '~'), (0x03, '2', '"', 'ˇ'), (0x04, '3', '#', '^'), (0x05, '4', '¤', '˘'),
    (0x06, '5', '%', '°'), (0x07, '6', '&', '˛'), (0x08, '7', '/', '`'), (0x09, '8', '(', '˙'),
    (0x0A, '9', ')', '´'), (0x0B, '0', '=', '˝'), (0x0C, '+', '?', '¨'), (0x0D, '\'', '*', '¸'),
    (0x10, 'q', 'Q', '\\'), (0x11, 'w', 'W', '|'), (0x12, 'e', 'E', '€'), letter!(0x13, 'r'), letter!(0x14, 't'),
    letter!(0x15, 'z'), letter!(0x16, 'u'), letter!(0x17, 'i'), letter!(0x18, 'o'), letter!(0x19, 'p'),
    (0x1A, 'ă', 'Ă', '÷'), (0x1B, 'î', 'Î', '×'),
    letter!(0x1E, 'a'), (0x1F, 's', 'S', 'đ'), (0x20, 'd', 'D', 'Đ'), (0x21, 'f', 'F', '['), (0x22, 'g', 'G', ']'),
    letter!(0x23, 'h'), letter!(0x24, 'j'), (0x25, 'k', 'K', 'ł'), (0x26, 'l', 'L', 'Ł'),
    (0x27, 'ş', 'Ş', '$'), (0x28, 'ţ', 'Ţ', 'ß'), (0x2B, 'â', 'Â', '¤'),
    (0x56, '\\', '|', '\0'),
    letter!(0x2C, 'y'), (0x2D, 'x', 'X', '#'), (0x2E, 'c', 'C', '&'), (0x2F, 'v', 'V', '@'), (0x30, 'b', 'B', '{'),
    (0x31, 'n', 'N', '}'), letter!(0x32, 'm'),
    (0x33, ',', ';', '<'), (0x34, '.', ':', '>'), (0x35, '-', '_', '\0'),
];

/// The layouts Warpine has, US first (the default).
pub static LAYOUTS: [Layout; 25] = [
    Layout { code: "US", subcountries: &[], keys: US, dead: &[] },
    Layout { code: "UK", subcountries: &[166], keys: UK, dead: &[] },
    Layout { code: "GR", subcountries: &[], keys: GR, dead: &[Accent::Circumflex, Accent::Acute, Accent::Grave] },
    Layout { code: "FR", subcountries: &[189], keys: FR, dead: &[Accent::Circumflex, Accent::Diaeresis] },
    Layout { code: "SP", subcountries: &[], keys: SP, dead: &[Accent::Grave, Accent::Circumflex, Accent::Acute, Accent::Diaeresis] },
    Layout { code: "IT", subcountries: &[141], keys: IT, dead: &[] },
    Layout { code: "SV", subcountries: &[], keys: SV, dead: &[Accent::Acute, Accent::Grave, Accent::Diaeresis, Accent::Circumflex, Accent::Tilde] },
    Layout { code: "SG", subcountries: &[], keys: SG, dead: &[Accent::Circumflex, Accent::Grave, Accent::Tilde, Accent::Acute, Accent::Diaeresis] },
    // Round eight C7: more of the Command Reference's table.
    Layout { code: "SU", subcountries: &[], keys: SV, dead: ALL_DEAD },
    Layout { code: "DK", subcountries: &[], keys: DK, dead: ALL_DEAD },
    Layout { code: "NO", subcountries: &[], keys: NO, dead: ALL_DEAD },
    Layout { code: "NL", subcountries: &[], keys: NL, dead: ALL_DEAD },
    Layout { code: "BE", subcountries: &[], keys: BE, dead: ALL_DEAD },
    Layout { code: "PO", subcountries: &[], keys: PO, dead: ALL_DEAD },
    Layout { code: "SF", subcountries: &[], keys: SF, dead: ALL_DEAD },
    Layout { code: "LA", subcountries: &[], keys: LA, dead: ALL_DEAD },
    Layout { code: "BR", subcountries: &[], keys: BR, dead: ALL_DEAD },
    // Round nine C2: the Latin-2 layouts, code page 852.
    Layout { code: "CZ", subcountries: &[], keys: CZ, dead: LATIN2_DEAD },
    Layout { code: "SK", subcountries: &[], keys: SK, dead: LATIN2_DEAD },
    Layout { code: "HU", subcountries: &[], keys: HU, dead: LATIN2_DEAD },
    Layout { code: "HR", subcountries: &[], keys: HR, dead: LATIN2_DEAD },
    Layout { code: "SL", subcountries: &[], keys: HR, dead: LATIN2_DEAD },
    Layout { code: "PL", subcountries: &[214], keys: PL214, dead: LATIN2_DEAD },
    Layout { code: "PL", subcountries: &[457], keys: PL457, dead: &[] },
    Layout { code: "RO", subcountries: &[], keys: RO, dead: LATIN2_DEAD },
];

/// The default layout (`DEVINFO` absent).
pub fn us() -> &'static Layout {
    &LAYOUTS[0]
}

/// The layout the session starts with: CONFIG.SYS `DEVINFO=KBD`'s, else US.
pub fn of_session() -> &'static Layout {
    super::config_sys::load(&super::vfs::DriveManager::of_session()).devinfo_kbd.as_deref().and_then(from_devinfo).unwrap_or_else(us)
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
/// A code with several keyboards (PL 214 / 457) has a layout for each;
/// without a subcountry the first is taken.
pub fn find(code: &str, subcountry: Option<u16>) -> Result<&'static Layout, LayoutError> {
    let mut of_code = LAYOUTS.iter().filter(|l| l.code.eq_ignore_ascii_case(code)).peekable();
    let first = *of_code.peek().ok_or(LayoutError::Unknown)?;
    match subcountry {
        Some(s) => of_code.find(|l| l.subcountries.contains(&s)).ok_or(LayoutError::Subcountry),
        None => Ok(first),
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
    /// The layout's name as `DEVINFO` and `KEYB` take it: its code, with
    /// its subcountry when it has one (`PL457`), so that a child given the
    /// name finds this layout and not another of the code.
    pub fn name(&self) -> String {
        match self.subcountries.first() {
            Some(s) => format!("{}{s}", self.code),
            None => self.code.to_owned(),
        }
    }

    /// One `KbdXlate` call: scan code `scan` in shift state `shift`, with
    /// `state` the record's `fsShift` from the call before (0 to start).
    /// A dead key gives no character and leaves its accent as the state;
    /// the next key then gives its accented character, Space the accent,
    /// and any other key the accent, incomplete, with
    /// [`XLATE_STATE_KEY_FOLLOWS`]: the next call gives the key's own.
    /// A state Warpine did not set is ignored.
    pub fn xlate_step(&self, scan: u8, shift: u16, state: u16) -> XlateStep {
        let ch = self.translate(scan, shift);
        let done = |ch| XlateStep { ch, complete: true, state: 0 };
        let pending = Accent::from_state(state & 0xFF).filter(|a| self.dead.contains(a));
        match (pending, ch) {
            (_, None) => XlateStep { ch: None, complete: false, state: 0 },
            (Some(_), Some(_)) if state & XLATE_STATE_KEY_FOLLOWS != 0 => done(ch),
            (Some(accent), Some(c)) => {
                if c == ' ' { return done(Some(accent.spacing())); }
                match accent.compose(c) {
                    Some(accented) => done(Some(accented)),
                    None => XlateStep { ch: Some(accent.spacing()), complete: false,
                                        state: accent as u16 | XLATE_STATE_KEY_FOLLOWS },
                }
            }
            (None, Some(c)) => match Accent::of(c).filter(|a| self.dead.contains(a)) {
                Some(accent) => XlateStep { ch: Some('\0'), complete: false, state: accent as u16 },
                None => done(ch),
            },
        }
    }

    /// The character of scan code `scan` in shift state `state`: `None`
    /// for a key the layout does not have, `Some('\0')` for one without a
    /// character in that state (Alt, Ctrl on a non-letter).
    pub fn translate(&self, scan: u8, state: u16) -> Option<char> {
        let &(_, plain, shifted, altgr) = COMMON.iter().chain(self.keys).find(|k| k.0 == scan)?;
        let shift = state & (KBDSTF_LEFTSHIFT | KBDSTF_RIGHTSHIFT) != 0;
        if state & KBDSTF_RIGHTALT != 0 {
            // Shift with AltGr gives an AltGr letter's capital (Polish 457's
            // ą … ż, Latin-2's đ ł).
            let mut upper = altgr.to_uppercase();
            return Some(match (shift && altgr.is_lowercase(), upper.next(), upper.next()) {
                (true, Some(u), None) => u,
                _ => altgr,
            });
        }
        if state & KBDSTF_ALT != 0 { return Some('\0'); }
        if state & KBDSTF_CONTROL != 0 {
            return Some(if plain.is_ascii_lowercase() { (plain as u8 - b'a' + 1) as char } else { '\0' });
        }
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

    /// System Setup's Keyboard page lists the layouts by name
    /// (`apps/config/config.c`, between its `layouts:` marks): the same
    /// names as this table's, so it offers each layout and no other.
    #[test]
    fn system_setup_lists_these_layouts() {
        let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/apps/config/config.c")).expect("config.c");
        let list = source.split("/* layouts:begin */").nth(1).and_then(|s| s.split("/* layouts:end */").next()).expect("the marks");
        let mut listed: Vec<String> = list.split("{ \"").skip(1).map(|row| row.split('"').next().unwrap().to_owned()).collect();
        let mut own: Vec<String> = LAYOUTS.iter().map(Layout::name).collect();
        for name in &listed {
            let (code, sub) = split_name(name).expect("a layout name");
            assert_eq!(find(code, sub).map(Layout::name).as_deref(), Ok(name.as_str()), "{name}");
        }
        listed.sort();
        own.sort();
        assert_eq!(listed, own);
    }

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

    /// ADR-0139 addendum 2026-12-16: a dead key over several calls, as
    /// `KBD_SETTRANSTABLE` describes accent keys.
    #[test]
    fn dead_keys_take_several_calls() {
        let gr = find("GR", None).unwrap();
        let shift = KBDSTF_LEFTSHIFT;
        // ^ (0x29) then e: ê.
        let dead = gr.xlate_step(0x29, 0, 0);
        assert_eq!(dead, XlateStep { ch: Some('\0'), complete: false, state: Accent::Circumflex as u16 });
        assert_eq!(gr.xlate_step(0x12, 0, dead.state), XlateStep { ch: Some('ê'), complete: true, state: 0 });
        // ´ (0x0D) then Shift+E: É; Shift+´ is ` (grave) then a: à.
        let acute = gr.xlate_step(0x0D, 0, 0).state;
        assert_eq!(gr.xlate_step(0x12, shift, acute).ch, Some('É'));
        let grave = gr.xlate_step(0x0D, shift, 0).state;
        assert_eq!(grave, Accent::Grave as u16);
        assert_eq!(gr.xlate_step(0x1E, 0, grave).ch, Some('à'));
        // Space gives the accent itself.
        assert_eq!(gr.xlate_step(0x39, 0, acute), XlateStep { ch: Some('´'), complete: true, state: 0 });
        // A key the accent does not change: the accent, then the key.
        let first = gr.xlate_step(0x31, 0, dead.state);
        assert_eq!(first, XlateStep { ch: Some('^'), complete: false, state: Accent::Circumflex as u16 | XLATE_STATE_KEY_FOLLOWS });
        assert_eq!(gr.xlate_step(0x31, 0, first.state), XlateStep { ch: Some('n'), complete: true, state: 0 });
        // A state Warpine did not set, or an accent not dead in the layout, is ignored.
        assert_eq!(gr.xlate_step(0x12, 0, 0x7777).ch, Some('e'));
        assert_eq!(gr.xlate_step(0x12, 0, Accent::Tilde as u16).ch, Some('e'), "~ is not dead on GR");
        // Layouts without dead keys keep giving the spacing characters.
        assert_eq!(us().xlate_step(0x07, shift, 0), XlateStep { ch: Some('^'), complete: true, state: 0 });
        // Tilde on Swedish (AltGr+¨): ñ.
        let sv = find("SV", None).unwrap();
        let tilde = sv.xlate_step(0x1B, KBDSTF_RIGHTALT | KBDSTF_ALT, 0).state;
        assert_eq!(sv.xlate_step(0x31, 0, tilde).ch, Some('ñ'));
        // Unknown scan codes stay unknown.
        assert_eq!(gr.xlate_step(0x7F, 0, dead.state), XlateStep { ch: None, complete: false, state: 0 });
    }

    #[test]
    fn every_accent_composes_into_latin1() {
        for accent in Accent::ALL {
            assert_eq!(Accent::from_state(accent as u16), Some(accent));
            assert_eq!(Accent::of(accent.spacing()), Some(accent));
            if (accent as u16) > Accent::Tilde as u16 { continue; }
            for c in "aeiouAEIOU".chars().chain("y".chars()) {
                if let Some(composed) = accent.compose(c) {
                    assert!(u32::from(composed) < 0x100, "{composed} is Latin-1");
                    assert!(encode(composed, 850).is_some(), "{composed} in codepage 850");
                }
            }
        }
    }

    /// Round nine C2: the Latin-2 accents and their letters are all in code
    /// page 852, but the Latin-1 letters only some Latin-2 languages use
    /// (ŭ, ğ, ġ … are no Latin-2 language's).
    #[test]
    fn the_latin2_accents_are_in_codepage_852() {
        for accent in Accent::ALL {
            assert_eq!(Accent::from_state(accent as u16), Some(accent));
            assert_eq!(Accent::of(accent.spacing()), Some(accent));
            if accent == Accent::Tilde || accent == Accent::Grave { continue; }
            assert!(encode(accent.spacing(), 852).is_some(), "{accent:?}'s {} in 852", accent.spacing());
        }
        for (accent, letters) in [(Accent::Caron, "čďěľňřšťžČĎĚĽŇŘŠŤŽ"), (Accent::Ogonek, "ąęĄĘ"), (Accent::Breve, "ăĂ"),
                                  (Accent::DoubleAcute, "őűŐŰ"), (Accent::DotAbove, "żŻ"), (Accent::Cedilla, "çşţÇŞŢ"),
                                  (Accent::Ring, "ůŮ"), (Accent::Acute, "ćńśźĺŕĆŃŚŹĹŔ")] {
            let bases: String = letters.chars().map(unaccented).collect();
            let composed: String = bases.chars().filter_map(|b| accent.compose(b)).collect();
            assert_eq!(composed, letters, "{accent:?}");
            assert!(letters.chars().all(|c| encode(c, 852).is_some()), "{accent:?}'s letters in 852");
        }
    }

    /// The base letter of a Latin Extended-A letter, for the test above.
    fn unaccented(c: char) -> char {
        let pairs = "čcďděeľlňnřršsťtžzČCĎDĚEĽLŇNŘRŠSŤTŽZąaęeĄAĘEăaĂAőoűuŐOŰUżzŻZçcşsţtÇCŞSŢTůuŮUćcńnśsźzĺlŕrĆCŃNŚSŹZĹLŔR";
        let v: Vec<char> = pairs.chars().collect();
        v.chunks(2).find(|p| p[0] == c).map_or(c, |p| p[1])
    }

    /// Round nine C2: the Latin-2 layouts, their dead keys composing in
    /// code page 852, PL's two keyboards by subcountry.
    #[test]
    fn latin2_layouts() {
        let xl = |l: &Layout, keys: &[(u8, u16)]| -> Vec<char> {
            let mut state = 0;
            let mut out = Vec::new();
            for &(sc, shift) in keys {
                let mut step = l.xlate_step(sc, shift, state);
                if let Some(c) = step.ch.filter(|&c| c != '\0') { out.push(c); }
                // The accent given first: the key's own at the next call.
                if !step.complete && step.state & XLATE_STATE_KEY_FOLLOWS != 0 {
                    step = l.xlate_step(sc, shift, step.state);
                    if let Some(c) = step.ch.filter(|&c| c != '\0') { out.push(c); }
                }
                state = if step.complete { 0 } else { step.state };
            }
            out
        };
        let shift = KBDSTF_LEFTSHIFT;
        let cz = find("CZ", None).unwrap();
        assert_eq!((cz.translate(0x03, 0), cz.translate(0x27, 0), cz.translate(0x15, 0), cz.translate(0x2C, 0)),
                   (Some('ě'), Some('ů'), Some('z'), Some('y')), "QWERTZ with háčky");
        assert_eq!(xl(cz, &[(0x0D, shift), (0x2E, 0)]), vec!['č'], "Shift+´'s caron then c");
        assert_eq!(xl(cz, &[(0x0D, 0), (0x31, 0)]), vec!['ń'], "´ then n");
        assert_eq!(xl(cz, &[(0x29, shift), (0x16, 0)]), vec!['ů'], "Shift+;'s ring then u");
        assert_eq!(xl(cz, &[(0x0D, shift), (0x39, 0)]), vec!['ˇ'], "caron then Space");
        assert_eq!(xl(cz, &[(0x0D, shift), (0x02, shift)]), vec!['ˇ', '1'], "caron then a key it does not change");
        let sk = find("SK", None).unwrap();
        assert_eq!((sk.translate(0x03, 0), sk.translate(0x2B, 0), sk.translate(0x27, 0)), (Some('ľ'), Some('ň'), Some('ô')));
        let hu = find("hu", None).unwrap();
        assert_eq!((hu.translate(0x1A, 0), hu.translate(0x2B, shift), hu.translate(0x56, 0)), (Some('ő'), Some('Ű'), Some('í')));
        assert_eq!(xl(hu, &[(0x0B, KBDSTF_RIGHTALT), (0x18, 0)]), vec!['ő'], "AltGr+ö's double acute then o");
        let hr = find("HR", None).unwrap();
        assert_eq!(find("SL", None).unwrap().keys, hr.keys, "Slovenia's keys are Croatia's");
        assert_eq!((hr.translate(0x1A, 0), hr.translate(0x1B, shift), hr.translate(0x28, 0)), (Some('š'), Some('Đ'), Some('ć')));
        assert_eq!(xl(hr, &[(0x29, 0), (0x2E, 0)]), vec!['ç'], "¸ then c");
        let pl = find("PL", None).unwrap();
        assert_eq!(pl.subcountries, &[214], "the typists' keyboard first");
        assert_eq!((pl.translate(0x1A, 0), pl.translate(0x28, shift), pl.translate(0x27, 0)), (Some('ż'), Some('ę'), Some('ł')));
        assert_eq!(xl(pl, &[(0x29, 0), (0x1E, 0)]), vec!['ą'], "˛ then a");
        let pl457 = find("PL", Some(457)).unwrap();
        assert_eq!((pl457.translate(0x1E, KBDSTF_RIGHTALT), pl457.translate(0x1E, KBDSTF_RIGHTALT | shift),
                    pl457.translate(0x2D, KBDSTF_RIGHTALT), pl457.translate(0x1E, 0)), (Some('ą'), Some('Ą'), Some('ź'), Some('a')));
        assert_eq!(find("PL", Some(1)), Err(LayoutError::Subcountry));
        assert_eq!(pl457.name(), "PL457");
        let name = pl457.name();
        let (code, sub) = split_name(&name).unwrap();
        assert_eq!(find(code, sub), Ok(pl457), "a child given the name finds the same keyboard");
        assert_eq!((cz.name(), find("UK", None).unwrap().name()), ("CZ".to_owned(), "UK166".to_owned()));
        let ro = find("RO", None).unwrap();
        assert_eq!((ro.translate(0x27, 0), ro.translate(0x28, shift), ro.translate(0x1A, 0)), (Some('ş'), Some('Ţ'), Some('ă')));
        for code in ["CZ", "SK", "HU", "HR", "SL", "PL", "RO"] {
            for l in LAYOUTS.iter().filter(|l| l.code == code) {
                for &(sc, p, s, a) in l.keys {
                    for c in [p, s, a].into_iter().filter(|&c| c != '\0' && c != '€') {
                        assert!(encode(c, 852).is_some(), "{code} key {sc:#04X}'s {c} in code page 852");
                    }
                }
            }
        }
        assert_eq!(find("GR", None).unwrap().translate(0x12, KBDSTF_RIGHTALT | shift), Some('€'), "AltGr+Shift: a symbol stays");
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

    /// The layouts round eight C7 adds from the Command Reference's table:
    /// a key of each that differs from the US one, AltGr, Caps Lock, and a
    /// dead accent composing.
    #[test]
    fn more_national_layouts() {
        let compose = |l: &Layout, dead: (u8, u16), key: u8| {
            let first = l.xlate_step(dead.0, dead.1, 0);
            assert!(!first.complete, "{} {:#x} is a dead key", l.code, dead.0);
            l.xlate_step(key, 0, first.state).ch
        };
        let su = find("SU", None).unwrap();
        assert_eq!((su.translate(0x27, 0), su.translate(0x28, KBDSTF_CAPSLOCK_ON)), (Some('ö'), Some('Ä')), "Finland as Sweden");
        let dk = find("dk", None).unwrap();
        assert_eq!((dk.translate(0x27, 0), dk.translate(0x28, KBDSTF_LEFTSHIFT), dk.translate(0x09, KBDSTF_RIGHTALT)),
                   (Some('æ'), Some('Ø'), Some('[')));
        assert_eq!(compose(dk, (0x0D, 0), 0x12), Some('é'), "´ then e");
        let no = find("NO", None).unwrap();
        assert_eq!((no.translate(0x27, 0), no.translate(0x28, 0), no.translate(0x0D, 0)), (Some('ø'), Some('æ'), Some('\\')));
        assert_eq!(compose(no, (0x0D, KBDSTF_LEFTSHIFT), 0x1E), Some('à'), "` then a");
        let nl = find("NL", None).unwrap();
        assert_eq!((nl.translate(0x29, 0), nl.translate(0x08, KBDSTF_LEFTSHIFT), nl.translate(0x35, KBDSTF_LEFTSHIFT)),
                   (Some('@'), Some('_'), Some('=')));
        assert_eq!(compose(nl, (0x1A, 0), 0x16), Some('ü'), "¨ then u");
        let be = find("BE", None).unwrap();
        assert_eq!((be.translate(0x10, 0), be.translate(0x03, KBDSTF_RIGHTALT), be.translate(0x07, 0)), (Some('a'), Some('@'), Some('§')));
        assert_eq!(compose(be, (0x1A, 0), 0x12), Some('ê'), "^ then e");
        let po = find("PO", None).unwrap();
        assert_eq!((po.translate(0x27, KBDSTF_CAPSLOCK_ON), po.translate(0x28, 0)), (Some('Ç'), Some('º')));
        assert_eq!(compose(po, (0x2B, 0), 0x18), Some('õ'), "~ then o");
        let sf = find("SF", None).unwrap();
        assert_eq!((sf.translate(0x1A, 0), sf.translate(0x1A, KBDSTF_LEFTSHIFT), sf.translate(0x27, 0)), (Some('è'), Some('ü'), Some('é')));
        let la = find("LA", None).unwrap();
        assert_eq!((la.translate(0x27, 0), la.translate(0x10, KBDSTF_RIGHTALT), la.translate(0x0D, 0)), (Some('ñ'), Some('@'), Some('¿')));
        assert_eq!(compose(la, (0x1A, 0), 0x1E), Some('á'), "´ then a");
        let br = find("BR", None).unwrap();
        assert_eq!((br.translate(0x27, 0), br.translate(0x73, 0), br.translate(0x35, KBDSTF_LEFTSHIFT)), (Some('ç'), Some('/'), Some(':')));
        assert_eq!(compose(br, (0x28, 0), 0x1E), Some('ã'), "~ then a");
        assert_eq!(compose(br, (0x07, KBDSTF_LEFTSHIFT), 0x16), Some('ü'), "Shift+6's ¨ then u");
        for code in ["SU", "DK", "NO", "NL", "BE", "PO", "SF", "LA", "BR"] {
            let l = find(code, None).unwrap();
            assert!((0x10..=0x19).all(|sc| l.translate(sc, 0).is_some_and(|c| c.is_alphanumeric() || c == '\0')), "{code}: the top letter row");
            assert_eq!(find(code, Some(1)), Err(LayoutError::Subcountry), "{code}: no subcountry described");
        }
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
