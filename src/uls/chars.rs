// SPDX-License-Identifier: GPL-3.0-or-later
//! What a character is (ADR-0234): the `UNICTYPE` of each `UniChar`, worked
//! out once from Unicode's properties, and the names of the attributes.
//!
//! IBM names the attributes and says little about which characters have
//! them. Where its text and POSIX's definitions, which it repeats, leave a
//! choice, the choice is Warpine's own (**unverified**).

use std::collections::HashMap;
use std::sync::LazyLock;

use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_properties::props::{BidiClass, BidiMirrored, Diacritic, EastAsianWidth, GeneralCategory as Gc, Ideographic, IndicSyllabicCategory,
                            Script, WhiteSpace};
use icu_properties::{CodePointMapData, CodePointSetData};

// `itype` (CT_*).
pub const CT_UPPER: u16 = 0x0001;
pub const CT_LOWER: u16 = 0x0002;
pub const CT_DIGIT: u16 = 0x0004;
pub const CT_SPACE: u16 = 0x0008;
pub const CT_PUNCT: u16 = 0x0010;
pub const CT_CNTRL: u16 = 0x0020;
pub const CT_BLANK: u16 = 0x0040;
pub const CT_XDIGIT: u16 = 0x0080;
pub const CT_ALPHA: u16 = 0x0100;
pub const CT_ALNUM: u16 = 0x0200;
pub const CT_GRAPH: u16 = 0x0400;
pub const CT_PRINT: u16 = 0x0800;
pub const CT_NUMBER: u16 = 0x1000;
pub const CT_SYMBOL: u16 = 0x2000;
pub const CT_ASCII: u16 = 0x8000;
/// What `C1_*` names: the attributes Win32 has too (`CT_CTYPE1`).
const C1_MASK: u16 = 0x01FF;

// `bidi` (C2_*).
const C2_NOTAPPLICABLE: u8 = 0x00;
const C2_LEFTTORIGHT: u8 = 0x01;
const C2_RIGHTTOLEFT: u8 = 0x02;
const C2_EUROPENUMBER: u8 = 0x03;
const C2_EUROPESEPARATOR: u8 = 0x04;
const C2_EUROPETERMINATOR: u8 = 0x05;
const C2_ARABICNUMBER: u8 = 0x06;
const C2_COMMONSEPARATOR: u8 = 0x07;
const C2_BLOCKSEPARATOR: u8 = 0x08;
/// Win32's `C2_SEGMENTSEPARATOR`; OS/2's header leaves its number out.
const C2_SEGMENTSEPARATOR: u8 = 0x09;
const C2_WHITESPACE: u8 = 0x0A;
const C2_OTHERNEUTRAL: u8 = 0x0B;
const C2_MIRRORED: u8 = 0x0C;

// `charset` (CHS_*; 0, CHS_NONCHAR, is no character's).
const CHS_OTHER: u8 = 0x01;
const CHS_PUNCTSTART: u8 = 0x20;
const CHS_PUNCTEND: u8 = 0x21;
const CHS_DINGBAT: u8 = 0x22;
const CHS_MATH: u8 = 0x23;
const CHS_APL: u8 = 0x24;
const CHS_ARROW: u8 = 0x25;
const CHS_BOX: u8 = 0x26;
const CHS_DASH: u8 = 0x27;
const CHS_CURRENCY: u8 = 0x28;
const CHS_FRACTION: u8 = 0x29;
const CHS_LINESEP: u8 = 0x2A;
const CHS_USERDEF: u8 = 0x2B;
const SCRIPTS: &[(Script, u8)] = &[
    (Script::Latin, 0x02), (Script::Cyrillic, 0x03), (Script::Arabic, 0x04), (Script::Greek, 0x05), (Script::Hebrew, 0x06), (Script::Thai, 0x07),
    (Script::Katakana, 0x08), (Script::Hiragana, 0x09), (Script::Hangul, 0x0A), (Script::Bopomofo, 0x0B), (Script::Devanagari, 0x0C),
    (Script::Telugu, 0x0D), (Script::Bengali, 0x0E), (Script::Gujarati, 0x0F), (Script::Gurmukhi, 0x10), (Script::Tamil, 0x11), (Script::Lao, 0x12),
];

