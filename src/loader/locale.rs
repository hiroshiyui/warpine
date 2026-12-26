// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The user's locale (ADR-0233): POSIX's six categories, which OS/2's
//! Unicode API has too, each with a locale of its own. A language fills
//! some, a region (OS/2's country) the others, and each can be set alone.
//! `COUNTRYINFO`'s formats and the code page programs start with follow
//! from them.

use log::{debug, warn};

use super::locale_formats::{MoneyFormat, NumberFormat, TimeFormat};
use crate::settings::locale_names::{LocaleName, Region};

/// The region: an OS/2 country code, or ISO 3166's two letters.
pub const COUNTRY_VAR: &str = "WARPINE_COUNTRY";
/// Environment variable that overrides the starting process codepage.
pub const CODEPAGE_VAR: &str = "WARPINE_CODEPAGE";
/// The language, and the aspects that may be set alone.
pub const LANGUAGE_VAR: &str = "WARPINE_LANGUAGE";
pub const TIME_VAR: &str = "WARPINE_LOCALE_TIME";
pub const MONEY_VAR: &str = "WARPINE_LOCALE_MONEY";
pub const NUMBERS_VAR: &str = "WARPINE_LOCALE_NUMBERS";
pub const SORTING_VAR: &str = "WARPINE_LOCALE_SORTING";
/// All of them: what a package started for a program gets from that program.
pub const LOCALE_VARS: [&str; 7] = [COUNTRY_VAR, CODEPAGE_VAR, LANGUAGE_VAR, TIME_VAR, MONEY_VAR, NUMBERS_VAR, SORTING_VAR];

/// `WrpQueryHostLocale`'s answers (`warpine.h`): what the host gives, by a
/// setting, a variable or an option (ADR-0225), all variables here.
pub const WRP_HOST_COUNTRY: u32 = 0x0000_0001;
pub const WRP_HOST_CODEPAGE: u32 = 0x0000_0002;
pub const WRP_HOST_ENGINE: u32 = 0x0000_0004;

/// `WrpQueryHostLocale(VOID)` (WARPINE.51): which of the two CONFIG.SYS
/// does not decide, and whether the user profile does not the engine, as `given` finds the variables (TODO(unverified):
/// Warpine's own call).
pub fn host_given(given: &dyn Fn(&str) -> bool) -> u32 {
    [(COUNTRY_VAR, WRP_HOST_COUNTRY), (CODEPAGE_VAR, WRP_HOST_CODEPAGE), (crate::input::client::ENGINE_ENV, WRP_HOST_ENGINE)].into_iter()
        .filter(|(name, _)| given(name)).map(|(_, flag)| flag).sum()
}

/// What a locale decides, a category of POSIX's each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect { Messages, Characters, Sorting, Time, Money, Numbers }

impl Aspect {
    pub const ALL: [Self; 6] = [Self::Messages, Self::Characters, Self::Sorting, Self::Time, Self::Money, Self::Numbers];

    /// Its variable, in the host's environment and in a program's.
    pub fn category(self) -> &'static str {
        match self {
            Self::Messages => "LC_MESSAGES", Self::Characters => "LC_CTYPE", Self::Sorting => "LC_COLLATE",
            Self::Time => "LC_TIME", Self::Money => "LC_MONETARY", Self::Numbers => "LC_NUMERIC",
        }
    }

    /// Whether a region fills it, and not a language.
    fn is_regional(self) -> bool { matches!(self, Self::Time | Self::Money | Self::Numbers) }
}

/// What one source says about the locale: Warpine's settings, CONFIG.SYS or
/// the host.
#[derive(Debug, Clone, Default, PartialEq)]
struct Said {
    /// The aspects set alone, by [`Aspect`].
    own: [Option<LocaleName>; 6],
    /// The language, where it is a choice apart from the region.
    language: Option<LocaleName>,
    region: Option<Region>,
    /// `LANG`: what is said about nothing else.
    rest: Option<LocaleName>,
    /// A code page Warpine has.
    codepage: Option<u32>,
}

