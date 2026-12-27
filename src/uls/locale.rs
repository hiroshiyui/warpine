// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI's locales (ADR-0234 decisions 2 to 4): a locale for each of
//! POSIX's six categories, their names and tokens, and what each item of
//! `ulsitem.h` is there. The texts are CLDR's (`texts.rs`), the separators,
//! currencies and orders those of `COUNTRYINFO` (`locale_formats.rs`).
//!
//! What IBM's reference gives only as a name is Warpine's own reading
//! (**unverified**); numbers that are Windows' in OS/2's list, too (the
//! place of a sign, of a currency, paper, week), have Windows' meaning.

#![allow(non_upper_case_globals)] // the items' names in patterns

use super::items::*;
use super::texts::{TERRITORIES, TEXTS};
use crate::loader::locale::usual_codepage;
use crate::loader::locale_formats::{MoneyFormat, NumberFormat, TimeFormat};
use crate::settings::locale_names::{self, ALSO_SPOKEN, Aspect, LANGUAGES, LocaleName, Region, Said};

/// What Unicode's data says about a territory.
pub struct Territory {
    pub alpha3: &'static str,
    /// ISO 4217's code.
    pub currency: &'static str,
    /// From 0 for Monday.
    pub first_day: u8,
    /// The days of January a year's first week has at least.
    pub days_of_first_week: u8,
    pub is_metric: bool,
    /// Whether it writes on A4, not on US Letter.
    pub has_a4: bool,
}

