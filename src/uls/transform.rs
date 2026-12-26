// SPDX-License-Identifier: GPL-3.0-or-later
//! Characters changed into others (ADR-0234): the other case, one character
//! into one, and the transforms of `UniTransformStr`.

use std::collections::HashMap;
use std::sync::LazyLock;

use icu_casemap::CaseMapper;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory as Gc;

use super::chars::PROLONGED;

/// Whose rules a change of case follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Casing {
    #[default]
    Unicode,
    /// Turkish and Azerbaijani: i and İ, ı and I.
    Turkic,
}

impl Casing {
    pub fn of_language(language: &str) -> Self {
        if matches!(language, "tr" | "az") { Self::Turkic } else { Self::Unicode }
    }

    pub fn upper(self, c: char) -> char {
        if self == Self::Turkic && c == 'i' { return 'İ'; }
        CaseMapper::new().simple_uppercase(c)
    }

    pub fn lower(self, c: char) -> char {
        if self == Self::Turkic && c == 'I' { return 'ı'; }
        CaseMapper::new().simple_lowercase(c)
    }

    /// `upper` of one `UniChar`; half of a pair stays.
    pub fn upper_unit(self, u: u16) -> u16 { of_unit(u, |c| self.upper(c)) }
    pub fn lower_unit(self, u: u16) -> u16 { of_unit(u, |c| self.lower(c)) }
}

fn of_unit(u: u16, f: impl Fn(char) -> char) -> u16 {
    char::from_u32(u32::from(u)).and_then(|c| u16::try_from(u32::from(f(c))).ok()).unwrap_or(u)
}

/// `text` with each character changed by `f`, half pairs left as they are.
pub fn each_char(text: &[u16], f: impl Fn(char) -> char) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    for c in char::decode_utf16(text.iter().copied()) {
        match c {
            Ok(c) => out.extend_from_slice(f(c).encode_utf16(&mut [0; 2])),
            Err(half) => out.push(half.unpaired_surrogate()),
        }
    }
    out
}

/// The transforms every locale has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transform {
    Lower(Casing),
    Upper(Casing),
    Compose,
    Decompose,
    Hiragana,
    Katakana,
    /// Katakana of half the width.
    Kana,
}

/// What a transform did: how much of the text it took, and what it gave.
#[derive(Debug, PartialEq, Eq)]
pub struct Transformed {
    pub taken: usize,
    pub text: Vec<u16>,
}

impl Transform {
    pub fn named(name: &str, casing: Casing) -> Option<Self> {
        Some(match name {
            "lower" => Self::Lower(casing),
            "upper" => Self::Upper(casing),
            "compose" => Self::Compose,
            "decompose" => Self::Decompose,
            "hiragana" => Self::Hiragana,
            "katakana" => Self::Katakana,
            "kana" => Self::Kana,
            _ => return None,
        })
    }

    /// As much of `text` as gives no more than `room`: whole characters,
    /// each with the marks that follow it.
    pub fn apply(self, text: &[u16], room: usize) -> Transformed {
        let mut done = Transformed { taken: 0, text: Vec::new() };
        while done.taken < text.len() {
            let cluster = &text[done.taken..][..cluster_len(&text[done.taken..])];
            let changed = self.of_cluster(cluster);
            if changed.len() > room - done.text.len() { break; }
            done.text.extend(changed);
            done.taken += cluster.len();
        }
        done
    }

    /// Half of a pair is no character, and stays. (It is a cluster alone.)
    fn of_cluster(self, cluster: &[u16]) -> Vec<u16> {
        let Ok(text) = String::from_utf16(cluster) else { return cluster.to_vec() };
        let changed: String = match self {
            Self::Lower(casing) => text.chars().map(|c| casing.lower(c)).collect(),
            Self::Upper(casing) => text.chars().map(|c| casing.upper(c)).collect(),
            Self::Compose => composed(&text),
            Self::Decompose => decomposed(&text),
            Self::Hiragana => katakana(&text).chars().map(to_hiragana).collect(),
            Self::Katakana => katakana(&text),
            Self::Kana => katakana(&text).chars().map(half_width).collect(),
        };
        changed.encode_utf16().collect()
    }
}

/// The half-width marks that voice the letter before them.
const HALF_VOICED: char = '\u{FF9E}';
const HALF_SEMI_VOICED: char = '\u{FF9F}';
/// The same marks as characters of their own, and as ones that combine.
const VOICED: char = '\u{309B}';
const SEMI_VOICED: char = '\u{309C}';
const COMBINING_VOICED: char = '\u{3099}';
const COMBINING_SEMI_VOICED: char = '\u{309A}';