impl Said {
    /// Warpine's settings, as `var` finds their variables.
    fn by_settings(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let name = |v: &str| read(v, var(v), |t| LocaleName::parse(t).filter(LocaleName::is_known), "a locale's name such as ja_JP");
        Self {
            own: [None, None, name(SORTING_VAR), name(TIME_VAR), name(MONEY_VAR), name(NUMBERS_VAR)],
            language: name(LANGUAGE_VAR),
            region: read(COUNTRY_VAR, var(COUNTRY_VAR), Region::parse, "a country code or two letters such as JP"),
            rest: None,
            codepage: read(CODEPAGE_VAR, var(CODEPAGE_VAR), codepage, "a supported codepage"),
        }
    }

    /// POSIX's variables, as `var` finds them: an empty one is none, and
    /// one that is no locale's name is passed over (a host may have locales
    /// of its own making).
    fn by_variables(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let name = |v: &str| var(v).filter(|t| !t.is_empty()).and_then(|t| LocaleName::parse(&t));
        let all = name("LC_ALL");
        Self { own: Aspect::ALL.map(|a| all.clone().or_else(|| name(a.category()))), rest: name("LANG"), ..Self::default() }
    }

    /// The locale of `aspect`, if this says any. A region's is named in
    /// `language` where that is spoken there.
    fn name(&self, aspect: Aspect, language: &str) -> Option<LocaleName> {
        self.own[aspect as usize].clone()
            .or_else(|| if aspect.is_regional() { self.region?.locale(language) } else { self.language.clone() })
            .or_else(|| self.rest.clone())
    }
}

/// The value of variable `name`, if `parse` takes it; else it is told, as
/// what it should be.
fn read<T>(name: &str, value: Option<String>, parse: impl Fn(&str) -> Option<T>, wanted: &str) -> Option<T> {
    let value = value.filter(|v| !v.trim().is_empty())?;
    let read = parse(value.trim());
    if read.is_none() { warn!("{name}={value:?} is not {wanted}; ignored"); }
    read
}

/// The code page `text` names, if programs may start with it. 1208 opts the
/// run in to UTF-8 (ADR-0184).
fn codepage(text: &str) -> Option<u32> {
    let cp = text.parse::<u32>().ok()?;
    if cp == super::codepage::CP_UTF8 { super::codepage::opt_in_utf8(); }
    super::stubs::is_supported_codepage(cp).then_some(cp)
}

/// The usual OS/2 code page of a locale, among those Warpine has: 932, 936,
/// 949 and 950 for East Asia, 866 for Cyrillic, 852 for Central Europe, 437
/// for US English and 850 for the rest (languages whose OS/2 code page
/// Warpine lacks, e.g. Greek 869, also get 850).
fn usual_codepage(name: &LocaleName) -> u32 {
    let name = name.full();
    match (name.language(), name.territory()) {
        ("ja", _) => 932,
        ("ko", _) => 949,
        ("zh", "TW" | "HK" | "MO") => 950,
        ("zh", _) => 936,
        ("ru" | "uk" | "be" | "bg" | "mk", _) => 866,
        ("pl" | "cs" | "sk" | "hu" | "hr" | "sl" | "ro" | "bs" | "sq", _) => 852,
        ("en", "US") => 437,
        _ => 850,
    }
}

/// The user's locale: a name for each aspect, and what follows from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Os2Locale {
    /// The region's country code.
    pub country: u32,
    /// The code page programs start with.
    pub codepage: u32,
    /// The locales, by [`Aspect`], each with its territory.
    names: [LocaleName; 6],
    /// Those Warpine's settings set alone: no session changes them.
    kept: [bool; 6],
    pub time: TimeFormat,
    pub money: MoneyFormat,
    pub numbers: NumberFormat,
}

impl Default for Os2Locale {
    /// The United States and code page 437.
    fn default() -> Self { Self::of(&[]) }
}