/// What a language calls the languages and territories Warpine knows, by
/// `locale_names`' lists.
pub struct Names {
    pub languages: [&'static str; LANGUAGES.len()],
    pub territories: [&'static str; locale_names::TERRITORIES.len()],
}

/// A language's texts, or a territory's own form of them.
pub struct Texts {
    pub language: &'static str,
    /// Empty for the language's.
    pub territory: &'static str,
    pub months: [&'static str; 12],
    pub short_months: [&'static str; 12],
    /// The months as a date has them, "of January" in some languages.
    pub months_in_date: [&'static str; 12],
    pub short_months_in_date: [&'static str; 12],
    /// From Monday.
    pub days: [&'static str; 7],
    pub short_days: [&'static str; 7],
    pub halves: [&'static str; 2],
    /// As `yes:y`: the word, then other answers.
    pub yes_no: [&'static str; 2],
    /// The full, long and medium date in CLDR's letters, which are Java's.
    pub dates: [&'static str; 3],
    pub percent: &'static str,
    pub names: &'static Names,
}

/// The locale without a language or a region, as POSIX has the C locale.
const UNIV: &str = "UNIV";
const UNIV_MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const UNIV_SHORT_MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
static UNIV_TEXTS: Texts = Texts {
    language: "", territory: "",
    months: UNIV_MONTHS, short_months: UNIV_SHORT_MONTHS, months_in_date: UNIV_MONTHS, short_months_in_date: UNIV_SHORT_MONTHS,
    days: ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    short_days: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    halves: ["AM", "PM"],
    yes_no: ["yes:y", "no:n"],
    dates: ["EEE MMM d y", "MM/dd/yy", "MM/dd/yy"],
    percent: "#,##0%",
    names: &Names { languages: [""; LANGUAGES.len()], territories: [""; locale_names::TERRITORIES.len()] },
};

/// The categories in the order of their numbers: `LC_COLLATE` 0,
/// `LC_CTYPE`, `LC_NUMERIC`, `LC_MONETARY`, `LC_TIME`, `LC_MESSAGES` 5.
pub const CATEGORIES: [Aspect; 6] = [Aspect::Sorting, Aspect::Characters, Aspect::Numbers, Aspect::Money, Aspect::Time, Aspect::Messages];

/// Why there is no locale of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoLocale {
    /// It is no locale's name.
    Malformed,
    /// Warpine has no texts or no formats for it.
    Unknown,
}

/// The locale `text` names, with its territory; the empty name is UNIV's.
fn by_name(text: &str) -> Result<LocaleName, NoLocale> {
    if text.eq_ignore_ascii_case(UNIV) { return Ok(LocaleName::default()); }
    let name = LocaleName::parse(text).ok_or(NoLocale::Malformed)?;
    if name.language().is_empty() { return Ok(name); }
    let name = name.full();
    if LANGUAGES.contains(&name.language()) && name.is_known() { Ok(name) } else { Err(NoLocale::Unknown) }
}

/// The locale nearest to `name` that Warpine has texts and formats for.
fn nearest(name: &LocaleName) -> LocaleName {
    if name.language().is_empty() { return name.clone(); }
    let name = name.in_table();
    if LANGUAGES.contains(&name.language()) { return name; }
    by_name(&format!("en_{}", name.territory())).unwrap_or_else(|_| LocaleName::default().full())
}

fn shown(name: &LocaleName) -> String { if name.language().is_empty() { UNIV.into() } else { name.to_string() } }

pub(super) fn texts(name: &LocaleName) -> &'static Texts {
    let of = |territory: &str| TEXTS.iter().find(|t| t.language == name.language() && t.territory == territory);
    of(name.territory()).or_else(|| of("")).unwrap_or(&UNIV_TEXTS)
}

/// Whether the territory `code` writes on A4, not on US Letter: a territory
/// Warpine does not know does, as most do.
pub fn writes_on_a4(code: &str) -> bool { place_of_territory(code).is_none_or(|i| TERRITORIES[i].has_a4) }

fn territory(name: &LocaleName) -> Option<&'static Territory> { place_of_territory(name.territory()).map(|i| &TERRITORIES[i]) }

fn place_of_territory(code: &str) -> Option<usize> { locale_names::TERRITORIES.iter().position(|(_, t, _)| t.eq_ignore_ascii_case(code)) }
fn place_of_language(code: &str) -> Option<usize> { LANGUAGES.iter().position(|l| l.eq_ignore_ascii_case(code)) }

/// The texts of the language `isolang` names, for a reader whose own locale
/// is `own`: IBM's calls pass two letters, which do not tell the traditional
/// from the simplified characters of `zh`, so the reader's do. A whole name
/// (`zh_TW`) is taken, too.
fn texts_in(isolang: &str, own: &LocaleName) -> Option<&'static Texts> {
    let name = LocaleName::parse(isolang)?;
    LANGUAGES.contains(&name.language()).then(|| texts(if name.territory().is_empty() && name.language() == own.language() { own } else { &name }))
}

/// What the language `code` is called in `isolang`.
pub fn language_name(code: &str, isolang: &str, own: &LocaleName) -> Option<&'static str> {
    Some(texts_in(isolang, own)?.names.languages[place_of_language(code)?])
}

/// What the country `code` (two letters) is called in `isolang`.
pub fn country_name(code: &str, isolang: &str, own: &LocaleName) -> Option<&'static str> {
    Some(texts_in(isolang, own)?.names.territories[place_of_territory(code)?])
}

/// The name of the locale OS/2's country code `country` stands for.
pub fn of_country(country: u32) -> Option<String> {
    Region::of_country(country)?.locale("").map(|n| n.to_string())
}

/// The names of the locales there are: each territory's own, and the other
/// languages with formats there. Any other mix of a language and a
/// territory is a locale, too, and not listed.
pub fn list() -> Vec<String> {
    let mut names = vec![UNIV.to_string()];
    names.extend(locale_names::TERRITORIES.iter().map(|(_, t, l)| (*l, *t)).chain(ALSO_SPOKEN.iter().copied()).map(|(l, t)| format!("{l}_{t}")));
    names[1..].sort();
    names
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item { Text(String), Number(i32) }

/// How numbers and money are written, `UniLconv`'s members.
#[derive(Debug, PartialEq, Eq)]
pub struct Conventions {
    pub decimal_point: String,
    pub thousands_sep: String,
    pub grouping: Vec<i16>,
    pub int_curr_symbol: String,
    pub currency_symbol: String,
    pub mon_decimal_point: String,
    pub mon_thousands_sep: String,
    pub mon_grouping: Vec<i16>,
    pub positive_sign: String,
    pub negative_sign: String,
    /// From `int_frac_digits` to `os2_mondecpt`.
    pub numbers: [i16; 9],
    /// Debit, credit, left and right parenthesis.
    pub signs: [&'static str; 4],
}

/// `grouping`'s end: no more groups. Also a number UNIV does not have, as
/// C's `CHAR_MAX`.
pub(super) const NONE: i16 = -1;
/// `grouping`'s end: the last group again and again.
pub(super) const AGAIN: i16 = 0;
/// `p_sign_posn`, `n_sign_posn`: the sign before the amount and the symbol.
const SIGN_FIRST: i16 = 1;

/// LIBUNI's locale object: a locale for each category.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locale {
    /// By [`Aspect`], an empty name being UNIV.
    names: [LocaleName; 6],
}

impl Locale {
    /// The locale of a name, or of the six names [`Self::name`] gives where
    /// the categories differ.
    pub fn named(text: &str) -> Result<Self, NoLocale> {
        let names = text.split(' ').map(by_name).collect::<Result<Vec<_>, _>>()?;
        match names.as_slice() {
            [one] => Ok(Self { names: std::array::from_fn(|_| one.clone()) }),
            [_, _, _, _, _, _] => {
                let mut locale = Self::default();
                for (aspect, name) in CATEGORIES.into_iter().zip(names) { locale.names[aspect as usize] = name; }
                Ok(locale)
            }
            _ => Err(NoLocale::Malformed),
        }
    }

    /// The locale the variables of a program's environment say, and
    /// `session` where they say nothing.
    pub fn of_environment(var: &dyn Fn(&str) -> Option<String>, session: impl Fn(Aspect) -> LocaleName) -> Self {
        let said = Said::by_variables(var);
        Self { names: Aspect::ALL.map(|a| nearest(&said.name(a, "").unwrap_or_else(|| session(a)))) }
    }

    pub fn of(&self, aspect: Aspect) -> &LocaleName { &self.names[aspect as usize] }

    /// The name of a category's locale, or with `None` of all: one where
    /// they agree, else the six, which [`Self::named`] reads.
    pub fn name(&self, category: Option<Aspect>) -> String {
        match category {
            Some(aspect) => shown(self.of(aspect)),
            None if self.names.iter().all(|n| *n == self.names[0]) => shown(&self.names[0]),
            None => CATEGORIES.map(|a| shown(self.of(a))).join(" "),
        }
    }

    /// The token of a category's locale: the letters of its language and its
    /// territory, 0 for UNIV. `None` for all where they differ.
    pub fn token(&self, category: Option<Aspect>) -> Option<u32> {
        if category.is_none() && self.names.iter().any(|n| *n != self.names[0]) { return None; }
        let name = category.map_or(&self.names[0], |a| self.of(a));
        if name.language().is_empty() { return Some(0); }
        let letters: Vec<u8> = name.language().bytes().chain(name.territory().bytes()).collect();
        letters.try_into().ok().map(u32::from_le_bytes)
    }

    /// The locale of a token.
    pub fn of_token(token: u32) -> Result<Self, NoLocale> {
        if token == 0 { return Ok(Self::default()); }
        let [a, b, c, d] = token.to_le_bytes();
        if ![a, b].iter().all(u8::is_ascii_lowercase) || ![c, d].iter().all(u8::is_ascii_uppercase) { return Err(NoLocale::Malformed); }
        Self::named(&[a, b, b'_', c, d].map(char::from).iter().collect::<String>())
    }

    pub fn conventions(&self) -> Conventions {
        let (numbers, money) = (self.of(Aspect::Numbers), self.of(Aspect::Money));
        let separators = |name: &LocaleName| {
            if name.language().is_empty() { return (String::new(), String::new(), vec![NONE]); }
            let format = NumberFormat::of(name);
            // Lakhs and crores.
            let grouping = if name.territory() == "IN" { vec![3, 2, AGAIN] } else { vec![3, AGAIN] };
            (char::from(format.decimal_sep).to_string(), char::from(format.thousands_sep).to_string(), grouping)
        };
        let ((mut decimal_point, thousands_sep, grouping), (mon_decimal_point, mon_thousands_sep, mon_grouping)) = (separators(numbers), separators(money));
        if decimal_point.is_empty() { decimal_point = ".".into(); }
        let mut all = Conventions {
            decimal_point, thousands_sep, grouping, mon_decimal_point, mon_thousands_sep, mon_grouping,
            int_curr_symbol: String::new(), currency_symbol: String::new(), positive_sign: String::new(), negative_sign: String::new(),
            numbers: [NONE; 9], signs: [""; 4],
        };
        if let Some(there) = territory(money) {
            let format = MoneyFormat::of(money);
            let digits = i16::from(format.decimal_places);
            // 0 and 2 have the symbol first, 2 and 3 a space between.
            let (first, spaced) = (i16::from(format.currency_fmt.is_multiple_of(2)), i16::from(format.currency_fmt >= 2));
            all.int_curr_symbol = format!("{} ", there.currency);
            all.currency_symbol = format.symbols[0].into();
            all.negative_sign = "-".into();
            all.numbers = [digits, digits, first, spaced, first, spaced, SIGN_FIRST, SIGN_FIRST, i16::from(format.currency_fmt)];
            all.signs = ["DB", "CR", "(", ")"];
        }
        all
    }

    /// Item `item`, `None` for a number that is none. One Warpine has
    /// nothing for is empty, or 0.
    pub fn item(&self, item: u32) -> Option<Item> {
        let messages = self.of(Aspect::Messages);
        // Where the user lives: ADR-0233 has the region with the money.
        let region = self.of(Aspect::Money);
        let there = territory(region);
        let number = |n: i32| Some(Item::Number(n));
        let text = |t: &str| Some(Item::Text(t.into()));
        // A name from a table by a place in it, or nothing.
        let name = |names: &[&str], at: Option<usize>| text(at.map_or("", |i| names[i]));
        match item {
            LOCI_sDateTime..=LOCI_sMonthName12 | LOCI_sTimeMark | LOCI_sDate | LOCI_sTime | LOCI_iTime | LOCI_iDate | LOCI_iLDate..=LOCI_iFirstWeekOfYear
                | LOCI_iTLzero | LOCI_iTimePrefix | LOCI_sLongDate | LOCI_wTimeFormat..=LOCI_wLongDate | LOCI_jFullTimeFormat..=LOCI_jDateTimePattern => Some(self.time_item(item)),
            LOCI_sDecimal | LOCI_sThousand | LOCI_sCurrency | LOCI_sMonDecimalSep..=LOCI_sMonGrouping | LOCI_iCurrency..=LOCI_iCurrDigits | LOCI_iNegCurr
                | LOCI_sIntlSymbol | LOCI_sPositiveSign..=LOCI_sRightNegative | LOCI_sDebit | LOCI_sCredit => Some(self.money_item(item)),
            LOCI_sYesString | LOCI_sNoString | LOCI_sYesExpr | LOCI_sNoExpr => {
                let answers = texts(messages).yes_no[usize::from(matches!(item, LOCI_sNoString | LOCI_sNoExpr))];
                if matches!(item, LOCI_sYesString | LOCI_sNoString) { text(answers.split(':').next().unwrap_or("")) } else { Some(Item::Text(answer_expression(answers))) }
            }
            LOCI_sList => text(if self.of(Aspect::Numbers).language().is_empty() { "," } else { if NumberFormat::of(self.of(Aspect::Numbers)).data_sep == b';' { ";" } else { "," } }),
            LOCI_iDigits => number(2),
            LOCI_iLzero => number(1),
            // Windows': -1.1.
            LOCI_iNegNumber => number(1),
            LOCI_sNativeDigits => text("0123456789"),
            LOCI_iMaxItem => number(LOCI_MAXITEM as i32),
            LOCI_xLocaleToken => Some(Item::Number(self.token(Some(Aspect::Messages)).unwrap_or(0) as i32)),
            // Windows': 0 metric, 1 the United States'; DMPAPER_LETTER 1, DMPAPER_A4 9.
            LOCI_iMeasure => number(there.is_some_and(|t| !t.is_metric).into()),
            LOCI_iPaper => number(if there.is_some_and(|t| !t.has_a4) { 1 } else { 9 }),

            LOCI_sName => Some(Item::Text(self.name(Some(Aspect::Messages)))),
            LOCI_sLanguageID => text(messages.language()),
            LOCI_sCountryID => text(region.territory()),
            LOCI_sEngLanguage => name(&texts(&english()).names.languages, place_of_language(messages.language())),
            LOCI_sLanguage => name(&texts(messages).names.languages, place_of_language(messages.language())),
            LOCI_sEngCountry => name(&texts(&english()).names.territories, place_of_territory(region.territory())),
            LOCI_sCountry => name(&texts(messages).names.territories, place_of_territory(region.territory())),
            LOCI_sNativeCtryName => {
                // In the language of the place, whatever the reader's.
                let own = Region::of_territory(region.territory()).and_then(|r| r.locale(region.language()));
                name(&own.as_ref().map_or(&UNIV_TEXTS, texts).names.territories, place_of_territory(region.territory()))
            }
            LOCI_iCountry => number(if there.is_some() { region.country() as i32 } else { 0 }),
            LOCI_jISO3CountryName => text(there.map_or("", |t| t.alpha3)),

            LOCI_sCodeSet => Some(Item::Text(format!("IBM-{}", self.codepage()))),
            LOCI_iCodepage => number(self.codepage() as i32),
            // As CODEPAGE=437,850 has two.
            LOCI_iAltCodepage => number(if self.codepage() == 850 { 437 } else { 850 }),
            LOCI_iAnsiCodepage => number(self.windows_codepage()),
            LOCI_sISOCodepage => text(match self.windows_codepage() {
                1252 => "ISO8859-1", 1250 => "ISO8859-2", 1251 => "ISO8859-5", 1253 => "ISO8859-7", 1254 => "ISO8859-9", _ => "",
            }),
            LOCI_jPercentPattern => text(texts(self.of(Aspect::Numbers)).percent),
            LOCI_jPercentSign => text("%"),
            LOCI_jExponent => text("E"),

            // Nothing: Windows' numbers and abbreviations, resources, eras and
            // other calendars, sorting tables, keyboards, other systems' code pages.
            LOCI_sEra..=LOCI_sAltDigits | LOCI_sAbbrevLangName | LOCI_sCollate | LOCI_sAltLongDate..=LOCI_sAbbrevMonthName13
                | LOCI_sOtherCodepages..=LOCI_sSetKeyboard | LOCI_sLatin1Locale | LOCI_jEraStrings => text(""),
            LOCI_xWinLocale | LOCI_iLocaleResnum | LOCI_iOptionalCalendar | LOCI_iUpperType | LOCI_iUpperMissing | LOCI_iMacCodepage | LOCI_iEbcdicCodepage => number(0),
            _ => None,
        }
    }

    /// Item `item` as a text: a number in decimal, a token or an identifier
    /// (`LOCI_x…`) in hexadecimal digits.
    pub fn item_text(&self, item: u32) -> Option<String> {
        Some(match self.item(item)? {
            Item::Text(text) => text,
            Item::Number(n) if matches!(item, LOCI_xLocaleToken | LOCI_xWinLocale) => format!("{n:08x}"),
            Item::Number(n) => n.to_string(),
        })
    }

    fn codepage(&self) -> u32 { usual_codepage(self.of(Aspect::Characters)) }

    /// The code page Windows had for the language.
    fn windows_codepage(&self) -> i32 {
        let name = self.of(Aspect::Characters);
        match (name.language(), self.codepage() as i32) {
            (_, dbcs @ (932 | 936 | 949 | 950)) => dbcs,
            (_, 852) => 1250,
            (_, 866) | ("sr" | "kk", _) => 1251,
            ("el", _) => 1253,
            ("tr", _) => 1254,
            _ => 1252,
        }
    }

    /// An item of `LC_TIME`.
    fn time_item(&self, item: u32) -> Item {
        let name = self.of(Aspect::Time);
        let texts = texts(name);
        let is_univ = name.language().is_empty();
        let format = if is_univ { TimeFormat { date_fmt: 0, time_fmt: 1, date_sep: b'/', time_sep: b':' } } else { TimeFormat::of(name) };
        let (halves, sep) = (format.time_fmt == 0, char::from(format.time_sep));
        // In Java's letters, which the other two are made from.
        let clock = |seconds: bool| format!("{}{sep}mm{}{}", if halves { "hh" } else { "HH" }, if seconds { format!("{sep}ss") } else { String::new() }, if halves { " a" } else { "" });
        let short_date = [["MM", "dd", "yyyy"], ["dd", "MM", "yyyy"], ["yyyy", "MM", "dd"]][format.date_fmt.min(2) as usize].join(char::from(format.date_sep).encode_utf8(&mut [0; 4]));
        let [full, long, medium] = texts.dates;
        let from = |first: u32| (item - first) as usize;
        // Sunday's items come first.
        let day = |first: u32| (from(first) + 6) % 7;
        let there = territory(name);
        Item::Text(match item {
            LOCI_sDateTime if is_univ => "%a %b %e %H:%M:%S %Y".into(),
            LOCI_sDateTime => format!("{} {}", strftime_of(long), strftime_of(&clock(true))),
            LOCI_sShortDate if is_univ => strftime_of(long),
            LOCI_sShortDate => strftime_of(&short_date),
            LOCI_sTimeFormat => strftime_of(&clock(true)),
            LOCI_s1159 | LOCI_s2359 => texts.halves[from(LOCI_s1159)].into(),
            LOCI_sAbbrevDayName7..=LOCI_sAbbrevDayName6 => texts.short_days[day(LOCI_sAbbrevDayName7)].into(),
            LOCI_sDayName7..=LOCI_sDayName6 => texts.days[day(LOCI_sDayName7)].into(),
            LOCI_sAbbrevMonthName1..=LOCI_sAbbrevMonthName12 => texts.short_months[from(LOCI_sAbbrevMonthName1)].into(),
            LOCI_sMonthName1..=LOCI_sMonthName12 => texts.months[from(LOCI_sMonthName1)].into(),
            LOCI_sTimeMark => "%p".into(),
            LOCI_sDate => char::from(format.date_sep).into(),
            LOCI_sTime => sep.into(),
            LOCI_sLongDate => strftime_of(long),
            LOCI_wTimeFormat => windows_of(&clock(true)),
            LOCI_wShortDate => windows_of(if is_univ { long } else { &short_date }),
            LOCI_wLongDate => windows_of(long),
            LOCI_jFullTimeFormat => clock(true) + " zzzz",
            LOCI_jLongTimeFormat => clock(true) + " z",
            LOCI_jShortTimeFormat => clock(false),
            LOCI_jFullDateFormat => full.into(),
            LOCI_jMediumDateFormat => medium.into(),
            // MessageFormat's: the date, then the time.
            LOCI_jDateTimePattern => "{1} {0}".into(),
            _ => return Item::Number(match item {
                LOCI_iTime => format.time_fmt.into(),
                LOCI_iDate => format.date_fmt as i32,
                // Which of the month, the day and the year is first.
                LOCI_iLDate => long.find(['M', 'd', 'y']).map_or(0, |at| match long.as_bytes()[at] { b'M' => 0, b'd' => 1, _ => 2 }),
                // Windows': the Gregorian calendar, in the language's own words.
                LOCI_iCalendarType => 1,
                LOCI_iFirstDayOfWeek => there.map_or(6, |t| t.first_day).into(),
                // Windows': 0 the week of January 1, 2 the first with four days.
                LOCI_iFirstWeekOfYear => if there.is_some_and(|t| t.days_of_first_week >= 4) { 2 } else { 0 },
                LOCI_iTimePrefix => matches!(name.language(), "ja" | "ko" | "zh").into(),
                // LOCI_iTLzero: both clocks above have two digits.
                _ => 1,
            }),
        })
    }

    /// An item of `LC_NUMERIC` or `LC_MONETARY`.
    fn money_item(&self, item: u32) -> Item {
        let c = self.conventions();
        // As Windows writes them: 3;0.
        let groups = |g: &[i16]| if g == [NONE] { String::new() } else { g.iter().map(i16::to_string).collect::<Vec<_>>().join(";") };
        let [digits, .., place] = c.numbers.map(|n| i32::from(n.max(0)));
        let [debit, credit, left, right] = c.signs;
        Item::Text(match item {
            LOCI_sDecimal => c.decimal_point,
            LOCI_sThousand => c.thousands_sep,
            LOCI_sGrouping => groups(&c.grouping),
            LOCI_sCurrency => c.currency_symbol,
            LOCI_sMonDecimalSep => c.mon_decimal_point,
            LOCI_sMonThousandSep => c.mon_thousands_sep,
            LOCI_sMonGrouping => groups(&c.mon_grouping),
            LOCI_sIntlSymbol => c.int_curr_symbol.trim_end().into(),
            LOCI_sPositiveSign => c.positive_sign,
            LOCI_sNegativeSign => c.negative_sign,
            LOCI_sLeftNegative => left.into(),
            LOCI_sRightNegative => right.into(),
            LOCI_sDebit => debit.into(),
            LOCI_sCredit => credit.into(),
            _ => return Item::Number(match item {
                LOCI_iCurrency => place,
                LOCI_iCurrDigits => digits,
                // LOCI_iNegCurr, Windows': -$1.1, -1.1$, -$ 1.1, -1.1 $.
                _ => [1, 5, 9, 8][place as usize % 4],
            }),
        })
    }
}

fn english() -> LocaleName { LocaleName::default().full() }

/// POSIX's `yesexpr` for the answers `yes:y`: what begins as one of them.
fn answer_expression(answers: &str) -> String {
    let mut letters = String::new();
    for c in answers.split(':').filter_map(|a| a.chars().next()).flat_map(|c| c.to_lowercase().chain(c.to_uppercase())) {
        if !letters.contains(c) { letters.push(c); }
    }
    format!("^[{letters}]")
}

/// A piece of a date's pattern in CLDR's letters.
enum Piece { Field(char, usize), Literal(char) }

fn pieces(pattern: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let (mut quoted, mut chars) = (false, pattern.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '\'' if chars.next_if_eq(&'\'').is_some() => pieces.push(Piece::Literal('\'')),
            '\'' => quoted = !quoted,
            c if quoted || !c.is_ascii_alphabetic() => pieces.push(Piece::Literal(c)),
            c => {
                let mut n = 1;
                while chars.next_if_eq(&c).is_some() { n += 1; }
                pieces.push(Piece::Field(c, n));
            }
        }
    }
    pieces
}

/// The pattern in `strftime`'s conversions. Days and months have two digits
/// there, whatever the pattern says.
fn strftime_of(pattern: &str) -> String {
    pieces(pattern).iter().map(|p| match p {
        Piece::Literal('%') => "%%".into(),
        Piece::Literal(c) => c.to_string(),
        Piece::Field(letter, n) => match (letter, n) {
            ('E', 4) => "%A", ('E', _) => "%a",
            ('d', _) => "%d",
            ('M', 4) => "%B", ('M', 3) => "%b", ('M', _) => "%m",
            ('y', 2) => "%y", ('y', _) => "%Y",
            ('H', _) => "%H", ('h', _) => "%I", ('m', _) => "%M", ('s', _) => "%S",
            ('a', _) => "%p",
            _ => "",
        }.into(),
    }).collect()
}

/// The pattern in the letters of Windows' `GetDateFormat`, words quoted.
fn windows_of(pattern: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for piece in pieces(pattern) {
        let is_word = matches!(piece, Piece::Literal(c) if c.is_alphabetic());
        if is_word != quoted { out.push('\''); }
        quoted = is_word;
        match piece {
            Piece::Literal('\'') => out.push_str("''"),
            Piece::Literal(c) => out.push(c),
            Piece::Field('E', 4) => out.push_str("dddd"),
            Piece::Field('E', _) => out.push_str("ddd"),
            Piece::Field('y', 1) => out.push_str("yyyy"),
            Piece::Field('a', _) => out.push_str("tt"),
            Piece::Field(letter, n) => out.extend(std::iter::repeat_n(letter, n)),
        }
    }
    if quoted { out.push('\''); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(locale: &str, item: u32) -> String {
        match Locale::named(locale).expect(locale).item(item) { Some(Item::Text(t)) => t, other => panic!("{locale} {item}: {other:?}") }
    }
    fn number(locale: &str, item: u32) -> i32 {
        match Locale::named(locale).expect(locale).item(item) { Some(Item::Number(n)) => n, other => panic!("{locale} {item}: {other:?}") }
    }
    /// The Taiwanese reader who lives in Japan (ADR-0233).
    fn taiwanese_in_japan() -> Locale {
        let var = |v: &str| match v { "LANG" => Some("ja_JP.UTF-8".into()), "LC_MESSAGES" => Some("zh_TW".into()), _ => None };
        Locale::of_environment(&var, |_| unreachable!("the environment says it all"))
    }

    #[test]
    fn names_go_in_and_come_out() {
        for (text, want) in [("ja_JP", "ja_JP"), ("ja", "ja_JP"), ("JA-jp.utf-8", "ja_JP"), ("zh-Hant-TW", "zh_TW"), ("en_JP", "en_JP"), ("UNIV", "UNIV"), ("C", "UNIV"), ("posix", "UNIV")] {
            assert_eq!(Locale::named(text).map(|l| l.name(None)).as_deref(), Ok(want), "{text}");
        }
        for (text, want) in [("eo", NoLocale::Unknown), ("ja_XX", NoLocale::Unknown), ("de_LU", NoLocale::Unknown), ("", NoLocale::Malformed), ("japanese", NoLocale::Malformed),
                             ("ja_JP de_DE", NoLocale::Malformed), ("ja_JP  de_DE", NoLocale::Malformed)] {
            assert_eq!(Locale::named(text), Err(want), "{text}");
        }
    }

    #[test]
    fn six_locales_have_one_name() {
        let locale = taiwanese_in_japan();
        assert_eq!(locale.name(None), "ja_JP ja_JP ja_JP ja_JP ja_JP zh_TW");
        assert_eq!(Locale::named(&locale.name(None)), Ok(locale.clone()));
        assert_eq!(locale.name(Some(Aspect::Messages)), "zh_TW");
        assert_eq!(locale.token(None), None);
        let is = |item, want: &str| assert_eq!(locale.item(item), Some(Item::Text(want.into())), "{item}");
        is(LOCI_sYesString, "是");
        is(LOCI_sDayName7 + 1, "月曜日");
        is(LOCI_sCurrency, "¥");
        is(LOCI_sLanguage, "中文");
        is(LOCI_sCountry, "日本");
        is(LOCI_sNativeCtryName, "日本");
        is(LOCI_sEngCountry, "Japan");
    }

    #[test]
    fn the_environment_is_followed_and_the_session_after_it() {
        let session = |_| LocaleName::parse("de_DE").expect("a name");
        let of = |vars: &[(&str, &str)]| Locale::of_environment(&|v| vars.iter().find(|(n, _)| *n == v).map(|(_, t)| t.to_string()), session).name(None);
        assert_eq!(of(&[]), "de_DE");
        assert_eq!(of(&[("LANG", "fr_FR"), ("LC_ALL", "pl_PL"), ("LC_TIME", "ja_JP")]), "pl_PL");
        assert_eq!(of(&[("LC_NUMERIC", "fr_FR")]), "de_DE de_DE fr_FR de_DE de_DE de_DE");
        assert_eq!(of(&[("LANG", "C")]), "UNIV");
        assert_eq!(of(&[("LANG", "de_LU")]), "de_DE", "the language's main territory");
        assert_eq!(of(&[("LANG", "eo_FR")]), "en_FR", "no texts in Esperanto");
        assert_eq!(of(&[("LANG", "eo")]), "en_US");
        assert_eq!(of(&[("LANG", "nonsense")]), "de_DE");
    }

    #[test]
    fn tokens_are_four_letters() {
        for name in list() {
            let locale = Locale::named(&name).expect("listed");
            assert_eq!(locale.name(None), name);
            let token = locale.token(None).expect("one locale");
            assert_eq!(token == 0, name == "UNIV");
            assert_eq!(Locale::of_token(token), Ok(locale));
        }
        assert_eq!(Locale::of_token(u32::from_le_bytes(*b"jaXX")), Err(NoLocale::Unknown));
        for bad in [1, u32::MAX, u32::from_le_bytes(*b"JAJP"), u32::from_le_bytes(*b"ja_J")] { assert_eq!(Locale::of_token(bad), Err(NoLocale::Malformed)); }
        assert!(list().len() > 55 && list().is_sorted_by_key(|n| n != "UNIV"));
    }

    #[test]
    fn dates_in_three_notations() {
        for (locale, short, long, time) in [
            ("de_DE", "%d.%m.%Y", "%d. %B %Y", "%H:%M:%S"), ("ja_JP", "%Y/%m/%d", "%Y年%m月%d日", "%H:%M:%S"),
            ("en_US", "%m-%d-%Y", "%B %d, %Y", "%I:%M:%S %p"), ("es_ES", "%d/%m/%Y", "%d de %B de %Y", "%H:%M:%S"),
            ("UNIV", "%m/%d/%y", "%m/%d/%y", "%H:%M:%S")] {
            assert_eq!([LOCI_sShortDate, LOCI_sLongDate, LOCI_sTimeFormat].map(|i| text(locale, i)), [short, long, time], "{locale}");
        }
        assert_eq!(text("de_DE", LOCI_sDateTime), "%d. %B %Y %H:%M:%S");
        assert_eq!(text("es_ES", LOCI_wLongDate), "d 'de' MMMM 'de' yyyy");
        assert_eq!(text("en_US", LOCI_wTimeFormat), "hh:mm:ss tt");
        assert_eq!(text("fi_FI", LOCI_jShortTimeFormat), "HH.mm");
        assert_eq!(text("de_DE", LOCI_jFullDateFormat), "EEEE, d. MMMM y");
        assert_eq!(["en_US", "de_DE", "ja_JP"].map(|l| number(l, LOCI_iLDate)), [0, 1, 2]);
        // Every pattern of the table is one the other notations have.
        for t in &TEXTS {
            for date in t.dates {
                assert!(pieces(date).iter().all(|p| !matches!(p, Piece::Field(c, _) if !"EdMy".contains(*c))), "{} {date}", t.language);
            }
        }
    }

    #[test]
    fn names_of_days_and_months() {
        // As they stand alone, not as in a date ("on Sunday", "of January").
        assert_eq!([LOCI_sDayName7, LOCI_sMonthName1].map(|i| text("fi_FI", i)), ["sunnuntai", "tammikuu"]);
        assert_eq!([LOCI_sMonthName1, LOCI_sMonthName12].map(|i| text("pl_PL", i)), ["styczeń", "grudzień"]);
        assert_eq!([LOCI_sDayName7, LOCI_sDayName7 + 1, LOCI_sDayName6].map(|i| text("de_DE", i)), ["Sonntag", "Montag", "Samstag"]);
        assert_eq!([LOCI_sAbbrevDayName7, LOCI_sAbbrevDayName7 + 1, LOCI_sAbbrevDayName6].map(|i| text("ja_JP", i)), ["日", "月", "土"]);
        assert_eq!([LOCI_sMonthName1, LOCI_sMonthName12].map(|i| text("de_AT", i)), ["Jänner", "Dezember"]);
        assert_eq!([LOCI_sAbbrevMonthName1, LOCI_sAbbrevMonthName12].map(|i| text("UNIV", i)), ["Jan", "Dec"]);
        assert_eq!([LOCI_s1159, LOCI_s2359].map(|i| text("zh_TW", i)), ["上午", "下午"]);
        assert_eq!([LOCI_sShortDate, LOCI_wShortDate].map(|i| text("UNIV", i)), ["%m/%d/%y", "MM/dd/yy"], "the same date");
    }

    #[test]
    fn numbers_and_money() {
        let de = Locale::named("de_DE").expect("Germany").conventions();
        assert_eq!((de.decimal_point.as_str(), de.thousands_sep.as_str(), de.grouping.as_slice()), (",", ".", &[3, 0][..]));
        assert_eq!((de.int_curr_symbol.as_str(), de.currency_symbol.as_str(), de.numbers), ("EUR ", "€", [2, 2, 0, 1, 0, 1, 1, 1, 3]));
        assert_eq!((text("en_IN", LOCI_sGrouping), text("ja_JP", LOCI_sMonGrouping)), ("3;2;0".into(), "3;0".into()));
        assert_eq!(["en_US", "de_DE", "de_AT", "ja_JP"].map(|l| number(l, LOCI_iNegCurr)), [1, 8, 9, 1]);
        assert_eq!(["ja_JP", "zh_TW", "UNIV"].map(|l| number(l, LOCI_iCurrDigits)), [0, 2, 0]);
        let univ = Locale::default().conventions();
        assert_eq!((univ.decimal_point.as_str(), univ.currency_symbol.as_str(), univ.grouping, univ.numbers), (".", "", vec![-1], [-1; 9]));
        // The two tables speak of the same money.
        for ((_, t, l), there) in locale_names::TERRITORIES.iter().zip(&TERRITORIES) {
            let symbols = MoneyFormat::of(&LocaleName::parse(&format!("{l}_{t}")).expect("a name")).symbols;
            let code = symbols.iter().find(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()));
            assert!(code.is_none_or(|c| *c == there.currency), "{t}: {symbols:?}, {}", there.currency);
        }
    }

    #[test]
    fn answers_to_a_question() {
        assert_eq!([LOCI_sYesString, LOCI_sNoString, LOCI_sYesExpr, LOCI_sNoExpr].map(|i| text("ja_JP", i)), ["はい", "いいえ", "^[はyY]", "^[いnN]"]);
        assert_eq!([LOCI_sYesString, LOCI_sYesExpr].map(|i| text("de_DE", i)), ["ja", "^[jJ]"]);
    }

    #[test]
    fn languages_and_countries_in_a_language() {
        let (tw, us) = (LocaleName::parse("zh_TW").expect("a name"), english());
        assert_eq!(language_name("de", "ja", &us), Some("ドイツ語"));
        assert_eq!(country_name("DE", "fr", &us), Some("Allemagne"));
        assert_eq!((country_name("us", "zh", &tw), country_name("US", "zh", &us), country_name("US", "zh_TW", &us)), (Some("美國"), Some("美国"), Some("美國")));
        assert_eq!([country_name("XX", "de", &us), country_name("DE", "eo", &us), language_name("de", "", &us)], [None; 3]);
        assert_eq!([1, 49, 81, 88].map(|c| of_country(c).expect("a country")), ["en_US", "de_DE", "ja_JP", "zh_TW"]);
        assert_eq!([0, 5, 1000].map(of_country), [None, None, None]);
    }

    #[test]
    fn every_item_is_something_and_nothing_else_is() {
        for name in list() {
            let locale = Locale::named(&name).expect("listed");
            for item in 1..=LOCI_MAXITEM { assert!(locale.item(item).is_some(), "{name} {item}"); }
            for item in [0, LOCI_MAXITEM + 1, u32::MAX] { assert_eq!(locale.item(item), None); }
        }
        assert_eq!([LOCI_iPaper, LOCI_iMeasure, LOCI_iFirstDayOfWeek, LOCI_iFirstWeekOfYear, LOCI_iCountry].map(|i| number("en_US", i)), [1, 1, 6, 0, 1]);
        assert_eq!([LOCI_iPaper, LOCI_iMeasure, LOCI_iFirstDayOfWeek, LOCI_iFirstWeekOfYear, LOCI_iCountry].map(|i| number("de_DE", i)), [9, 0, 0, 2, 49]);
        assert_eq!(["ja_JP", "de_DE", "pl_PL", "ru_RU", "el_GR"].map(|l| (number(l, LOCI_iCodepage), number(l, LOCI_iAnsiCodepage))), [(932, 932), (850, 1252), (852, 1250), (866, 1251), (850, 1253)]);
        assert_eq!((text("pl_PL", LOCI_sCodeSet), text("pl_PL", LOCI_sISOCodepage), text("ja_JP", LOCI_jISO3CountryName)), ("IBM-852".into(), "ISO8859-2".into(), "JPN".into()));
    }
}
