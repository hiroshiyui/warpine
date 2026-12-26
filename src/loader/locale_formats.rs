// SPDX-License-Identifier: GPL-3.0-or-later
//! The formats of `COUNTRYINFO`, by locale (ADR-0233): one table for every
//! host, instead of what the host's C library says.
//!
//! - The number separators, the place of the currency symbol, the decimals of
//!   an amount, and the order and separators of short dates and times are
//!   CLDR 49.1's (`cldr-numbers-full`, `currencyData.json`,
//!   `cldr-dates-full`; Unicode-3.0): <https://github.com/unicode-org/cldr-json>.
//!   Where it departs from them, a comment says so.
//! - The list separator is Warpine's own. All is **unverified** against
//!   COUNTRY.SYS.

use super::codepage::cp_encode_counted;
use crate::settings::locale_names::LocaleName;

/// `fsDateFmt`.
const MONTH_FIRST: u32 = 0;
const DAY_FIRST: u32 = 1;
const YEAR_FIRST: u32 = 2;
/// `fsTimeFmt`.
const HOURS_12: u8 = 0;
const HOURS_24: u8 = 1;
/// `fsCurrencyFmt`: the symbol before or after the amount, a space between
/// or none.
const BEFORE: u8 = 0;
const BEFORE_SPACED: u8 = 2;
const AFTER_SPACED: u8 = 3;
/// The most bytes of `szCurrency`, without its NUL.
const MAX_CURRENCY: usize = 4;

/// Dates and times (`LC_TIME`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeFormat {
    /// 0 month, 1 day, 2 year first.
    pub date_fmt: u32,
    /// 0 for a clock of 12 hours, 1 for one of 24.
    pub time_fmt: u8,
    pub date_sep: u8,
    pub time_sep: u8,
}

/// Amounts of money (`LC_MONETARY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoneyFormat {
    /// How the currency is written, the best first, its ISO 4217 code last.
    pub symbols: &'static [&'static str],
    pub currency_fmt: u8,
    pub decimal_places: u8,
}

/// Numbers (`LC_NUMERIC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberFormat {
    pub thousands_sep: u8,
    pub decimal_sep: u8,
    /// Between the entries of a list, so never the decimal separator.
    pub data_sep: u8,
}

impl TimeFormat {
    pub fn of(name: &LocaleName) -> Self {
        let name = name.full();
        let (lang, territory) = (name.language(), name.territory());
        let date_fmt = match (lang, territory) {
            ("en", "US") => MONTH_FIRST,
            ("zh", "HK" | "MO" | "SG") => DAY_FIRST,
            ("ja" | "ko" | "zh" | "hu", _) | ("en" | "fr", "CA") | ("sv" | "en", "SE") => YEAR_FIRST,
            // What people choose it for, though CLDR says otherwise.
            ("en", "DK") => YEAR_FIRST,
            _ => DAY_FIRST,
        };
        let date_sep = match (lang, territory) {
            // CLDR has '/' for the United States; DOS and OS/2 write '-'.
            ("en", "US" | "CA" | "DK" | "SE") | ("fr", "CA") | ("es", "CL") | ("nl", "NL") | ("sv", "SE") => b'-',
            ("fr" | "it", "CH") => b'.',
            ("ja" | "ko" | "zh" | "el" | "en" | "es" | "fr" | "it" | "nl" | "pt", _) => b'/',
            ("de" | "ru" | "uk" | "be" | "bg" | "mk" | "kk" | "pl" | "cs" | "sk" | "hu" | "sl" | "hr" | "sr" | "bs" | "ro" | "tr" | "da" | "no" | "nb" | "nn"
                | "sv" | "fi" | "is", _) => b'.',
            _ => b'-',
        };
        // Korean and Chinese write the half of the day first, which
        // COUNTRYINFO cannot say: 24 hours there.
        let halves = matches!((lang, territory), ("en", "US" | "AU" | "CA" | "IN" | "NZ" | "SG") | ("el", _) | ("es", "CO" | "MX" | "PE" | "VE" | "US"));
        Self {
            date_fmt, date_sep,
            time_fmt: if halves { HOURS_12 } else { HOURS_24 },
            time_sep: if lang == "fi" || matches!((lang, territory), ("da" | "en", "DK") | ("sv", "FI")) { b'.' } else { b':' },
        }
    }
}