// `extend` (C3_*).
const C3_NONSPACING: u16 = 0x0001;
const C3_DIACRITIC: u16 = 0x0002;
const C3_VOWELMARK: u16 = 0x0004;
const C3_SYMBOL: u16 = 0x0008;
const C3_KATAKANA: u16 = 0x0010;
const C3_HIRAGANA: u16 = 0x0020;
const C3_HALFWIDTH: u16 = 0x0040;
const C3_FULLWIDTH: u16 = 0x0080;
const C3_IDEOGRAPH: u16 = 0x0100;
const C3_KASHIDA: u16 = 0x0200;
const C3_ALPHA: u16 = 0x8000;
/// What Win32 has too (`CT_CTYPE3`).
const C3_MASK: u16 = 0x83FF;
/// The Arabic tatweel.
const KASHIDA: char = '\u{640}';
/// The Arabic and Hebrew points that are vowels, which no property tells
/// from the other points.
const VOWEL_POINTS: [std::ops::RangeInclusive<char>; 4] = ['\u{5B0}'..='\u{5BB}', '\u{5C7}'..='\u{5C7}', '\u{64B}'..='\u{650}', '\u{670}'..='\u{670}'];

/// `codepage` (CCP_*): the code pages that have the character. `CCP_SYMB`,
/// OS/2's symbol font, is none Warpine knows.
const CODEPAGES: [(u32, u16); 7] = [(437, 0x01), (850, 0x02), (1252, 0x08), (1250, 0x10), (1251, 0x20), (1254, 0x40), (1257, 0x80)];

/// `UNICTYPE`: what LIBUNI tells of a character.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CharType {
    pub itype: u16,
    pub bidi: u8,
    pub charset: u8,
    pub extend: u16,
    pub codepage: u16,
}

/// The size of a `UNICTYPE`.
pub const CHAR_TYPE_BYTES: usize = 8;

impl CharType {
    pub fn to_bytes(self) -> [u8; CHAR_TYPE_BYTES] {
        let [i, e, c] = [self.itype, self.extend, self.codepage].map(u16::to_le_bytes);
        [i[0], i[1], self.bidi, self.charset, e[0], e[1], c[0], c[1]]
    }
}

/// The types there are, and which each `UniChar` has. The first is no
/// character's: half of a surrogate pair, or a place Unicode left free.
pub struct CharTypes {
    pub types: Vec<CharType>,
    index: Vec<u16>,
}

/// The one table, made when a program first asks.
pub static CHAR_TYPES: LazyLock<CharTypes> = LazyLock::new(CharTypes::new);

impl CharTypes {
    fn new() -> Self {
        let codepages = codepages_of();
        let mut types = vec![CharType::default()];
        let mut places = HashMap::from([(CharType::default(), 0u16)]);
        let index = (0..=u16::MAX).map(|u| {
            let codepage = codepages.get(&u).copied().unwrap_or(0);
            let t = char::from_u32(u32::from(u)).map_or_else(CharType::default, |c| type_of(c, codepage));
            *places.entry(t).or_insert_with(|| { types.push(t); (types.len() - 1) as u16 })
        }).collect();
        Self { types, index }
    }

    /// The place in `types` of `c`'s.
    pub fn index(&self, c: u16) -> u16 { self.index[usize::from(c)] }
    pub fn get(&self, c: u16) -> CharType { self.types[usize::from(self.index(c))] }
}

/// The `CCP_*` bits of every character one of [`CODEPAGES`] has.
fn codepages_of() -> HashMap<u16, u16> {
    let mut found: HashMap<u16, u16> = HashMap::new();
    for (cp, bit) in CODEPAGES {
        for byte in 0..=u8::MAX {
            for u in crate::loader::codepage::cp_decode_strict(&[byte], cp).unwrap_or_default().encode_utf16() {
                *found.entry(u).or_default() |= bit;
            }
        }
    }
    found
}

