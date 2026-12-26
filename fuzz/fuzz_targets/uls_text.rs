// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI's texts from a program (ADR-0234): the names of locales, lists of
//! attributes, names of transforms, and any UTF-16, whole or not, through
//! the transforms. The same text as a format of dates, a date by it, a format
//! of money and a number (ADR-0235).
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/settings/locale_names.rs"]
#[allow(dead_code)]
mod locale_names;
mod settings { pub(crate) use crate::locale_names; }
/// What the formats need of the code pages; the texts do not depend on it.
mod codepage {
    pub fn cp_encode_counted(s: &str, _cp: u32) -> (Vec<u8>, usize) { (s.bytes().collect(), 0) }
    pub fn cp_decode_strict(b: &[u8], _cp: u32) -> Option<String> { String::from_utf8(b.to_vec()).ok() }
}
#[path = "../../src/loader/locale_formats.rs"]
#[allow(dead_code)]
mod locale_formats;
mod loader {
    pub(crate) use crate::{codepage, locale_formats};
    pub mod locale { pub fn usual_codepage(_: &crate::locale_names::LocaleName) -> u32 { 850 } }
}
#[path = "../../src/uls/mod.rs"]
#[allow(dead_code)]
mod uls;

use uls::chars::Attribute;
use uls::dates::{Tm, strftime, strptime};
use uls::locale::Locale;
use uls::numbers::{strfmon, strtod, strtol};
use uls::sorting::Order;
use uls::transform::{Casing, Transform};

const TRANSFORMS: [&str; 8] = ["upper", "lower", "compose", "decompose", "hiragana", "katakana", "kana", "nonsense"];
const LOCALES: [&str; 5] = ["zh_TW", "ja_JP", "de_DE", "pl_PL", "UNIV"];

fuzz_target!(|data: &[u8]| {
    let Some((&[pick, room, a, b, c, d], rest)) = data.split_first_chunk::<6>() else { return };
    let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|u| u16::from_le_bytes(*u)).collect();
    let text = String::from_utf8_lossy(rest);

    if let Ok(locale) = Locale::named(&text) {
        // What a locale is called makes it again.
        assert_eq!(Locale::named(&locale.name(None)).as_ref(), Ok(&locale));
        assert!((1..=uls::items::LOCI_MAXITEM).all(|item| locale.item_text(item).is_some()));
        if let Some(token) = locale.token(None) { assert_eq!(Locale::of_token(token), Ok(locale)); }
    }
    let token = u32::from_le_bytes([a, b, c, d]);
    if let Ok(locale) = Locale::of_token(token) { assert_eq!(locale.token(None), Some(token)); }

    for attributes in [Attribute::named(&text), Attribute::of_names(&text), Some(Attribute::from_number(token))].into_iter().flatten() {
        for &u in &units { assert!(!(attributes.is_of(u) && attributes.is_nothing_of(u)) || attributes.number() == 0); }
    }

    // As a format, with any time and any room; and what it wrote, read back.
    let locale = Locale::named(LOCALES[usize::from(pick) % LOCALES.len()]).expect("a locale");
    let mut tm = Tm::from_bytes(&units.iter().cycle().take(units.len().max(1) * 18).flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>()).unwrap_or_default();
    if let Some(text) = strftime(&locale, &units, &tm, &text, usize::from(room) * 16) {
        assert!(text.len() <= usize::from(room) * 16);
        if let Some(taken) = strptime(&locale, &text, &units, &mut tm) {
            assert!(taken <= text.len());
            // What was read is a time.
            strftime(&locale, &units, &tm, "", usize::MAX);
        }
    }
    let half = units.len() / 2;
    if let Some(taken) = strptime(&locale, &units[..half], &units[half..], &mut tm) { assert!(taken <= half); }

    // As a number, and as a format of money.
    assert!(strtod(&units, ",").1 <= units.len() && strtod(&units, ".").1 <= units.len());
    let base = match pick % 36 { 0 => 0, n => u32::from(n) + 1 };
    let (number, taken) = strtol(&units, base);
    assert!(taken <= units.len() && (!number.signed(32).1 || number.signed(64).1));
    let mut amounts = rest.as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).chain([-1234.5; 4]);
    if let Some(text) = strfmon(&locale, &units, &mut || amounts.next(), usize::from(room) * 16) { assert!(text.len() <= usize::from(room) * 16); }

    // Two texts, and their keys, in the same order.
    let order = Order::of(&locale).expect("a collator");
    let (a, b) = units.split_at(half);
    assert_eq!(order.compare(a, b), order.key(a).cmp(&order.key(b)), "{a:x?} {b:x?}");

    let casing = Casing::of_language(if pick & 0x80 == 0 { "en" } else { "tr" });
    let Some(transform) = Transform::named(TRANSFORMS[usize::from(pick) % TRANSFORMS.len()], casing) else { return };
    let whole = transform.apply(&units, usize::MAX);
    assert_eq!(whole.taken, units.len());
    let part = transform.apply(&units, usize::from(room));
    assert!(part.text.len() <= usize::from(room) && part.taken <= units.len());
    // What fits is the beginning of the whole, and the rest goes on from there.
    let mut parts = part.text.clone();
    assert!(whole.text.starts_with(&part.text), "{units:x?}");
    parts.extend(transform.apply(&units[part.taken..], usize::MAX).text);
    assert_eq!(parts, whole.text, "{units:x?} cut at {}", part.taken);
});
