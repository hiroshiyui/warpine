// SPDX-License-Identifier: GPL-3.0-or-later
//! Texts in a language's order (ADR-0235): `UniStrcoll` and `UniStrxfrm`,
//! by ICU4X's collator with CLDR's rules.

use std::borrow::Cow;
use std::cmp::Ordering;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::Locale as Tag;
use icu_properties::CodePointMapData;
use icu_properties::props::CanonicalCombiningClass;

use super::locale::Locale;
use crate::settings::locale_names::Aspect;

/// As many marks after one another as Unicode's Stream-Safe Text Format
/// allows (UAX #15, 13): more than any writing has.
const MAX_MARKS: usize = 30;
/// COMBINING GRAPHEME JOINER, which has no weight and ends a run of marks.
const JOINER: u16 = 0x034F;

/// Does `c` go with the character before it? The three vowel signs of
/// Tibetan stand for two such marks each.
fn is_mark(c: char) -> bool {
    !c.is_ascii() && (matches!(c, '\u{F73}' | '\u{F75}' | '\u{F81}') || CodePointMapData::<CanonicalCombiningClass>::new().get(c) != CanonicalCombiningClass::NotReordered)
}

/// `text` with its runs of marks cut into ones of [`MAX_MARKS`]: the
/// collator's time grows with the square of a run, whose length a program
/// chooses.
fn stream_safe(text: &[u16]) -> Cow<'_, [u16]> {
    if text.len() <= MAX_MARKS { return Cow::Borrowed(text); }
    let (mut safe, mut copied, mut at, mut run) = (Vec::new(), 0, 0, 0);
    for c in char::decode_utf16(text.iter().copied()) {
        run = if c.as_ref().is_ok_and(|c| is_mark(*c)) { run + 1 } else { 0 };
        if run > MAX_MARKS {
            safe.extend_from_slice(&text[copied..at]);
            safe.push(JOINER);
            (copied, run) = (at, 1);
        }
        at += c.map_or(1, char::len_utf16);
    }
    if copied == 0 { return Cow::Borrowed(text); }
    safe.extend_from_slice(&text[copied..]);
    Cow::Owned(safe)
}

/// The order of a locale's language, Unicode's own for one without a
/// language or without rules.
pub struct Order(CollatorBorrowed<'static>);

impl Order {
    /// `None` if the collator cannot be made, which its built-in data rules
    /// out.
    pub fn of(locale: &Locale) -> Option<Self> {
        let name = locale.of(Aspect::Sorting);
        let tag = if name.language().is_empty() { Tag::UNKNOWN } else { name.to_string().replace('_', "-").parse().unwrap_or(Tag::UNKNOWN) };
        Collator::try_new(tag.into(), CollatorOptions::default()).ok().map(Self)
    }

    pub fn compare(&self, a: &[u16], b: &[u16]) -> Ordering { self.0.compare_utf16(&stream_safe(a), &stream_safe(b)) }

    /// A text whose units stand to another's as [`compare`](Self::compare)
    /// has the two themselves: the sort key, two of its bytes to a unit, the
    /// first in the upper half. No byte of a key is 0, so no unit is, and
    /// an odd last byte comes before every pair that begins with it.
    pub fn key(&self, text: &[u16]) -> Vec<u16> {
        let mut key = Vec::new();
        let Ok(()) = self.0.write_sort_key_utf16_to(&stream_safe(text), &mut key);
        key.chunks(2).map(|pair| u16::from_be_bytes([pair[0], pair.get(1).copied().unwrap_or(0)])).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

    /// `words`, put in the order of `locale`, whichever way it is asked.
    fn sorted(locale: &str, words: &str) -> String {
        let order = Order::of(&Locale::named(locale).expect(locale)).expect("a collator");
        let mut by_key: Vec<&str> = words.split(' ').rev().collect();
        let mut by_comparing = by_key.clone();
        by_key.sort_by_key(|w| order.key(&units(w)));
        by_comparing.sort_by(|a, b| order.compare(&units(a), &units(b)));
        assert_eq!(by_key, by_comparing, "{locale}");
        by_key.join(" ")
    }

    #[test]
    fn languages_have_their_orders() {
        for (locale, want) in [
            ("UNIV", "a A ä Ä b B z Z"), ("de_DE", "Ader Äpfel Arm Straße Zug"), ("sv_SE", "Arm Zug åka Äpfel ö"),
            // By strokes: 1, 2, 4, 8, 10; by the sounds bei, da, wen, yi.
            ("zh_TW", "一 大 日 北 林 高"), ("zh_CN", "北 大 文 一"),
            // Kana of either kind by their sounds, then kanji.
            ("ja_JP", "あ イ う か が キ 亜 漢"), ("cs_CZ", "cihla hora chata"), ("nb_NO", "z æ ø å"), ("es_ES", "nube ñu oro"),
        ] { assert_eq!(sorted(locale, want), want, "{locale}"); }
        assert_eq!(sorted("en_JP", "zebra éclair eclair apple"), "apple eclair éclair zebra");
    }

    /// The collator takes a run of marks apart one by one, moving the rest
    /// each time.
    #[test]
    fn many_marks_on_a_letter_end_soon() {
        let order = Order::of(&Locale::default()).expect("a collator");
        for mark in ['\u{301}', '\u{F73}', '\u{1D165}'] {
            let text = units(&format!("a{}", mark.to_string().repeat(100_000)));
            let start = std::time::Instant::now();
            assert_eq!(order.compare(&text, &text), Ordering::Equal);
            assert!(order.key(&text) >= order.key(&units("a")), "some have no weight");
            assert!(start.elapsed().as_secs() < 5, "{mark:?}: {:?}", start.elapsed());
        }
    }

    #[test]
    fn runs_of_marks_are_cut() {
        let marks = |n: usize| [units("a"), vec![0x301; n]].concat();
        assert_eq!(stream_safe(&marks(MAX_MARKS)), marks(MAX_MARKS));
        assert_eq!(stream_safe(&[marks(MAX_MARKS), marks(MAX_MARKS)].concat()).len(), 62, "two letters, two runs");
        assert_eq!(stream_safe(&marks(61)).iter().enumerate().filter(|(_, u)| **u == JOINER).map(|(i, _)| i).collect::<Vec<_>>(), [31, 62]);
        assert_eq!(stream_safe(&[0xDC00; 40]), vec![0xDC00; 40], "halves of pairs are none");
    }

    #[test]
    fn keys_have_no_end_inside() {
        let order = Order::of(&Locale::named("ja_JP").expect("Japan")).expect("a collator");
        for u in 1..=u16::MAX { assert!(!order.key(&[u]).contains(&0), "{u:x}"); }
        assert_eq!(order.key(&units("é")), order.key(&units("e\u{301}")), "one character in two forms");
    }
}