fn type_of(c: char, codepage: u16) -> CharType {
    let category = CodePointMapData::<Gc>::new().get(c);
    if category == Gc::Unassigned { return CharType::default(); }
    let itype = itype(c, category);
    let extend = extended(c, category, itype);
    CharType { itype, bidi: bidi(c), charset: charset(c, category), extend, codepage }
}

fn is_letter(category: Gc) -> bool {
    use Gc::*;
    matches!(category, UppercaseLetter | LowercaseLetter | TitlecaseLetter | ModifierLetter | OtherLetter | LetterNumber | NonspacingMark | SpacingMark
                       | EnclosingMark)
}
fn is_symbol(category: Gc) -> bool {
    use Gc::*;
    matches!(category, MathSymbol | CurrencySymbol | ModifierSymbol | OtherSymbol)
}
fn is_control(category: Gc) -> bool {
    use Gc::*;
    matches!(category, Control | Format | LineSeparator | ParagraphSeparator)
}

/// The `CT_*` attributes, by POSIX's definitions, which IBM repeats: what
/// prints is a space, a letter, a digit or else punctuation, symbols too.
fn itype(c: char, category: Gc) -> u16 {
    let white = CodePointSetData::new::<WhiteSpace>().contains(c);
    let control = is_control(category);
    let number = category == Gc::DecimalNumber;
    let own = category == Gc::PrivateUse;
    let graph = !control && !white;
    let letter = is_letter(category);
    [(category == Gc::UppercaseLetter, CT_UPPER), (category == Gc::LowercaseLetter, CT_LOWER), (c.is_ascii_digit(), CT_DIGIT), (white, CT_SPACE),
     (graph && !letter && !number && !own, CT_PUNCT), (control, CT_CNTRL), (matches!(c, ' ' | '\t'), CT_BLANK), (c.is_ascii_hexdigit(), CT_XDIGIT),
     (letter, CT_ALPHA), (letter || number, CT_ALNUM), (graph, CT_GRAPH), (!control, CT_PRINT), (number, CT_NUMBER), (is_symbol(category), CT_SYMBOL),
     (c.is_ascii(), CT_ASCII)]
        .iter().filter(|(has, _)| *has).fold(0, |all, (_, bit)| all | bit)
}

fn bidi(c: char) -> u8 {
    match CodePointMapData::<BidiClass>::new().get(c) {
        BidiClass::LeftToRight => C2_LEFTTORIGHT,
        BidiClass::RightToLeft | BidiClass::ArabicLetter => C2_RIGHTTOLEFT,
        BidiClass::EuropeanNumber => C2_EUROPENUMBER,
        BidiClass::EuropeanSeparator => C2_EUROPESEPARATOR,
        BidiClass::EuropeanTerminator => C2_EUROPETERMINATOR,
        BidiClass::ArabicNumber => C2_ARABICNUMBER,
        BidiClass::CommonSeparator => C2_COMMONSEPARATOR,
        BidiClass::ParagraphSeparator => C2_BLOCKSEPARATOR,
        BidiClass::SegmentSeparator => C2_SEGMENTSEPARATOR,
        BidiClass::WhiteSpace => C2_WHITESPACE,
        BidiClass::OtherNeutral if CodePointSetData::new::<BidiMirrored>().contains(c) => C2_MIRRORED,
        BidiClass::OtherNeutral => C2_OTHERNEUTRAL,
        _ => C2_NOTAPPLICABLE,
    }
}