impl MoneyFormat {
    pub fn of(name: &LocaleName) -> Self {
        let name = name.in_its_territory();
        let (lang, territory) = (name.language(), name.territory());
        // A symbol's wide form is the one East Asian code pages have.
        let symbols: &[&str] = match territory {
            "GB" => &["£", "￡", "GBP"],
            "JP" => &["¥", "￥", "JPY"],
            "CN" => &["¥", "￥", "CNY"],
            "KR" => &["₩", "￦", "KRW"],
            "TW" => &["NT$"],
            "HK" => &["HK$"],
            "MO" => &["MOP"],
            "BR" => &["R$"],
            "PE" => &["S/"],
            "DK" | "NO" | "SE" | "IS" => &["kr"],
            "PL" => &["zł", "PLN"],
            "CZ" => &["Kč", "CZK"],
            "HU" => &["Ft"],
            "RU" => &["₽", "RUB"],
            "KZ" => &["₸", "KZT"],
            "UA" => &["₴", "UAH"],
            "BY" => &["BYN"],
            "TR" => &["₺", "TL"],
            "IN" => &["₹", "INR"],
            "CH" => &["CHF"],
            "RO" => &["RON"],
            "RS" => &["RSD"],
            "BA" => &["KM"],
            "MK" => &["MKD"],
            "VE" => &["VES"],
            "GR" | "NL" | "BE" | "FR" | "ES" | "HR" | "SI" | "IT" | "SK" | "AT" | "IE" | "DE" | "PT" | "FI" | "BG" => &["€", "EUR"],
            _ => &["$"],
        };
        let currency_fmt = match (lang, territory) {
            ("de", "AT" | "CH") | ("it", "CH") | ("es", "AR" | "CO" | "PE") | ("nl", _) | ("pt", "BR") => BEFORE_SPACED,
            ("en" | "ja" | "ko" | "zh" | "tr", _) | ("es", "MX" | "CL" | "VE") => BEFORE,
            _ if decimal_comma(lang, territory) || (lang, territory) == ("fr", "CH") => AFTER_SPACED,
            _ => BEFORE,
        };
        let decimal_places = if matches!(territory, "JP" | "KR" | "HU" | "CL" | "CO" | "IS") { 0 } else { 2 };
        Self { symbols, currency_fmt, decimal_places }
    }

    /// `szCurrency` in code page `cp`, NUL-terminated: the first way to
    /// write it that the code page has whole.
    pub fn currency(&self, cp: u32) -> [u8; MAX_CURRENCY + 1] {
        let mut field = [0u8; MAX_CURRENCY + 1];
        let fits = self.symbols.iter().map(|s| cp_encode_counted(s, cp)).find(|(b, missing)| *missing == 0 && b.len() <= MAX_CURRENCY);
        if let Some((bytes, _)) = fits { field[..bytes.len()].copy_from_slice(&bytes); }
        field
    }
}

impl NumberFormat {
    pub fn of(name: &LocaleName) -> Self {
        let name = name.in_its_territory();
        let (lang, territory) = (name.language(), name.territory());
        let comma = decimal_comma(lang, territory);
        let thousands_sep = match (lang, territory) {
            (_, "CH") => b'\'',
            _ if !comma => b',',
            // CLDR has a no-break space there, which few code pages have.
            ("de", "AT") | ("pt", "PT") | ("fr" | "ru" | "uk" | "be" | "bg" | "kk" | "pl" | "cs" | "sk" | "hu" | "nb" | "nn" | "no" | "sv" | "fi" | "sq", _) => b' ',
            _ => b'.',
        };
        Self { thousands_sep, decimal_sep: if comma { b',' } else { b'.' }, data_sep: if comma { b';' } else { b',' } }
    }
}