impl Os2Locale {
    /// The locale of Warpine's settings, else of drive C's CONFIG.SYS, else
    /// of the host.
    pub fn from_host_and_config(config: &super::config_sys::ConfigSys) -> Self {
        let host = |v: &str| std::env::var(v).ok();
        let set = |v: &str| {
            let (_, value) = config.set.iter().rev().find(|(name, _)| name == v.as_bytes())?;
            Some(String::from_utf8_lossy(value).into_owned())
        };
        let given = Said {
            region: config.country.and_then(Region::of_country),
            codepage: read("CODEPAGE", config.codepage.map(|c| c.to_string()), codepage, "a supported codepage"),
            ..Said::by_variables(&set)
        };
        let locale = Self::of(&[Said::by_settings(&host), given, Said::by_variables(&host)]);
        debug!("Locale: country {}, code page {}, {}", locale.country, locale.codepage,
               Aspect::ALL.map(|a| format!("{}={}", a.category(), locale.name(a))).join(" "));
        locale
    }

    /// The locale `sources` say, the first that says something about an
    /// aspect deciding it (ADR-0233 decision 3).
    fn of(sources: &[Said]) -> Self {
        let first = |a: Aspect, language: &str| sources.iter().find_map(|s| s.name(a, language)).unwrap_or_default().full();
        let messages = first(Aspect::Messages, "");
        let names = Aspect::ALL.map(|a| first(a, messages.language()));
        // A region is said as one, or by variables, whose money is where
        // the user lives. Money set alone in the settings is no region.
        let country = sources.iter().enumerate().find_map(|(i, s)| match s.region {
            Some(r) => Some(r.country),
            None if i == 0 => None,
            None => s.name(Aspect::Money, "").map(|n| n.country()),
        });
        let codepage = sources.iter().find_map(|s| s.codepage.or_else(|| s.name(Aspect::Characters, "").map(|n| usual_codepage(&n))));
        let kept = Aspect::ALL.map(|a| sources.first().is_some_and(|s| s.own[a as usize].is_some()));
        Self::with_names(country.unwrap_or(1), codepage.unwrap_or(437), names, kept)
    }

    fn with_names(country: u32, codepage: u32, names: [LocaleName; 6], kept: [bool; 6]) -> Self {
        let of = |a: Aspect| &names[a as usize];
        let (time, money, numbers) = (TimeFormat::of(of(Aspect::Time)), MoneyFormat::of(of(Aspect::Money)), NumberFormat::of(of(Aspect::Numbers)));
        Self { country, codepage, names, kept, time, money, numbers }
    }

    /// The locale of a process that runs no program (the desktop server),
    /// from the session's drive C.
    pub fn of_session() -> Self {
        Self::from_host_and_config(&super::config_sys::load(&super::vfs::DriveManager::of_session()))
    }

    /// What a program's environment says of it, for POSIX's precedence:
    /// `LANG`, and each category that is not `LANG`'s. These are Warpine's
    /// names, whatever the host's variables hold.
    pub fn environment(&self) -> Vec<Vec<u8>> {
        let lang = self.name(Aspect::Messages);
        std::iter::once(format!("LANG={lang}"))
            .chain(Aspect::ALL.into_iter().filter(|a| self.name(*a) != lang).map(|a| format!("{}={}", a.category(), self.name(a))))
            .map(String::into_bytes).collect()
    }

    /// How its reader has Han characters drawn, where no code page says it.
    pub fn han_region(&self) -> crate::gui::font::CjkRegion {
        let name = self.name(Aspect::Characters);
        crate::gui::font::CjkRegion::of_locale(name.language(), name.territory())
    }

    /// The locale of `aspect`.
    pub fn name(&self, aspect: Aspect) -> &LocaleName { &self.names[aspect as usize] }

    /// This locale with the session's region changed to `country` (round
    /// nine S6, `WrpSetSessionCountry`): dates, money and numbers follow,
    /// but those the settings set alone. A country Warpine has no formats
    /// for changes only the code.
    pub fn with_country(&self, country: u32) -> Self {
        let region = Region::of_country(country).and_then(|r| r.locale(self.name(Aspect::Messages).language()));
        let mut names = self.names.clone();
        if let Some(region) = region {
            for a in Aspect::ALL.into_iter().filter(|a| a.is_regional() && !self.kept[*a as usize]) { names[a as usize] = region.clone(); }
        }
        Self::with_names(country, self.codepage, names, self.kept)
    }
}

