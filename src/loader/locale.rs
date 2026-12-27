// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The user's locale (ADR-0233): POSIX's six categories, which OS/2's
//! Unicode API has too, each with a locale of its own. A language fills
//! some, a region (OS/2's country) the others, and each can be set alone.
//! `COUNTRYINFO`'s formats and the code page programs start with follow
//! from them.

use log::{debug, warn};

use super::locale_formats::{MoneyFormat, NumberFormat, TimeFormat};
use crate::settings::locale_names::{Aspect, LocaleName, Region, Said, known_languages, list_text};

/// The region: an OS/2 country code, or ISO 3166's two letters.
pub const COUNTRY_VAR: &str = "WARPINE_COUNTRY";
/// Environment variable that overrides the starting process codepage.
pub const CODEPAGE_VAR: &str = "WARPINE_CODEPAGE";
/// The languages, best first, and the aspects that may be set alone.
pub const LANGUAGE_VAR: &str = "WARPINE_LANGUAGE";
pub const TIME_VAR: &str = "WARPINE_LOCALE_TIME";
pub const MONEY_VAR: &str = "WARPINE_LOCALE_MONEY";
pub const NUMBERS_VAR: &str = "WARPINE_LOCALE_NUMBERS";
pub const SORTING_VAR: &str = "WARPINE_LOCALE_SORTING";
/// The paper the user writes and prints on (ADR-0238), without which it is
/// the region's.
pub const PAPER_VAR: &str = "WARPINE_PAPER";
/// All of them: what a package started for a program gets from that program.
pub const LOCALE_VARS: [&str; 8] = [COUNTRY_VAR, CODEPAGE_VAR, LANGUAGE_VAR, TIME_VAR, MONEY_VAR, NUMBERS_VAR, SORTING_VAR, PAPER_VAR];

/// `COUNTRYINFO`'s size (Open Watcom's and the Toolkit's).
pub const COUNTRYINFO_SIZE: usize = 44;

/// `WrpQueryHostLocale`'s answers (`warpine.h`): what the host gives, by a
/// setting, a variable or an option (ADR-0225), all variables here.
pub const WRP_HOST_COUNTRY: u32 = 0x0000_0001;
pub const WRP_HOST_CODEPAGE: u32 = 0x0000_0002;
pub const WRP_HOST_ENGINE: u32 = 0x0000_0004;
pub const WRP_HOST_LANGUAGE: u32 = 0x0000_0008;
pub const WRP_HOST_ASPECTS: u32 = 0x0000_0010;

/// `WrpQueryHostLocale(VOID)` (WARPINE.51): what CONFIG.SYS does not
/// decide, and whether the user profile does not the engine, as `given`
/// finds the variables. A language decides the code page too
/// (TODO(unverified): Warpine's own call).
pub fn host_given(given: &dyn Fn(&str) -> bool) -> u32 {
    [(COUNTRY_VAR, WRP_HOST_COUNTRY), (CODEPAGE_VAR, WRP_HOST_CODEPAGE), (LANGUAGE_VAR, WRP_HOST_LANGUAGE | WRP_HOST_CODEPAGE),
     (TIME_VAR, WRP_HOST_ASPECTS), (MONEY_VAR, WRP_HOST_ASPECTS), (NUMBERS_VAR, WRP_HOST_ASPECTS), (SORTING_VAR, WRP_HOST_ASPECTS),
     (crate::input::client::ENGINE_ENV, WRP_HOST_ENGINE)].into_iter()
        .filter(|(name, _)| given(name)).fold(0, |flags, (_, flag)| flags | flag)
}