fn charset(c: char, category: Gc) -> u8 {
    match (c, category) {
        ('\u{2190}'..='\u{21FF}', _) => CHS_ARROW,
        ('\u{2336}'..='\u{237A}', _) => CHS_APL,
        ('\u{2500}'..='\u{259F}', _) => CHS_BOX,
        ('\u{2700}'..='\u{27BF}', _) => CHS_DINGBAT,
        (_, Gc::CurrencySymbol) => CHS_CURRENCY,
        (_, Gc::MathSymbol) => CHS_MATH,
        (_, Gc::DashPunctuation) => CHS_DASH,
        (_, Gc::OpenPunctuation | Gc::InitialPunctuation) => CHS_PUNCTSTART,
        (_, Gc::ClosePunctuation | Gc::FinalPunctuation) => CHS_PUNCTEND,
        (_, Gc::LineSeparator | Gc::ParagraphSeparator) => CHS_LINESEP,
        (_, Gc::PrivateUse) => CHS_USERDEF,
        ('\u{2200}'..='\u{22FF}', _) => CHS_MATH,
        ('\u{BC}'..='\u{BE}' | '\u{2150}'..='\u{215F}' | '\u{2189}', _) => CHS_FRACTION,
        _ => {
            let script = CodePointMapData::<Script>::new().get(c);
            SCRIPTS.iter().find(|(s, _)| *s == script).map_or(CHS_OTHER, |(_, n)| *n)
        }
    }
}

fn extended(c: char, category: Gc, itype: u16) -> u16 {
    let script = CodePointMapData::<Script>::new().get(c);
    let width = CodePointMapData::<EastAsianWidth>::new().get(c);
    let vowel = CodePointMapData::<IndicSyllabicCategory>::new().get(c) == IndicSyllabicCategory::VowelDependent || VOWEL_POINTS.iter().any(|r| r.contains(&c));
    [(matches!(category, Gc::NonspacingMark | Gc::EnclosingMark), C3_NONSPACING), (CodePointSetData::new::<Diacritic>().contains(c) && !vowel, C3_DIACRITIC),
     (vowel, C3_VOWELMARK), (is_symbol(category), C3_SYMBOL), (script == Script::Katakana || c == PROLONGED, C3_KATAKANA),
     (script == Script::Hiragana, C3_HIRAGANA), (width == EastAsianWidth::Halfwidth, C3_HALFWIDTH), (width == EastAsianWidth::Fullwidth, C3_FULLWIDTH),
     (CodePointSetData::new::<Ideographic>().contains(c), C3_IDEOGRAPH), (c == KASHIDA, C3_KASHIDA), (itype & CT_ALPHA != 0, C3_ALPHA)]
        .iter().filter(|(has, _)| *has).fold(0, |all, (_, bit)| all | bit)
}

/// The mark that lengthens a vowel in katakana, of no script to Unicode.
pub(super) const PROLONGED: char = '\u{30FC}';

/// Which part of a character's type `UniQueryStringType` gives (CT_ITYPE
/// …), one word a character; `None` for a kind there is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { Itype, Bidi, Charset, Extended, Codepage, Index, Ctype1, Ctype2, Ctype3 }

impl Kind {
    pub fn of(kind: u32) -> Option<Self> {
        use Kind::*;
        [Itype, Bidi, Charset, Extended, Codepage, Index, Ctype1, Ctype2, Ctype3].get(usize::try_from(kind).ok()?.checked_sub(1)?).copied()
    }

    pub fn word(self, c: u16) -> u16 {
        let t = CHAR_TYPES.get(c);
        match self {
            Kind::Itype => t.itype,
            Kind::Bidi => u16::from(t.bidi),
            Kind::Charset => u16::from(t.charset),
            Kind::Extended => t.extend,
            Kind::Codepage => t.codepage,
            Kind::Index => CHAR_TYPES.index(c),
            Kind::Ctype1 => t.itype & C1_MASK,
            // Win32 has no number for what is mirrored.
            Kind::Ctype2 => u16::from(if t.bidi == C2_MIRRORED { C2_OTHERNEUTRAL } else { t.bidi }),
            Kind::Ctype3 => t.extend & C3_MASK,
        }
    }
}

// ── Attributes by name ───────────────────────────────────────────────────

/// An attribute, or several, as the number `UniQueryAttr` gives. The three
/// kinds of names use the same numbers for different things, so the number
/// says which it is; that is Warpine's own (**unverified**): the `CT_*` in
/// the low half as they are, the `C3_*` in the high half, and a character
/// set or a direction under a mark no `C3_*` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attribute(u32);