/// How many units the first character has with what follows it and may
/// become one with it: marks, the later parts of a Hangul syllable, the
/// half-width voicing marks. At least one unit of a text that has any.
fn cluster_len(text: &[u16]) -> usize {
    let mut chars = char::decode_utf16(text.iter().copied());
    let Some(Ok(first)) = chars.next() else { return text.len().min(1) };
    let joins = |c: char| {
        matches!(c, '\u{1160}'..='\u{11FF}' | HALF_VOICED | HALF_SEMI_VOICED)
            || matches!(CodePointMapData::<Gc>::new().get(c), Gc::NonspacingMark | Gc::SpacingMark | Gc::EnclosingMark)
    };
    first.len_utf16() + chars.map_while(|c| c.ok().filter(|&c| joins(c))).map(char::len_utf16).sum::<usize>()
}

fn composed(text: &str) -> String { ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned() }
fn decomposed(text: &str) -> String { DecomposingNormalizerBorrowed::new_nfd().normalize(text).into_owned() }

/// How far katakana lies behind hiragana.
const KATAKANA_OFFSET: u32 = 0x60;

/// Hiragana and half-width katakana as katakana of the full width, a
/// letter and its voicing mark as one; other characters as they are.
fn katakana(text: &str) -> String {
    let is_half = |c: char| matches!(c, '\u{FF66}'..=HALF_SEMI_VOICED);
    let is_hiragana = |c: char| matches!(c, '\u{3041}'..='\u{3096}' | '\u{309D}'..='\u{309F}');
    if !text.chars().any(|c| is_half(c) || is_hiragana(c)) { return text.to_string(); }
    let is_kana = |c: char| matches!(c, '\u{3041}'..='\u{3096}' | '\u{309D}' | '\u{309E}' | '\u{30A1}'..='\u{30FA}' | '\u{30FD}' | '\u{30FE}' | '\u{FF66}'..='\u{FF9D}');
    let before = std::iter::once(None).chain(text.chars().map(Some));
    let full: String = text.chars().zip(before).map(|(c, before)| match c {
        // A mark joins the kana before it; anywhere else it stands alone.
        HALF_VOICED => if before.is_some_and(is_kana) { COMBINING_VOICED } else { VOICED },
        HALF_SEMI_VOICED => if before.is_some_and(is_kana) { COMBINING_SEMI_VOICED } else { SEMI_VOICED },
        c if is_half(c) => HALF_KATAKANA.iter().find(|(half, _)| *half == c).map_or(c, |(_, full)| *full),
        '\u{309F}' => c,
        c if is_hiragana(c) => char::from_u32(u32::from(c) + KATAKANA_OFFSET).unwrap_or(c),
        c => c,
    }).collect();
    composed(&full)
}

fn to_hiragana(c: char) -> char {
    match c {
        '\u{30A1}'..='\u{30F6}' | '\u{30FD}' | '\u{30FE}' => char::from_u32(u32::from(c) - KATAKANA_OFFSET).unwrap_or(c),
        _ => c,
    }
}

/// The half-width katakana and what each is in full width, by Unicode's
/// compatibility mappings.
static HALF_KATAKANA: LazyLock<Vec<(char, char)>> = LazyLock::new(|| {
    let nfkd = DecomposingNormalizerBorrowed::new_nfkd();
    ('\u{FF66}'..='\u{FF9D}').filter_map(|half| Some((half, nfkd.normalize(half.encode_utf8(&mut [0; 4])).chars().next()?))).collect()
});

/// A full-width katakana letter in half width, its voicing mark behind it;
/// a character without such a form as it is.
fn half_width(c: char) -> Half {
    static FORMS: LazyLock<HashMap<char, char>> = LazyLock::new(|| HALF_KATAKANA.iter().map(|&(half, full)| (full, half)).collect());
    let mark = |m: char| match m {
        COMBINING_VOICED | VOICED => Some(HALF_VOICED),
        COMBINING_SEMI_VOICED | SEMI_VOICED => Some(HALF_SEMI_VOICED),
        _ => None,
    };
    if let Some(m) = mark(c) { return Half(m, None); }
    if !matches!(c, '\u{30A1}'..='\u{30FA}' | PROLONGED) { return Half(c, None); }
    let parts = decomposed(c.encode_utf8(&mut [0; 4]));
    let mut parts = parts.chars();
    match (parts.next().and_then(|base| FORMS.get(&base)), parts.next()) {
        (Some(&base), after) => Half(base, after.and_then(mark)),
        (None, _) => Half(c, None),
    }
}

/// One character, and a mark after it.
struct Half(char, Option<char>);