/// Warpine's settings, as `var` finds their variables.
fn said_by_settings(var: &dyn Fn(&str) -> Option<String>) -> Said {
    let name = |v: &str| read(v, var(v), |t| LocaleName::parse(t).filter(LocaleName::is_known), "a locale's name such as ja_JP");
    let list = read(LANGUAGE_VAR, var(LANGUAGE_VAR), known_languages, "a locale's name such as ja_JP, or several with a : between two").unwrap_or_default();
    Said {
        own: [None, None, name(SORTING_VAR), name(TIME_VAR), name(MONEY_VAR), name(NUMBERS_VAR)],
        language: list.first().cloned(),
        list,
        region: read(COUNTRY_VAR, var(COUNTRY_VAR), Region::parse, "a country code or two letters such as JP"),
        rest: None,
        codepage: read(CODEPAGE_VAR, var(CODEPAGE_VAR), codepage, "a supported codepage"),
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

/// The code page `text` names, if programs may start with it, UTF-8 too
/// ([`Os2Locale::from_host_and_config`] opts in to it).
fn codepage(text: &str) -> Option<u32> {
    let cp = text.parse::<u32>().ok()?;
    (cp == super::codepage::CP_UTF8 || super::stubs::is_supported_codepage(cp)).then_some(cp)
}

/// The usual OS/2 code page of a locale, among those Warpine has: 932, 936,
/// 949 and 950 for East Asia, 866 for Cyrillic, 852 for Central Europe, 437
/// for US English and 850 for the rest (languages whose OS/2 code page
/// Warpine lacks, e.g. Greek 869, also get 850).
pub(crate) fn usual_codepage(name: &LocaleName) -> u32 {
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

/// Which of [`Os2Locale::said`] is CONFIG.SYS's, after the settings' and
/// before the host's.
const CONFIG_SYS: usize = 1;

/// The user's locale: a name for each aspect, and what follows from it.
#[derive(Debug, Clone)]
pub struct Os2Locale {
    /// The region's country code.
    pub country: u32,
    /// The code page programs start with.
    pub codepage: u32,
    /// The locales, by [`Aspect`], each with its territory.
    names: [LocaleName; 6],
    pub time: TimeFormat,
    pub money: MoneyFormat,
    pub numbers: NumberFormat,
    /// What was said, by the settings, CONFIG.SYS (or the session since
    /// then, in its place) and the host.
    said: [Said; 3],
    /// The languages of texts, best first (ADR-0236).
    languages: Vec<LocaleName>,
    /// The user's locales as the process began, by [`Aspect`], and the
    /// languages.
    began: ([LocaleName; 6], Vec<LocaleName>),
    /// The languages of this process's program, from its environment as it
    /// began ([`Self::of_program`]).
    spoken: Vec<LocaleName>,
}

impl Default for Os2Locale {
    /// The United States and code page 437.
    fn default() -> Self { Self::of(Default::default()) }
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
        let locale = Self::of([said_by_settings(&host), given, Said::by_host(&host)]);
        // The run's code page, so the program may use it (ADR-0184).
        if locale.codepage == super::codepage::CP_UTF8 { super::codepage::opt_in_utf8(); }
        debug!("Locale: country {}, code page {}, {}", locale.country, locale.codepage,
               Aspect::ALL.map(|a| format!("{}={}", a.category(), locale.name(a))).join(" "));
        locale
    }

    /// The locale `said` says as a process begins.
    fn of(said: [Said; 3]) -> Self {
        let codepage = said.iter().find_map(|s| s.codepage.or_else(|| s.name(Aspect::Characters, "").map(|n| usual_codepage(&n))));
        let mut locale = Self::resolve(codepage.unwrap_or(437), said);
        locale.began = (locale.names.clone(), locale.languages.clone());
        locale.spoken = locale.languages.clone();
        locale
    }

    /// This locale for a program whose parent gave it environment `env`: its
    /// languages, and the code page of another language than the user's,
    /// unless Warpine's settings name one (ADR-0236 decision 2).
    pub fn of_program(mut self, env: &[Vec<u8>]) -> Self {
        let given = said_in(env);
        let languages = given.languages();
        if !languages.is_empty() { self.spoken = languages; }
        let settings = &self.said[0];
        if let Some(n) = given.name(Aspect::Characters, "").map(|n| n.full())
            && settings.codepage.is_none() && n != *self.name(Aspect::Characters) { self.codepage = usual_codepage(&n); }
        self
    }

    /// The user's languages, best first: the session's, whatever this
    /// process's program was given.
    pub fn languages(&self) -> &[LocaleName] { &self.languages }

    /// The languages of this process's program, best first.
    pub fn program_languages(&self) -> &[LocaleName] { &self.spoken }

    /// The locale the sources say, the first that says something about an
    /// aspect deciding it (ADR-0233 decision 3).
    fn resolve(codepage: u32, said: [Said; 3]) -> Self {
        let first = |a: Aspect, language: &str| said.iter().find_map(|s| s.name(a, language)).unwrap_or_default().full();
        let messages = first(Aspect::Messages, "");
        let names = Aspect::ALL.map(|a| first(a, messages.language()));
        // A region is said as one, or by variables, whose money is where the
        // user lives. Money set alone in the settings is no region.
        let of = |s: &Said| s.region.map(|r| r.country);
        let country = of(&said[0]).or_else(|| said[CONFIG_SYS..].iter().find_map(|s| of(s).or_else(|| s.name(Aspect::Money, "").map(|n| n.country()))));
        let languages = said.iter().map(Said::languages).find(|l| !l.is_empty()).unwrap_or_else(|| vec![messages.clone()]);
        let of = |a: Aspect| &names[a as usize];
        let (time, money, numbers) = (TimeFormat::of(of(Aspect::Time)), MoneyFormat::of(of(Aspect::Money)), NumberFormat::of(of(Aspect::Numbers)));
        Self { country: country.unwrap_or(1), codepage, names, time, money, numbers, said, languages, began: Default::default(), spoken: Vec::new() }
    }

    /// The locale of a process that runs no program (the desktop server),
    /// from the session's drive C.
    pub fn of_session() -> Self {
        Self::from_host_and_config(&super::config_sys::load(&super::vfs::DriveManager::of_session()))
    }

    /// What a program's environment says of it, for POSIX's precedence:
    /// `LANG`, the languages after it (`LANGUAGE`), and each category that is
    /// not `LANG`'s. These are Warpine's
    /// names, whatever the host's variables hold.
    pub fn environment(&self) -> Vec<Vec<u8>> {
        let lang = self.name(Aspect::Messages);
        std::iter::once(format!("LANG={lang}"))
            .chain((self.languages.len() > 1).then(|| format!("LANGUAGE={}", list_text(&self.languages))))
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

    /// This locale once the session has the one `said` says
    /// (`WrpSetSessionLocale`), in CONFIG.SYS's place, where it is saved
    /// too: Warpine's settings still come before it. The code page stays,
    /// the program's strings being in it.
    pub fn with_session(&self, said: Said) -> Self {
        let mut all = self.said.clone();
        all[CONFIG_SYS] = said;
        Self { began: self.began.clone(), spoken: self.spoken.clone(), ..Self::resolve(self.codepage, all) }
    }

    /// What the session's locale is once its region is `country`
    /// (`WrpSetSessionCountry`, round nine S6): that region's dates, money
    /// and numbers, the rest as it was. A country Warpine has no formats
    /// for changes only the code.
    pub fn session_in(&self, country: u32) -> Said {
        let mut said = self.said[CONFIG_SYS].clone();
        let region = Region::of_country(country);
        let formats = region.is_some_and(|r| r.territory.is_some());
        for a in Aspect::ALL.into_iter().filter(|a| a.is_regional()) {
            said.own[a as usize] = if formats { None } else { said.name(a, self.name(Aspect::Messages).language()) };
        }
        said.region = region;
        said.codepage = None;
        // Only what `Said::parse` takes: CONFIG.SYS may name others.
        for name in said.own.iter_mut().chain([&mut said.rest]) {
            if name.as_ref().is_some_and(|n| !n.is_known()) { *name = None; }
        }
        said.list.retain(LocaleName::is_known);
        said
    }

    /// Environment `env` for a program this one starts apart from itself
    /// (`WinStartApp`, as the Workplace Shell does): `LANG` and `LC_...` are
    /// the user's now, where they are still what this process began with;
    /// what somebody set otherwise stays.
    pub fn for_new_program(&self, mut env: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        let given = said_in(&env);
        let (names, languages) = &self.began;
        if Aspect::ALL.map(|a| given.name(a, "").map(|n| n.full())) != names.clone().map(Some) || given.languages() != *languages { return env; }
        env.retain(|s| !["LANG", "LANGUAGE", "LC_ALL"].into_iter().chain(Aspect::ALL.map(Aspect::category)).any(|v| is_variable(s, v)));
        env.extend(self.environment());
        env
    }

    /// `COUNTRYINFO` with its reserved fields, as it is in code page `cp`.
    pub fn country_info(&self, cp: u32) -> [u8; COUNTRYINFO_SIZE] {
        let mut info = [0u8; COUNTRYINFO_SIZE];
        let mut put = |at: usize, bytes: &[u8]| info[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &self.country.to_le_bytes());
        put(4, &cp.to_le_bytes());
        put(8, &self.time.date_fmt.to_le_bytes());                  // fsDateFmt
        put(12, &self.money.currency(cp));                          // szCurrency[5]
        put(17, &[self.numbers.thousands_sep, 0]);                  // szThousandsSeparator[2]
        put(19, &[self.numbers.decimal_sep, 0]);                    // szDecimal[2]
        put(21, &[self.time.date_sep, 0]);                          // szDateSeparator[2]
        put(23, &[self.time.time_sep, 0]);                          // szTimeSeparator[2]
        put(25, &[self.money.currency_fmt, self.money.decimal_places, self.time.time_fmt]);
        put(32, &[self.numbers.data_sep, 0]);                       // szDataSeparator[2]
        info
    }
}

/// Whether environment string `s` is variable `name`'s.
fn is_variable(s: &[u8], name: &str) -> bool {
    s.split(|&b| b == b'=').next().is_some_and(|n| n.len() < s.len() && n.eq_ignore_ascii_case(name.as_bytes()))
}

/// What an OS/2 environment says of the locale.
fn said_in(env: &[Vec<u8>]) -> Said {
    Said::by_variables(&|v| {
        let entry = env.iter().find(|s| is_variable(s, v))?;
        Some(String::from_utf8_lossy(&entry[v.len() + 1..]).into_owned())
    })
}

/// Environment `env` before a program's own strings `own` are put into it
/// (its object's `SET`, ADR-0236 decision 2): languages chosen there are the
/// first for messages, characters and sorting, and `LANG` with them; the
/// region's formats stay `env`'s, which `LANG` alone would change.
pub fn for_own_languages(mut env: Vec<Vec<u8>>, own: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let given = said_in(own);
    let Some(first) = given.languages().into_iter().next() else { return env };
    let before = said_in(&env);
    env.retain(|s| !["LANG", "LANGUAGE", "LC_ALL"].into_iter().chain(Aspect::ALL.map(Aspect::category)).any(|v| is_variable(s, v)));
    env.push(format!("LANG={first}").into_bytes());
    for a in Aspect::ALL.into_iter().filter(|a| a.is_regional()) {
        if let Some(n) = before.name(a, "") && n != first { env.push(format!("{}={n}", a.category()).into_bytes()); }
    }
    env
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

    /// The session's locale changed to what `said` says
    /// ([`Os2Locale::with_session`]).
    pub fn set_session_locale(&self, said: Said) {
        use super::mutex_ext::MutexExt;
        let mut l = self.locale.lock_or_recover();
        *l = l.with_session(said);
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
        assert_eq!(super::host_given(&|n| n == super::LANGUAGE_VAR), super::WRP_HOST_LANGUAGE | super::WRP_HOST_CODEPAGE, "a language brings its code page");
        assert_eq!(super::host_given(&|n| n == super::MONEY_VAR), super::WRP_HOST_ASPECTS);
        assert_eq!(super::host_given(&|_| true), 31);
    }

    use super::*;

    /// The locale of these settings, CONFIG.SYS lines and host variables.
    fn locale(settings: &[(&str, &str)], config: &str, host: &[(&str, &str)]) -> Os2Locale {
        let of = |vars: &[(&str, &str)], v: &str| vars.iter().find(|(n, _)| *n == v).map(|(_, t)| t.to_string());
        let config = super::super::config_sys::ConfigSys::parse(config.as_bytes());
        let set = |v: &str| config.set.iter().rev().find(|(n, _)| n == v.as_bytes()).map(|(_, t)| String::from_utf8_lossy(t).into_owned());
        let given = Said { region: config.country.and_then(Region::of_country), codepage: config.codepage, ..Said::by_variables(&set) };
        Os2Locale::of([said_by_settings(&|v| of(settings, v)), given, Said::by_host(&|v| of(host, v))])
    }

    /// Each aspect's locale, in [`Aspect::ALL`]'s order.
    fn names(l: &Os2Locale) -> [String; 6] { Aspect::ALL.map(|a| l.name(a).to_string()) }

    fn facts(l: &Os2Locale) -> ([String; 6], u32, u32) { (names(l), l.country, l.codepage) }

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

    /// ADR-0236's reader: Taiwanese Mandarin, then Japanese, then English.
    #[test]
    fn languages_after_the_first_change_nothing_but_the_list() {
        let list = |l: &Os2Locale| list_text(l.program_languages());
        for l in [locale(&[(LANGUAGE_VAR, "zh_TW:ja:en_US"), (COUNTRY_VAR, "JP")], "", &[]),
                  locale(&[], "SET LANG=zh_TW\nSET LANGUAGE=zh_TW:ja_JP:en_US\nCOUNTRY=081,X\n", &[("LANGUAGE", "de")]),
                  locale(&[(COUNTRY_VAR, "JP")], "", &[("LANG", "zh_TW.UTF-8"), ("LANGUAGE", "zh_TW:ja:en")])] {
            assert_eq!((list(&l).as_str(), l.country, l.codepage), ("zh_TW:ja_JP:en_US", 81, 950));
            assert_eq!(names(&l), ["zh_TW", "zh_TW", "zh_TW", "ja_JP", "ja_JP", "ja_JP"].map(String::from));
            assert!(l.environment().contains(&b"LANGUAGE=zh_TW:ja_JP:en_US".to_vec()));
        }
        assert_eq!(list(&locale(&[], "SET LANG=ja_JP\n", &[("LANG", "de_DE"), ("LANGUAGE", "de:fr")])), "ja_JP", "one source's list");
        assert_eq!(list(&Os2Locale::default()), "en_US");
        assert_eq!(list(&locale(&[(LANGUAGE_VAR, "ja:xx_YY")], "", &[("LANG", "de_DE")])), "de_DE", "a list with a mistake is none");
    }

    #[test]
    fn a_program_s_environment_names_its_own_languages() {
        let env = |t: &str| t.split(' ').map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>();
        let user = locale(&[(LANGUAGE_VAR, "zh_TW:ja:en_US"), (COUNTRY_VAR, "JP")], "CODEPAGE=950\n", &[]);
        let of = |l: &Os2Locale, t: &str| { let l = l.clone().of_program(&env(t)); (list_text(l.program_languages()), l.codepage, l.country) };
        assert_eq!(of(&user, "PATH=C:\\"), ("zh_TW:ja_JP:en_US".into(), 950, 81));
        assert_eq!(of(&user, "LANG=ja_JP LANGUAGE=zh_TW:ja_JP:en_US"), ("ja_JP:zh_TW:en_US".into(), 932, 81));
        assert_eq!(of(&user, "LANG=zh_TW LC_MESSAGES=en_US"), ("en_US".into(), 950, 81), "the characters are Chinese's still");
        let fixed = locale(&[(CODEPAGE_VAR, "1208"), (LANGUAGE_VAR, "zh_TW")], "", &[]);
        assert_eq!(of(&fixed, "LANG=ja_JP"), ("ja_JP".into(), 1208, 1), "a code page the settings name");
        // The session's changes are not this program's.
        let l = user.clone().of_program(&env("LANG=ja_JP")).with_session(Said::parse("LANG=de_DE").unwrap());
        assert_eq!(list_text(l.program_languages()), "ja_JP");
    }

    /// A program object's `SET LANGUAGE=`: its texts, and not the region.
    #[test]
    fn a_program_s_own_languages_leave_the_region() {
        let env = |t: &str| t.split(' ').map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>();
        let base = env("PATH=C:\\ LANG=zh_TW LANGUAGE=zh_TW:ja_JP LC_TIME=ja_JP");
        assert_eq!(for_own_languages(base.clone(), &env("LANGUAGE=en_US:ja")), env("PATH=C:\\ LANG=en_US LC_TIME=ja_JP LC_MONETARY=zh_TW LC_NUMERIC=zh_TW"));
        assert_eq!(for_own_languages(base.clone(), &env("LANG=de_DE")), env("PATH=C:\\ LANG=de_DE LC_TIME=ja_JP LC_MONETARY=zh_TW LC_NUMERIC=zh_TW"));
        assert_eq!(for_own_languages(base.clone(), &env("X=1 LC_TIME=de_DE")), base, "no language");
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
        assert_eq!(facts(&locale(&[], "", &[("LANG", "C.UTF-8")])), facts(&us));
        let host = [("LANG", "ja_JP.UTF-8")];
        let ja = locale(&[], "", &host);
        assert_eq!((ja.country, ja.codepage), (81, 932));
        // 1004 is a PM queue's code page only; 1200 is not supported at all.
        for (v, bad) in [(COUNTRY_VAR, "0"), (COUNTRY_VAR, "x"), (COUNTRY_VAR, ""), (CODEPAGE_VAR, "1004"), (CODEPAGE_VAR, "1200"), (LANGUAGE_VAR, "ja_XX"), (TIME_VAR, "?")] {
            assert_eq!(facts(&locale(&[(v, bad)], "", &host)), facts(&ja), "{v}={bad}");
        }
        assert_eq!(facts(&locale(&[], "COUNTRY=abc\nCODEPAGE=0\nSET LANG=\nSET LC_TIME=81\n", &host)), facts(&ja));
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
        let l = locale(&[(NUMBERS_VAR, "de_DE")], "SET LANG=zh_TW\nCOUNTRY=088,X\nCODEPAGE=950\n", &[("LANG", "en_US")]);
        let with = |l: &Os2Locale, country| l.with_session(l.session_in(country));
        let de = with(&l, 49);
        assert_eq!((de.country, de.codepage, de.time.date_fmt, de.money.symbols[0]), (49, 950, 1, "€"));
        assert_eq!(names(&with(&l, 81)), ["zh_TW", "zh_TW", "zh_TW", "ja_JP", "ja_JP", "de_DE"].map(String::from), "the numbers were set alone");
        let odd = with(&l, 999);
        assert_eq!((odd.country, &odd.time, &odd.money), (999, &l.time, &l.money), "an unknown country: only its code, not the host's formats");
        // After a locale of every aspect, a country changes the region's.
        let all = l.with_session(Said::parse("COUNTRY=JP;LANG=ja_JP;LC_TIME=sv_SE").unwrap());
        assert_eq!(names(&with(&all, 33)), ["zh_TW", "zh_TW", "zh_TW", "fr_FR", "fr_FR", "de_DE"].map(|n| n.replace("zh_TW", "ja_JP")));
    }

    /// The settings, then the session in CONFIG.SYS's place, then the host.
    #[test]
    fn a_session_s_locale_stands_for_config_sys() {
        let set = locale(&[(COUNTRY_VAR, "US"), (LANGUAGE_VAR, "en_US")], "COUNTRY=049,X\n", &[]);
        let all = set.with_session(Said::parse("COUNTRY=JP;LANG=ja_JP;LC_TIME=fr_FR").unwrap());
        assert_eq!((names(&all), all.country), (["en_US"; 6].map(String::from), 1), "the settings decide");
        let l = locale(&[(SORTING_VAR, "sv_SE")], "SET LANG=en_GB\nCOUNTRY=001,X\n", &[("LANG", "en_US")]);
        assert_eq!((names(&l), l.country, l.codepage), (["en_GB", "en_GB", "sv_SE", "en_US", "en_US", "en_US"].map(String::from), 1, 850));
        let said = |t: &str| l.with_session(Said::parse(t).unwrap());
        let both = said("LANG=zh_TW;COUNTRY=JP;LC_NUMERIC=de_DE");
        assert_eq!(names(&both), ["zh_TW", "zh_TW", "sv_SE", "ja_JP", "ja_JP", "de_DE"].map(String::from));
        assert_eq!((both.country, both.codepage), (81, 850), "its strings are in the code page it started with");
        // It replaces the one before, whole, and CONFIG.SYS's.
        let next = both.with_session(Said::parse("LANG=fr_FR").unwrap());
        assert_eq!((next.country, next.name(Aspect::Numbers).to_string()), (33, "fr_FR".into()), "as SET LANG= alone in CONFIG.SYS");
        let nothing = both.with_session(Said::default());
        assert_eq!((nothing.name(Aspect::Messages).to_string(), nothing.country), ("en_US".into(), 1), "not CONFIG.SYS's en_GB any more");
        // A country alone keeps the rest of CONFIG.SYS, as far as it can be told.
        let l = locale(&[], "SET LANG=ja_JP\nSET LC_COLLATE=xx_YY\nCOUNTRY=081,X\nCODEPAGE=932\n", &[]);
        assert_eq!(l.session_in(49).to_string(), "COUNTRY=DE;LANG=ja_JP");
        // So does it of the languages: the desktop server takes no other.
        let l = locale(&[], "SET LANG=ja_JP\nSET LANGUAGE=ja_JP:xx_YY:en_US\n", &[]).session_in(49);
        assert_eq!(l.to_string(), "COUNTRY=DE;LANG=ja_JP;LANGUAGE=ja_JP:en_US");
        assert!(Said::parse(&l.to_string()).is_some());
    }

    /// The Workplace Shell's programs take a language chosen while it runs;
    /// what the user set in an environment stays.
    #[test]
    fn a_program_started_apart_has_the_locale_as_it_is_now() {
        let env = |t: &str| t.split(' ').map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>();
        let l = locale(&[], "SET LANG=en_US\nCOUNTRY=049,X\n", &[]);
        let own = env("PATH=C:\\ LANG=en_US.UTF-8 LC_TIME=de_DE LC_MONETARY=de_DE LC_NUMERIC=de_DE");
        let now = l.with_session(Said::parse("COUNTRY=JP;LANG=zh_TW").unwrap());
        assert_eq!(now.for_new_program(own.clone()), env("PATH=C:\\ LANG=zh_TW LC_TIME=ja_JP LC_MONETARY=ja_JP LC_NUMERIC=ja_JP"));
        for kept in ["PATH=C:\\", "LANG=fr_FR", "LANG=en_US LANGUAGE=en_US:ja LC_TIME=de_DE LC_MONETARY=de_DE LC_NUMERIC=de_DE", "LANG=en_US LC_TIME=fr_FR LC_MONETARY=de_DE LC_NUMERIC=de_DE", "LANG=en_US LC_ALL=C"] {
            assert_eq!(now.for_new_program(env(kept)), env(kept), "{kept}");
        }
        // A program that was given fewer languages than its user reads.
        let l = locale(&[], "SET LANG=zh_TW\nSET LANGUAGE=zh_TW:ja_JP\n", &[]);
        let fewer = env("LANG=zh_TW");
        assert_eq!(l.clone().of_program(&fewer).for_new_program(fewer.clone()), fewer);
        let users = env("LANG=zh_TW LANGUAGE=zh_TW:ja_JP");
        assert_eq!(l.of_program(&users).with_session(Said::parse("LANG=en_US").unwrap()).for_new_program(users), env("LANG=en_US"));
    }

    /// Code page 1208 is a run's only when it is what decides.
    #[test]
    fn utf_8_in_config_sys_loses_to_the_settings() {
        assert_eq!(locale(&[], "CODEPAGE=1208\n", &[]).codepage, 1208);
        assert_eq!(locale(&[(CODEPAGE_VAR, "850")], "CODEPAGE=1208\n", &[]).codepage, 850);
    }

    #[test]
    fn country_info_is_laid_out_as_the_structure() {
        let info = locale(&[(COUNTRY_VAR, "DE"), (TIME_VAR, "en_US")], "", &[]).country_info(1252);
        assert_eq!((&info[..12], &info[12..17]), (&[49, 0, 0, 0, 0xE4, 4, 0, 0, 0, 0, 0, 0][..], &[0x80, 0, 0, 0, 0][..]));
        assert_eq!(&info[17..34], b".\0,\0-\0:\0\x03\x02\0\0\0\0\0;\0");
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