const EXTENDED_SHIFT: u32 = 16;
const IS_CHARSET: u32 = 0x4000_0000;
const IS_BIDI: u32 = 0x2000_0000;

/// The names of attributes that can be put together.
const ATTRIBUTES: &[(&str, u16, u16)] = &[
    ("alnum", CT_ALNUM, 0), ("alpha", CT_ALPHA, 0), ("ascii", CT_ASCII, 0), ("blank", CT_BLANK, 0), ("cntrl", CT_CNTRL, 0),
    ("diacritic", 0, C3_DIACRITIC), ("digit", CT_DIGIT, 0), ("fullwidth", 0, C3_FULLWIDTH), ("graph", CT_GRAPH, 0), ("halfwidth", 0, C3_HALFWIDTH),
    ("hiragana", 0, C3_HIRAGANA), ("ideograph", 0, C3_IDEOGRAPH), ("kashida", 0, C3_KASHIDA), ("katakana", 0, C3_KATAKANA), ("lower", CT_LOWER, 0),
    ("nonspacing", 0, C3_NONSPACING), ("nsdiacritic", 0, C3_NONSPACING | C3_DIACRITIC), ("nsvowel", 0, C3_NONSPACING | C3_VOWELMARK),
    ("number", CT_NUMBER, 0), ("print", CT_PRINT, 0), ("punct", CT_PUNCT, 0), ("space", CT_SPACE, 0), ("symbol", CT_SYMBOL, 0), ("upper", CT_UPPER, 0),
    ("vowelmark", 0, C3_VOWELMARK), ("xdigit", CT_XDIGIT, 0),
];

/// The names of character sets. IBM's text spells Telugu "telegu".
const CHARSETS: &[(&str, u8)] = &[
    ("_latin", 0x02), ("_cyrillic", 0x03), ("_arabic", 0x04), ("_greek", 0x05), ("_hebrew", 0x06), ("_thai", 0x07), ("_katakana", 0x08), ("_hiragana", 0x09),
    ("_hanguel", 0x0A), ("_bopomofo", 0x0B), ("_devanagari", 0x0C), ("_telegu", 0x0D), ("_telugu", 0x0D), ("_bengali", 0x0E), ("_gujarati", 0x0F),
    ("_gurmukhi", 0x10), ("_tamil", 0x11), ("_lao", 0x12), ("_punctstart", CHS_PUNCTSTART), ("_punctend", CHS_PUNCTEND), ("_dingbat", CHS_DINGBAT),
    ("_math", CHS_MATH), ("_apl", CHS_APL), ("_arrow", CHS_ARROW), ("_box", CHS_BOX), ("_dash", CHS_DASH), ("_currency", CHS_CURRENCY),
    ("_fraction", CHS_FRACTION), ("_linesep", CHS_LINESEP), ("_userdef", CHS_USERDEF),
];

/// The names of directions.
const DIRECTIONS: &[(&str, u8)] = &[
    ("#left", C2_LEFTTORIGHT), ("#right", C2_RIGHTTOLEFT), ("#euronum", C2_EUROPENUMBER), ("#eurosep", C2_EUROPESEPARATOR), ("#euroterm", C2_EUROPETERMINATOR),
    ("#arabicnum", C2_ARABICNUMBER), ("#commonsep", C2_COMMONSEPARATOR), ("#blocksep", C2_BLOCKSEPARATOR), ("#whitespace", C2_WHITESPACE),
    ("#neutral", C2_OTHERNEUTRAL), ("#mirrored", C2_MIRRORED),
];

impl Attribute {
    /// The attribute a program's number means.
    pub fn from_number(n: u32) -> Self { Self(n) }
    pub fn number(self) -> u32 { self.0 }