/// Whether `1,5` is one and a half there.
fn decimal_comma(lang: &str, territory: &str) -> bool {
    match lang {
        "de" | "it" => territory != "CH",
        "es" => !matches!(territory, "MX" | "PE"),
        "be" | "bg" | "bs" | "cs" | "da" | "el" | "fi" | "fr" | "hr" | "hu" | "is" | "kk" | "mk" | "nb" | "nl" | "nn" | "no" | "pl" | "pt" | "ro" | "ru"
            | "sk" | "sl" | "sq" | "sr" | "sv" | "tr" | "uk" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> LocaleName { LocaleName::parse(text).expect(text) }

    #[test]
    fn dates_and_clocks() {
        let of = |t: &str| { let f = TimeFormat::of(&name(t)); (f.date_fmt, f.date_sep, f.time_fmt, f.time_sep) };
        assert_eq!(of("en_US"), (0, b'-', 0, b':'));
        assert_eq!(of("C"), of("en_US"), "no locale is OS/2's default");
        assert_eq!(of("ja_JP"), (2, b'/', 1, b':'));
        assert_eq!(of("de"), (1, b'.', 1, b':'));
        assert_eq!(of("fi_FI"), (1, b'.', 1, b'.'));
        for (t, want) in [("en_GB", (1, b'/', 1, b':')), ("fr_FR", (1, b'/', 1, b':')), ("sv_SE", (2, b'-', 1, b':')), ("sv_FI", (1, b'.', 1, b'.')),
                          ("en_CA", (2, b'-', 0, b':')), ("zh_HK", (1, b'/', 1, b':')), ("nl_NL", (1, b'-', 1, b':')), ("nl_BE", (1, b'/', 1, b':')),
                          ("de_LU", (1, b'.', 1, b':')), ("en_DK", (2, b'-', 1, b'.'))] {
            assert_eq!(of(t), want, "{t}");
        }
    }

    #[test]
    fn numbers_are_separated_as_cldr_says() {
        let of = |t: &str| { let f = NumberFormat::of(&name(t)); [f.thousands_sep, f.decimal_sep, f.data_sep] };
        for (t, want) in [("en_US", b",.,"), ("ja_JP", b",.,"), ("zh_TW", b",.,"), ("de_DE", b".,;"), ("de_AT", b" ,;"), ("de_CH", b"'.,"),
                          ("fr_CH", b"',;"), ("fr_FR", b" ,;"), ("it_IT", b".,;"), ("es_ES", b".,;"), ("es_MX", b",.,"), ("pt_BR", b".,;"),
                          ("pt_PT", b" ,;"), ("pl_PL", b" ,;"), ("nl_BE", b".,;"), ("de_LU", b".,;"), ("es_US", b",.,"), ("en_DK", b".,;"), ("eo", b",.,")] {
            assert_eq!(&of(t), want, "{t}");
        }
    }

    #[test]
    fn money_has_its_place_and_decimals() {
        let of = |t: &str| { let f = MoneyFormat::of(&name(t)); (f.symbols[0], f.currency_fmt, f.decimal_places) };
        assert_eq!(of("ja_JP"), ("¥", 0, 0));
        assert_eq!(of("zh_TW"), ("NT$", 0, 2));
        assert_eq!(of("de_DE"), ("€", 3, 2));
        assert_eq!(of("de_AT"), ("€", 2, 2));
        assert_eq!(of("nl_NL"), ("€", 2, 2));
        assert_eq!(of("hu_HU"), ("Ft", 3, 0));
        assert_eq!(of("fr_CH"), ("CHF", 3, 2));
        assert_eq!(of("en_IE"), ("€", 0, 2));
        assert_eq!(of("fr_LU"), of("fr_FR"), "no territory of Warpine's: its language's");
        assert_eq!(of("es_US"), ("$", 0, 2));
        assert_eq!(of("en_DK"), of("da_DK"));
    }

    /// The yen sign was code page 437's byte whatever the code page: 9D
    /// begins a character of two bytes in 932 and 950.
    #[test]
    fn a_currency_is_written_in_the_code_page_asked_for() {
        let yen = MoneyFormat::of(&name("ja_JP"));
        assert_eq!(yen.currency(437), [0x9D, 0, 0, 0, 0]);
        assert_eq!(yen.currency(1252), [0xA5, 0, 0, 0, 0]);
        assert_eq!(yen.currency(932), [0x81, 0x8F, 0, 0, 0]);
        assert_eq!(yen.currency(950), [0xA2, 0x44, 0, 0, 0]);
        assert_eq!(yen.currency(1208), [0xC2, 0xA5, 0, 0, 0]);
        assert_eq!(&yen.currency(866), b"JPY\0\0", "a code page without the sign");
        let euro = MoneyFormat::of(&name("de_DE"));
        assert_eq!((&euro.currency(850), euro.currency(1252)[0]), (b"EUR\0\0", 0x80));
        assert_eq!(&MoneyFormat::of(&name("pl_PL")).currency(437), b"PLN\0\0");
        // Every territory's fits somehow in every code page.
        for cp in crate::settings::table::CODEPAGES {
            for t in ["en_GB", "ja_JP", "zh_CN", "ko_KR", "zh_TW", "cs_CZ", "ru_RU", "kk_KZ", "uk_UA", "tr_TR", "en_IN", "en_US"] {
                assert_ne!(MoneyFormat::of(&name(t)).currency(*cp)[0], 0, "{t} in {cp}");
            }
        }
    }
}