/// Return the DBCS lead-byte ranges for a given OS/2 codepage.
///
/// A DBCS lead byte introduces a two-byte character sequence.  Any byte whose
/// value falls within one of the returned `(first, last)` inclusive ranges is
/// a lead byte for that codepage; all other bytes are single-byte characters.
///
/// Returns an empty slice for SBCS codepages (e.g. CP437, CP850, CP1252).
///
/// Source: IBM National Language Support Reference Manual, Vol. 2, lead-byte
/// tables for each supported DBCS codepage.
///
/// ```
/// # use warpine::loader::locale::dbcs_lead_ranges;
/// assert_eq!(dbcs_lead_ranges(437), &[]);                        // SBCS
/// assert_eq!(dbcs_lead_ranges(932)[0], (0x81, 0x9F));            // Shift-JIS low
/// assert_eq!(dbcs_lead_ranges(936), &[(0x81_u8, 0xFE_u8)]);      // GBK
/// ```
pub fn dbcs_lead_ranges(cp: u32) -> &'static [(u8, u8)] {
    match cp {
        // CP932 — Shift-JIS (Japanese): two disjoint lead-byte ranges.
        932 => &[(0x81, 0x9F), (0xE0, 0xFC)],
        // CP942 / CP943 — IBM Japanese (ICU's ibm-942 / ibm-943 tables)
        942 | 943 => &[(0x81, 0x9F), (0xE0, 0xFC)],
        // CP1381 — IBM Simplified Chinese, GB 2312 (ICU's ibm-1381: 8C–FE)
        1381 => &[(0x8C, 0xFE)],
        // CP1386 — IBM Simplified Chinese, GBK (ICU's ibm-1386)
        1386 => &[(0x81, 0xFE)],
        // CP936 — GBK / GB2312 (Simplified Chinese)
        936 => &[(0x81, 0xFE)],
        // CP949 — EUC-KR / UHC (Korean)
        949 => &[(0x81, 0xFE)],
        // CP950 — Big5 (Traditional Chinese)
        950 => &[(0x81, 0xFE)],
        // All SBCS codepages (CP437, CP850, CP852, CP1250–CP1258, etc.)
        _ => &[],
    }
}

/// Returns `true` if `byte` is a DBCS lead byte for the given codepage.
///
/// This is a convenience wrapper around [`dbcs_lead_ranges`] used by VIO
/// routines that need to classify individual bytes.
#[inline]
pub fn is_dbcs_lead_byte(byte: u8, cp: u32) -> bool {
    dbcs_lead_ranges(cp).iter().any(|&(lo, hi)| byte >= lo && byte <= hi)
}

impl super::SharedState {
    /// The country's formats now (a copy).
    pub fn locale(&self) -> Os2Locale {
        use super::mutex_ext::MutexExt;
        self.locale.lock_or_recover().clone()
    }