    /// The attribute of one name, in lower case as IBM says.
    pub fn named(name: &str) -> Option<Self> {
        let of = |list: &[(&str, u8)], mark: u32| list.iter().find(|(n, _)| *n == name).map(|(_, v)| Self(mark | u32::from(*v)));
        ATTRIBUTES.iter().find(|(n, ..)| *n == name).map(|(_, ct, c3)| Self(u32::from(*ct) | u32::from(*c3) << EXTENDED_SHIFT))
            .or_else(|| of(CHARSETS, IS_CHARSET)).or_else(|| of(DIRECTIONS, IS_BIDI))
    }

    /// The attributes of a list of names with spaces between. `None` for no
    /// name, an unknown one, or a set or direction beside another.
    pub fn of_names(names: &str) -> Option<Self> {
        let all = names.split_whitespace().map(Self::named).collect::<Option<Vec<_>>>()?;
        match all[..] {
            [] => None,
            [one] => Some(one),
            _ if all.iter().any(|a| a.0 & (IS_CHARSET | IS_BIDI) != 0) => None,
            _ => Some(Self(all.iter().fold(0, |n, a| n | a.0))),
        }
    }

    /// Whether `c` has none of it.
    pub fn is_nothing_of(self, c: u16) -> bool {
        if self.0 & (IS_CHARSET | IS_BIDI) != 0 { return !self.is_of(c); }
        let t = CHAR_TYPES.get(c);
        (u32::from(t.itype) | u32::from(t.extend) << EXTENDED_SHIFT) & self.0 == 0
    }

    /// Whether `c` has it, or all of them.
    pub fn is_of(self, c: u16) -> bool {
        let t = CHAR_TYPES.get(c);
        let low = self.0 & u32::from(u16::MAX);
        match self.0 & (IS_CHARSET | IS_BIDI) {
            0 => {
                let has = u32::from(t.itype) | u32::from(t.extend) << EXTENDED_SHIFT;
                self.0 != 0 && has & self.0 == self.0
            }
            IS_CHARSET => low == u32::from(t.charset),
            IS_BIDI => low == u32::from(t.bidi),
            _ => false,
        }
    }
}

// ── Numbers ──────────────────────────────────────────────────────────────

/// Han numerals, the ones for accounts among them.
const HAN_NUMERALS: &[(&str, i32)] = &[
    ("〇零", 0), ("一壱壹弌", 1), ("二弐貳贰弍", 2), ("三参參叁弎", 3), ("四肆", 4), ("五伍", 5), ("六陸陆", 6), ("七柒漆", 7), ("八捌", 8), ("九玖", 9),
    ("十拾", 10), ("廿", 20), ("卅", 30), ("百佰", 100), ("千仟", 1000), ("万萬", 10_000), ("億亿", 100_000_000),
];
/// The numerals from U+2160 and from U+2170: Ⅰ to Ⅻ, Ⅼ, Ⅽ, Ⅾ, Ⅿ.
const ROMAN: [i32; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 50, 100, 500, 1000];