impl Extend<Half> for String {
    fn extend<T: IntoIterator<Item = Half>>(&mut self, iter: T) {
        for Half(c, mark) in iter {
            self.push(c);
            if let Some(m) = mark { self.push(m); }
        }
    }
}
impl FromIterator<Half> for String {
    fn from_iter<T: IntoIterator<Item = Half>>(iter: T) -> Self {
        let mut s = Self::new();
        s.extend(iter);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_marks_on_a_letter_end_soon() {
        for name in ["compose", "decompose"] {
            let text: Vec<u16> = format!("a{}", "\u{301}\u{316}".repeat(100_000)).encode_utf16().collect();
            let start = std::time::Instant::now();
            let transform = Transform::named(name, Casing::Unicode).expect(name);
            assert_eq!(transform.apply(&text, usize::MAX).taken, text.len());
            assert!(start.elapsed().as_secs() < 5, "{name}: {:?}", start.elapsed());
        }
    }

    fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    fn run(name: &str, text: &str) -> String {
        let text = units(text);
        let done = Transform::named(name, Casing::Unicode).expect(name).apply(&text, usize::MAX);
        assert_eq!(done.taken, text.len());
        String::from_utf16(&done.text).expect("whole characters")
    }

    #[test]
    fn case_is_one_character_into_one() {
        assert_eq!(run("upper", "straße, ñandú, жук, os2"), "STRAßE, ÑANDÚ, ЖУК, OS2");
        assert_eq!(run("lower", "ΑΣ ÅRHUS 漢字 Ⅻ"), "ας århus 漢字 ⅻ".replace('ς', "σ"), "a character alone does not know that it ends a word");
        assert_eq!(run("upper", "𐐨"), "𐐀", "a pair");
        assert_eq!(Casing::Unicode.upper_unit(0xD801), 0xD801);
        assert_eq!(Casing::Unicode.upper_unit(0x131), u16::from(b'I'));
    }

    #[test]
    fn turkish_has_two_letters_i() {
        let tr = Casing::of_language("tr");
        assert_eq!(["ı", "i"].map(|s| tr.upper(s.chars().next().expect("one"))), ['I', 'İ']);
        assert_eq!(["I", "İ"].map(|s| tr.lower(s.chars().next().expect("one"))), ['ı', 'i']);
        assert_eq!(Casing::of_language("de"), Casing::Unicode);
        assert_eq!(Casing::Unicode.upper('i'), 'I');
        assert_eq!(Casing::Unicode.lower('İ'), 'i', "the simple mapping");
    }

    #[test]
    fn composed_and_decomposed() {
        assert_eq!(run("decompose", "é ガ 한"), "e\u{301} カ\u{3099} \u{1112}\u{1161}\u{11AB}");
        assert_eq!(run("compose", "e\u{301} カ\u{3099} \u{1112}\u{1161}\u{11AB} a\u{323}\u{302}"), "é ガ 한 ậ");
    }

    #[test]
    fn japanese_letters() {
        for (name, want) in [("katakana", "ガギパー ワァヴ゛漢a"), ("hiragana", "がぎぱー わぁゔ゛漢a"), ("kana", "ｶﾞｷﾞﾊﾟｰ ﾜｧｳﾞﾞ漢a")] {
            assert_eq!(run(name, "がｷﾞパー わぁヴ゛漢a"), want, "{name}");
        }
        assert_eq!(run("katakana", "ﾞあ"), "゛ア", "a mark alone");
        for name in ["katakana", "hiragana"] { assert_eq!(run(name, "aﾞ漢ﾟ"), "a゛漢゜", "{name}: only a kana takes a mark"); }
        assert_eq!(run("kana", "aﾞ漢ﾟ"), "aﾞ漢ﾟ");
        assert_eq!(run("katakana", "ヽﾞカﾞﾞ"), "ヾガ゛");
        assert_eq!(run("kana", "ゐ"), "ヰ", "no half-width form");
        assert_eq!(run("hiragana", "ヷ・。"), "ヷ・。", "no hiragana");
    }

    #[test]
    fn what_fits_is_done() {
        let kana = Transform::named("kana", Casing::Unicode).expect("kana");
        let text = units("ガギグ");
        assert_eq!(kana.apply(&text, 5), Transformed { taken: 2, text: units("ｶﾞｷﾞ") });
        assert_eq!(kana.apply(&text, 0), Transformed { taken: 0, text: vec![] });
        let broken = [0xDC00, 0x61, 0xD800];
        assert_eq!(Transform::Upper(Casing::Unicode).apply(&broken, 9).text, [0xDC00, 0x41, 0xD800]);
        assert_eq!(each_char(&broken, |c| c.to_ascii_uppercase()), [0xDC00, 0x41, 0xD800]);
        assert_eq!(Transform::named("Upper", Casing::Unicode), None);
    }
}