    /// The session's country changed to `country` (round nine S6): the
    /// formats it implies from now on, the code page kept.
    pub fn set_country(&self, country: u32) {
        use super::mutex_ext::MutexExt;
        let mut l = self.locale.lock_or_recover();
        *l = l.with_country(country);
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    #[test]
    fn the_host_s_country_and_code_page_are_told_apart() {
        assert_eq!(super::host_given(&|_| false), 0);
        assert_eq!(super::host_given(&|n| n == super::COUNTRY_VAR), super::WRP_HOST_COUNTRY);
        assert_eq!(super::host_given(&|n| n == super::CODEPAGE_VAR), super::WRP_HOST_CODEPAGE);
        assert_eq!(super::host_given(&|_| true), 7);
    }

    use super::*;

    /// The locale of these settings, CONFIG.SYS lines and host variables.
    fn locale(settings: &[(&str, &str)], config: &str, host: &[(&str, &str)]) -> Os2Locale {
        let of = |vars: &[(&str, &str)], v: &str| vars.iter().find(|(n, _)| *n == v).map(|(_, t)| t.to_string());
        let config = super::super::config_sys::ConfigSys::parse(config.as_bytes());
        let set = |v: &str| config.set.iter().rev().find(|(n, _)| n == v.as_bytes()).map(|(_, t)| String::from_utf8_lossy(t).into_owned());
        let given = Said { region: config.country.and_then(Region::of_country), codepage: config.codepage, ..Said::by_variables(&set) };
        Os2Locale::of(&[Said::by_settings(&|v| of(settings, v)), given, Said::by_variables(&|v| of(host, v))])
    }

    /// Each aspect's locale, in [`Aspect::ALL`]'s order.
    fn names(l: &Os2Locale) -> [String; 6] { Aspect::ALL.map(|a| l.name(a).to_string()) }

    /// ADR-0233's reader of Chinese who lives in Japan, by each source.
    #[test]
    fn a_language_and_a_region_are_two_choices() {
        let want = ["zh_TW", "zh_TW", "zh_TW", "ja_JP", "ja_JP", "ja_JP"].map(String::from);
        let us = [("LANG", "en_US.UTF-8")];
        for l in [locale(&[(LANGUAGE_VAR, "zh_TW"), (COUNTRY_VAR, "JP")], "", &us),
                  locale(&[(LANGUAGE_VAR, "zh-Hant-TW"), (COUNTRY_VAR, "81")], "", &us),
                  locale(&[], "SET LANG=zh_TW\nCOUNTRY=081,C:\\OS2\\SYSTEM\\COUNTRY.SYS\n", &us),
                  locale(&[], "", &[("LANG", "zh_TW.UTF-8"), ("LC_TIME", "ja_JP.UTF-8"), ("LC_MONETARY", "ja_JP.UTF-8"), ("LC_NUMERIC", "ja_JP.UTF-8")])] {
            assert_eq!(names(&l), want);
            assert_eq!((l.country, l.codepage), (81, 950), "Japan's country, Chinese's code page");
            assert_eq!((l.time.date_fmt, l.money.symbols[0], l.money.decimal_places), (2, "¥", 0));
        }
    }

    #[test]
    fn a_program_s_environment_says_it() {
        let env = |l: &Os2Locale| l.environment().into_iter().map(|s| String::from_utf8(s).unwrap()).collect::<Vec<_>>().join(" ");
        assert_eq!(env(&Os2Locale::default()), "LANG=en_US");
        let l = locale(&[(LANGUAGE_VAR, "zh_TW"), (COUNTRY_VAR, "JP"), (NUMBERS_VAR, "zh_TW")], "", &[]);
        assert_eq!(env(&l), "LANG=zh_TW LC_TIME=ja_JP LC_MONETARY=ja_JP");
        assert_eq!(l.han_region(), crate::gui::font::CjkRegion::TraditionalChinese);
        // Never the host's text: its name, read and written anew.
        assert_eq!(env(&locale(&[], "", &[("LANG", "de_AT.UTF-8@euro")])), "LANG=de_AT");
    }

    #[test]
    fn each_aspect_is_set_alone() {
        let l = locale(&[(COUNTRY_VAR, "US"), (LANGUAGE_VAR, "en_US"), (TIME_VAR, "de_DE"), (MONEY_VAR, "ja_JP"), (NUMBERS_VAR, "fr_CH"), (SORTING_VAR, "sv_SE")], "", &[]);
        assert_eq!(names(&l), ["en_US", "en_US", "sv_SE", "de_DE", "ja_JP", "fr_CH"].map(String::from));
        assert_eq!((l.country, l.codepage), (1, 437), "yen alone are no region");
        assert_eq!((l.time.date_fmt, l.money.decimal_places, l.numbers.thousands_sep), (1, 0, b'\''));
        // IBM's own example, by CONFIG.SYS.
        let l = locale(&[], "SET LANG=de_DE\nSET LC_MONETARY=en_US\n", &[("LC_ALL", "ja_JP")]);
        assert_eq!(names(&l), ["de_DE", "de_DE", "de_DE", "de_DE", "en_US", "de_DE"].map(String::from));
        assert_eq!((l.money.symbols[0], l.numbers.decimal_sep), ("$", b','));
    }

    #[test]
    fn the_first_source_that_says_something_wins() {
        let host = [("LANG", "fr_FR.UTF-8"), ("LC_TIME", "en_DK.UTF-8"), ("LC_NUMERIC", "")];
        let l = locale(&[], "", &host);
        assert_eq!(names(&l), ["fr_FR", "fr_FR", "fr_FR", "en_DK", "fr_FR", "fr_FR"].map(String::from), "an empty variable is none");
        assert_eq!((l.country, l.codepage), (33, 850), "who writes ISO dates still lives in France");
        assert_eq!(names(&locale(&[], "", &[("LC_ALL", "ja_JP"), ("LANG", "fr_FR"), ("LC_TIME", "de_DE")])), ["ja_JP"; 6].map(String::from));
        // A country alone: the formats, and no code page (ADR-0233).
        let l = locale(&[(COUNTRY_VAR, "81")], "", &host);
        assert_eq!((l.country, l.codepage, l.time.date_fmt, l.name(Aspect::Messages).to_string()), (81, 850, 2, "fr_FR".into()));
        // A language alone: the code page, and no formats.
        let l = locale(&[(LANGUAGE_VAR, "ja")], "CODEPAGE=437\nCOUNTRY=049,X\n", &host);
        assert_eq!((l.country, l.codepage, l.time.date_sep), (49, 932, b'.'));
        // CONFIG.SYS's code page beats its language's, and the settings' both.
        assert_eq!(locale(&[], "CODEPAGE=850\nSET LANG=ja_JP\n", &host).codepage, 850);
        assert_eq!(locale(&[(CODEPAGE_VAR, " 1252 "), (LANGUAGE_VAR, "ja_JP")], "CODEPAGE=850\n", &host).codepage, 1252);
        // The country in CONFIG.SYS beats its LANG, a category beats both.
        let l = locale(&[], "SET LANG=en_US\nCOUNTRY=049,X\nSET LC_NUMERIC=en_GB\n", &host);
        assert_eq!(names(&l)[3..], ["de_DE", "de_DE", "en_GB"].map(String::from));
    }

    #[test]
    fn values_that_are_none_are_passed_over() {
        let us = Os2Locale::default();
        assert_eq!((us.country, us.codepage, us.time.date_fmt, names(&us)), (1, 437, 0, ["en_US"; 6].map(String::from)));
        assert_eq!(locale(&[], "", &[("LANG", "C.UTF-8")]), us);
        let host = [("LANG", "ja_JP.UTF-8")];
        let ja = locale(&[], "", &host);
        assert_eq!((ja.country, ja.codepage), (81, 932));
        // 1004 is a PM queue's code page only; 1200 is not supported at all.
        for (v, bad) in [(COUNTRY_VAR, "0"), (COUNTRY_VAR, "x"), (COUNTRY_VAR, ""), (CODEPAGE_VAR, "1004"), (CODEPAGE_VAR, "1200"), (LANGUAGE_VAR, "ja_XX"), (TIME_VAR, "?")] {
            assert_eq!(locale(&[(v, bad)], "", &host), ja, "{v}={bad}");
        }
        assert_eq!(locale(&[], "COUNTRY=abc\nCODEPAGE=0\nSET LANG=\nSET LC_TIME=81\n", &host), ja);
        // A language of its own making, on a host.
        assert_eq!(names(&locale(&[], "", &[("LANG", "xx_YY.UTF-8")]))[0], "xx_YY");
        // A country without formats: its code, and the formats of the next.
        let odd = locale(&[(COUNTRY_VAR, "999")], "", &host);
        assert_eq!((odd.country, &odd.time), (999, &ja.time));
    }

    #[test]
    fn the_usual_code_pages() {
        let of = |t: &str| usual_codepage(&LocaleName::parse(t).unwrap());
        for (t, cp) in [("ja_JP", 932), ("ko_KR", 949), ("zh_CN", 936), ("zh_TW", 950), ("zh_HK", 950), ("ru_RU", 866), ("de_DE", 850), ("pl_PL", 852),
                        ("en_US", 437), ("en_GB", 850), ("en", 437), ("fr", 850), ("eo", 850), ("C", 437)] {
            assert_eq!(of(t), cp, "{t}");
        }
    }

    #[test]
    fn a_changed_country_brings_its_formats_and_keeps_the_rest() {
        let l = locale(&[(LANGUAGE_VAR, "zh_TW"), (COUNTRY_VAR, "88"), (NUMBERS_VAR, "de_DE")], "", &[]);
        let de = l.with_country(49);
        assert_eq!((de.country, de.codepage, de.time.date_fmt, de.money.symbols[0]), (49, 950, 1, "€"));
        assert_eq!(names(&l.with_country(81)), ["zh_TW", "zh_TW", "zh_TW", "ja_JP", "ja_JP", "de_DE"].map(String::from), "the numbers were set alone");
        let odd = l.with_country(999);
        assert_eq!((odd.country, &odd.time, &odd.money), (999, &l.time, &l.money), "an unknown country: only its code");
    }

    // ── dbcs_lead_ranges ─────────────────────────────────────────────────────

    #[test]
    fn test_dbcs_lead_ranges_sbcs_empty() {
        // All SBCS codepages must return an empty slice.
        for cp in [437, 850, 852, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258, 0] {
            assert_eq!(dbcs_lead_ranges(cp), &[],
                "cp {} should have no lead-byte ranges", cp);
        }
    }

    #[test]
    fn test_dbcs_lead_ranges_cp932_shift_jis() {
        let ranges = dbcs_lead_ranges(932);
        assert_eq!(ranges.len(), 2, "CP932 must have exactly two ranges");
        assert_eq!(ranges[0], (0x81, 0x9F));
        assert_eq!(ranges[1], (0xE0, 0xFC));
    }

    #[test]
    fn test_dbcs_lead_ranges_cp936_gbk() {
        assert_eq!(dbcs_lead_ranges(936), &[(0x81, 0xFE)]);
    }

    #[test]
    fn test_dbcs_lead_ranges_cp949_euc_kr() {
        assert_eq!(dbcs_lead_ranges(949), &[(0x81, 0xFE)]);
    }

    #[test]
    fn test_dbcs_lead_ranges_cp950_big5() {
        assert_eq!(dbcs_lead_ranges(950), &[(0x81, 0xFE)]);
    }

    // ── is_dbcs_lead_byte ────────────────────────────────────────────────────

    #[test]
    fn test_is_dbcs_lead_byte_cp932_in_range() {
        // Low range: 0x81–0x9F
        assert!(is_dbcs_lead_byte(0x81, 932));
        assert!(is_dbcs_lead_byte(0x9F, 932));
        assert!(is_dbcs_lead_byte(0x90, 932)); // mid
        // High range: 0xE0–0xFC
        assert!(is_dbcs_lead_byte(0xE0, 932));
        assert!(is_dbcs_lead_byte(0xFC, 932));
        assert!(is_dbcs_lead_byte(0xF0, 932)); // mid
    }

    #[test]
    fn test_is_dbcs_lead_byte_cp932_outside_range() {
        assert!(!is_dbcs_lead_byte(0x7F, 932)); // below first range
        assert!(!is_dbcs_lead_byte(0x80, 932)); // just below 0x81
        assert!(!is_dbcs_lead_byte(0xA0, 932)); // gap between ranges (0xA0–0xDF)
        assert!(!is_dbcs_lead_byte(0xDF, 932)); // just below 0xE0
        assert!(!is_dbcs_lead_byte(0xFD, 932)); // above 0xFC
        assert!(!is_dbcs_lead_byte(0xFF, 932));
        assert!(!is_dbcs_lead_byte(b'A', 932)); // ASCII
    }

    #[test]
    fn test_is_dbcs_lead_byte_cp936_boundaries() {
        assert!(!is_dbcs_lead_byte(0x80, 936)); // just below 0x81
        assert!(is_dbcs_lead_byte(0x81, 936));
        assert!(is_dbcs_lead_byte(0xFE, 936));
        assert!(!is_dbcs_lead_byte(0xFF, 936)); // just above 0xFE
    }

    #[test]
    fn test_is_dbcs_lead_byte_sbcs_always_false() {
        for cp in [437, 850, 1252] {
            for byte in [0x00u8, 0x41, 0x81, 0xA0, 0xFE, 0xFF] {
                assert!(!is_dbcs_lead_byte(byte, cp),
                    "cp {} byte 0x{:02X} must not be a DBCS lead", cp, byte);
            }
        }
    }
}