/// `UniQueryNumericValue`: the number `u` stands for, a hexadecimal digit's
/// among them; `None` where it stands for none, or for a fraction.
pub fn numeric_value(u: u16) -> Option<i32> {
    let c = char::from_u32(u32::from(u))?;
    if let Some(d) = c.to_digit(16) { return Some(d as i32); }
    let is_digit = |u: u16| CHAR_TYPES.get(u).itype & CT_NUMBER != 0;
    if is_digit(u) {
        // Unicode keeps the ten digits of a script together, from zero.
        return Some((1..=u).take_while(|back| is_digit(u - back)).count() as i32 % 10);
    }
    if let 0x2160..=0x217F = u { return Some(ROMAN[usize::from(u - 0x2160) % ROMAN.len()]); }
    if let Some((_, n)) = HAN_NUMERALS.iter().find(|(han, _)| han.contains(c)) { return Some(*n); }
    // A digit in another form: ², ①, ⑽, ⒈.
    let plain = DecomposingNormalizerBorrowed::new_nfkd().normalize(c.encode_utf8(&mut [0; 4])).into_owned();
    let digits = plain.trim_matches(['(', ')', '.']);
    (plain.chars().ne([c]) && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(c: char) -> u16 { u16::try_from(u32::from(c)).expect("a UniChar") }
    fn has(c: char, names: &str) -> bool { Attribute::of_names(names).expect(names).is_of(u(c)) }

    #[test]
    fn ascii_is_as_the_c_library_has_it() {
        for b in 0..0x80u8 {
            let c = char::from(b);
            for (name, want) in [("upper", b.is_ascii_uppercase()), ("lower", b.is_ascii_lowercase()), ("digit", b.is_ascii_digit()), ("alpha", b.is_ascii_alphabetic()),
                                 ("alnum", b.is_ascii_alphanumeric()), ("xdigit", b.is_ascii_hexdigit()), ("punct", b.is_ascii_punctuation()),
                                 ("cntrl", b.is_ascii_control()), ("graph", b.is_ascii_graphic()), ("print", b.is_ascii_graphic() || b == b' '),
                                 ("space", b.is_ascii_whitespace() || b == 0x0B), ("blank", b == b' ' || b == b'\t'), ("ascii", true)] {
                assert_eq!(has(c, name), want, "{name} of {b:#x}");
            }
        }
    }

    /// POSIX's rules, which IBM repeats, for every character there is.
    #[test]
    fn attributes_agree_with_each_other() {
        for c in 0..=u16::MAX {
            let t = CHAR_TYPES.get(c).itype;
            let is = |a: u16| t & a != 0;
            if !is(CT_PRINT | CT_CNTRL) {
                assert_eq!(CHAR_TYPES.index(c), 0, "{c:#x} is no character");
                continue;
            }
            assert_ne!(is(CT_PRINT), is(CT_CNTRL), "{c:#x}");
            assert_eq!(is(CT_ALNUM), is(CT_ALPHA) || is(CT_NUMBER), "{c:#x}");
            assert!(!is(CT_UPPER | CT_LOWER) || is(CT_ALPHA), "{c:#x}");
            assert!(!is(CT_DIGIT) || (is(CT_XDIGIT) && is(CT_NUMBER)), "{c:#x}");
            assert!(!is(CT_PUNCT) || (is(CT_GRAPH) && !is(CT_ALNUM)), "{c:#x}");
            assert!(!is(CT_SYMBOL) || is(CT_PUNCT), "{c:#x}");
            assert!(!is(CT_BLANK) || is(CT_SPACE), "{c:#x}");
            assert!(!is(CT_GRAPH) || (is(CT_PRINT) && !is(CT_SPACE)), "{c:#x}");
        }
        assert!(CHAR_TYPES.types.len() < 2000, "{} types", CHAR_TYPES.types.len());
    }

    #[test]
    fn characters_of_many_scripts() {
        for (c, names) in [('É', "upper alpha"), ('ß', "lower"), ('Ж', "upper"), ('漢', "alpha ideograph"), ('あ', "alpha hiragana"), ('ア', "katakana"),
                           ('ー', "katakana"), ('ｱ', "katakana halfwidth"), ('Ａ', "upper fullwidth"), ('٣', "number alnum"), ('€', "symbol punct"),
                           ('\u{3000}', "space print"), ('\u{2028}', "space cntrl"), ('\u{301}', "nsdiacritic"), ('\u{64E}', "nsvowel"), ('ـ', "kashida"),
                           ('漢', "_none")] {
            if names == "_none" { assert_eq!(Attribute::of_names(names), None); continue; }
            assert!(has(c, names), "{c}: {names}");
        }
        assert!(!has('٣', "digit"), "0 to 9 alone");
        assert!(!has('漢', "upper") && !has('a', "alpha digit"), "all of them");
        for (c, set) in [('a', "_latin"), ('я', "_cyrillic"), ('ω', "_greek"), ('א', "_hebrew"), ('ع', "_arabic"), ('ไ', "_thai"), ('ㄅ', "_bopomofo"),
                         ('한', "_hanguel"), ('త', "_telegu"), ('¥', "_currency"), ('→', "_arrow"), ('║', "_box"), ('½', "_fraction"), ('—', "_dash"),
                         ('「', "_punctstart"), ('」', "_punctend"), ('∑', "_math"), ('⍋', "_apl"), ('✂', "_dingbat"), ('\u{E000}', "_userdef")] {
            assert!(has(c, set), "{c}: {set}");
        }
        for (c, way) in [('a', "#left"), ('א', "#right"), ('5', "#euronum"), ('٣', "#arabicnum"), ('$', "#euroterm"), ('+', "#eurosep"), (',', "#commonsep"),
                         ('\n', "#blocksep"), (' ', "#whitespace"), ('!', "#neutral"), ('(', "#mirrored")] {
            assert!(has(c, way), "{c}: {way}");
        }
    }

    #[test]
    fn half_a_pair_and_free_places_are_nothing() {
        for c in [0xD800, 0xDFFF, 0xFFFF, 0x0378] {
            assert_eq!(CHAR_TYPES.get(c), CharType::default(), "{c:#x}");
        }
    }

    #[test]
    fn code_pages_that_have_a_character() {
        let of = |c| CHAR_TYPES.get(u(c)).codepage;
        assert_eq!(of('A'), 0xFB);
        assert_eq!(of('é') & 0x3B, 0x1B, "all but Cyrillic's");
        assert_eq!(of('Ж'), 0x20);
        assert_eq!(of('漢'), 0);
    }

    #[test]
    fn names_go_together_or_not() {
        assert_eq!(Attribute::of_names("alpha  xdigit").map(Attribute::number), Some(u32::from(CT_ALPHA | CT_XDIGIT)));
        for bad in ["", "  ", "Alpha", "alpha nothing", "alpha _latin", "#left #right"] {
            assert_eq!(Attribute::of_names(bad), None, "{bad:?}");
        }
        assert!(!Attribute::from_number(0).is_of(u('a')));
        assert!(!Attribute::from_number(u32::MAX).is_of(u('a')));
        // Every name has a number of its own, but for the two spellings.
        let names = ATTRIBUTES.iter().map(|(n, ..)| *n).chain(CHARSETS.iter().chain(DIRECTIONS).map(|(n, _)| *n));
        let numbers: std::collections::HashSet<u32> = names.clone().map(|n| Attribute::named(n).expect(n).number()).collect();
        assert_eq!(numbers.len() + 1, names.count());
    }

    #[test]
    fn kinds_of_a_strings_types() {
        assert_eq!([0, 10, u32::MAX].map(Kind::of), [None; 3]);
        let words = |c: char| [1, 2, 3, 4, 7, 8, 9].map(|k| Kind::of(k).expect("a kind").word(u(c)));
        assert_eq!(words('A'), [0x8F81, 1, 2, 0x8000, 0x0181, 1, 0x8000]);
        assert_eq!(words('(')[1], 0x0C);
        assert_eq!(words('(')[5], 0x0B, "Win32 knows no mirrored ones");
        let index = Kind::of(6).expect("the index").word(u('A'));
        assert_eq!(CHAR_TYPES.types[usize::from(index)], CHAR_TYPES.get(u('A')));
        assert_eq!(CHAR_TYPES.get(u('A')).to_bytes(), [0x81, 0x8F, 1, 2, 0, 0x80, 0xFB, 0]);
    }

    #[test]
    fn numbers_characters_stand_for() {
        for (c, n) in [('0', 0), ('7', 7), ('f', 15), ('A', 10), ('٣', 3), ('९', 9), ('๕', 5), ('໒', 2), ('５', 5), ('²', 2), ('①', 1), ('⑳', 20), ('⑽', 10),
                       ('⒈', 1), ('Ⅻ', 12), ('ⅿ', 1000), ('三', 3), ('参', 3), ('萬', 10_000), ('〇', 0)] {
            assert_eq!(numeric_value(u(c)), Some(n), "{c}");
        }
        for c in ['g', ' ', '½', '.', '(', 'é', '山'] { assert_eq!(numeric_value(u(c)), None, "{c}"); }
        assert_eq!(numeric_value(0xD800), None);
    }
}
