// SPDX-License-Identifier: GPL-3.0-or-later
//! Names of locales (`ja_JP`) and of regions (`JP`, or OS/2's country code
//! 81), as the settings, CONFIG.SYS and the host's variables have them
//! (ADR-0233). Pure, so the fuzz target `host_settings` reads it through
//! `#[path]`.
//!
//! The country codes are OS/2's, mostly the international dialling code
//! (88 for Taiwan, 42 for the Czech Republic and Slovakia): common
//! knowledge of COUNTRY.SYS's numbering, not checked against an IBM source.

/// The longest name read; a longer text is none.
const MAX_NAME: usize = 64;
/// The largest country code (three digits in `COUNTRY=nnn`).
pub const MAX_COUNTRY: u32 = 999;

/// The territories Warpine knows: country code, ISO 3166 code, and the
/// language its formats are named after. The first of a code is the one the
/// code alone means.
pub const TERRITORIES: &[(u32, &str, &str)] = &[
    (1, "US", "en"), (2, "CA", "en"),
    (3, "MX", "es"), (3, "AR", "es"), (3, "CL", "es"), (3, "CO", "es"), (3, "PE", "es"), (3, "VE", "es"),
    (7, "RU", "ru"), (7, "KZ", "kk"), (30, "GR", "el"), (31, "NL", "nl"), (32, "BE", "nl"), (33, "FR", "fr"),
    (34, "ES", "es"), (36, "HU", "hu"),
    (38, "HR", "hr"), (38, "SI", "sl"), (38, "RS", "sr"), (38, "BA", "bs"), (38, "MK", "mk"),
    (39, "IT", "it"), (40, "RO", "ro"), (41, "CH", "de"), (42, "CZ", "cs"), (42, "SK", "sk"), (43, "AT", "de"),
    (44, "GB", "en"), (44, "IE", "en"), (45, "DK", "da"), (46, "SE", "sv"), (47, "NO", "nb"), (48, "PL", "pl"),
    (49, "DE", "de"), (55, "BR", "pt"), (61, "AU", "en"), (64, "NZ", "en"), (81, "JP", "ja"), (82, "KR", "ko"),
    (86, "CN", "zh"), (86, "SG", "en"), (88, "TW", "zh"), (90, "TR", "tr"), (91, "IN", "en"),
    (351, "PT", "pt"), (354, "IS", "is"), (358, "FI", "fi"), (359, "BG", "bg"), (375, "BY", "be"), (380, "UA", "uk"),
    (852, "HK", "zh"), (853, "MO", "zh"),
];

/// The languages Warpine has texts in (`uls/texts.rs`).
pub const LANGUAGES: &[&str] = &[
    "be", "bg", "bs", "cs", "da", "de", "el", "en", "es", "fi", "fr", "hr", "hu", "is", "it", "ja", "kk", "ko", "mk", "nb", "nl", "nn", "no",
    "pl", "pt", "ro", "ru", "sk", "sl", "sr", "sv", "tr", "uk", "zh",
];

/// Other languages whose speakers have formats of their own in a territory.
pub const ALSO_SPOKEN: &[(&str, &str)] = &[("fr", "CA"), ("fr", "BE"), ("fr", "CH"), ("it", "CH"), ("zh", "SG"), ("ru", "KZ"),
                                       ("sv", "FI"), ("nn", "NO"), ("no", "NO")];

/// The territory of a language named without one, where it is not the first
/// of [`TERRITORIES`] that speaks it.
const MAIN_TERRITORY: &[(&str, &str)] = &[("es", "ES"), ("pt", "PT"), ("de", "DE"), ("no", "NO"), ("nn", "NO")];

/// A locale's name: a language, and mostly a territory. Both empty is the
/// C or POSIX locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleName {
    language: String,
    territory: String,
}

impl LocaleName {
    /// The name `text` gives: `ja_JP`, `ja_JP.UTF-8`, `ja`, `zh-Hant-TW`,
    /// `C`, in either case. A script is taken for Chinese without a
    /// territory, and else left out, as is a code set or a modifier.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_NAME || !text.is_ascii() { return None; }
        let name = text.split(['.', '@']).next().unwrap_or("");
        if ["C", "POSIX"].iter().any(|n| n.eq_ignore_ascii_case(name)) { return Some(Self::default()); }
        let letters = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
        let mut parts = name.split(['_', '-']);
        let language = parts.next().filter(|l| (2..=3).contains(&l.len()) && letters(l))?.to_ascii_lowercase();
        let mut next = parts.next();
        let script = next.filter(|s| s.len() == 4 && letters(s));
        if script.is_some() { next = parts.next(); }
        let territory = match (next, script) {
            (Some(t), _) if t.len() == 2 && letters(t) => t.to_ascii_uppercase(),
            (Some(_), _) => return None,
            (None, Some(s)) if language == "zh" => if s.eq_ignore_ascii_case("Hant") { "TW" } else { "CN" }.to_string(),
            (None, _) => String::new(),
        };
        if parts.next().is_some() { return None; }
        Some(Self { language, territory })
    }

    /// Whether a reader of this one reads `other`: the same language, and
    /// for Chinese the same script.
    pub fn is_read_as(&self, other: &Self) -> bool {
        let of = |n: &Self| { let n = n.full(); let traditional = n.is_traditional(); (n.language, traditional) };
        of(self) == of(other)
    }

    /// Written in Traditional Chinese.
    fn is_traditional(&self) -> bool { self.language == "zh" && matches!(self.territory.as_str(), "TW" | "HK" | "MO") }

    /// The names under which a text for its reader may be kept, best first
    /// (ADR-0236 decision 3): `en_GB`, `en`, `en_US`. Chinese alone is
    /// Simplified Chinese's, so `zh_HK` goes on to `zh_TW` only.
    pub fn stand_ins(&self) -> Vec<Self> {
        let own = self.full();
        let alone = Self { language: own.language.clone(), territory: String::new() };
        let others = if own.is_traditional() { vec![Self { territory: "TW".into(), ..own.clone() }] } else { vec![alone.clone(), alone.full()] };
        let mut names = vec![own];
        for n in others { if !names.contains(&n) { names.push(n); } }
        names
    }

    pub fn language(&self) -> &str { &self.language }
    pub fn territory(&self) -> &str { &self.territory }

    /// Whether it is one a setting takes: its territory, if it has one, is
    /// known here, so that a typing mistake is told.
    pub fn is_known(&self) -> bool {
        self.territory.is_empty() || Region::of_territory(&self.territory).is_some()
    }

    /// With the territory its language is mostly spoken in, if it has none:
    /// `ja` is `ja_JP`. The C locale is the United States', as OS/2's
    /// default is.
    pub fn full(&self) -> Self {
        if self.language.is_empty() { return Self { language: "en".into(), territory: "US".into() }; }
        if !self.territory.is_empty() { return self.clone(); }
        let territory = MAIN_TERRITORY.iter().find(|(l, _)| *l == self.language).map(|(_, t)| *t)
            .or_else(|| TERRITORIES.iter().find(|(_, _, l)| *l == self.language).map(|(_, t, _)| *t));
        Self { language: self.language.clone(), territory: territory.unwrap_or("").into() }
    }

    /// Its territory's country code; its language's for a territory Warpine
    /// does not know (Germany's for `de_LU`), else the United States'.
    pub fn country(&self) -> u32 {
        Region::of_territory(&self.in_table().territory).map_or(1, |r| r.country)
    }

    /// Itself, or its language where that is mostly spoken when Warpine does
    /// not know its territory.
    pub fn in_table(&self) -> Self {
        let full = self.full();
        if full.is_known() { return full; }
        let main = Self { territory: String::new(), ..full.clone() }.full();
        if main.territory.is_empty() { full } else { main }
    }

    /// Whose numbers and money it has: a language's of its territory. One
    /// not spoken there (`en_DK`) has the territory's own.
    pub fn in_its_territory(&self) -> Self {
        let name = self.in_table();
        Region::of_territory(&name.territory).and_then(|r| r.locale(&name.language)).unwrap_or(name)
    }
}

impl std::fmt::Display for LocaleName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.language.as_str(), self.territory.as_str()) {
            ("", _) => f.write_str("C"),
            (l, "") => f.write_str(l),
            (l, t) => write!(f, "{l}_{t}"),
        }
    }
}

/// A region: OS/2's country.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Its country code.
    pub country: u32,
    /// Its ISO 3166 code; `None` for a code Warpine has no formats for.
    pub territory: Option<&'static str>,
}

impl Region {
    /// The region country code `country` means.
    pub fn of_country(country: u32) -> Option<Self> {
        (1..=MAX_COUNTRY).contains(&country)
            .then(|| Self { country, territory: TERRITORIES.iter().find(|(c, ..)| *c == country).map(|(_, t, _)| *t) })
    }

    /// The region ISO 3166 calls `territory`, if Warpine knows it.
    pub fn of_territory(territory: &str) -> Option<Self> {
        TERRITORIES.iter().find(|(_, t, _)| t.eq_ignore_ascii_case(territory)).map(|&(country, t, _)| Self { country, territory: Some(t) })
    }

    /// The region `text` names: a country code or two letters.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if !text.is_empty() && text.len() <= 3 && text.bytes().all(|b| b.is_ascii_digit()) { return Self::of_country(text.parse().ok()?); }
        Self::of_territory(text)
    }

    /// The locale its formats are named after, for a user of `language`:
    /// in that language where it is spoken there (`fr_CH`), else in the
    /// region's own (`ja_JP` for a reader of Chinese).
    pub fn locale(&self, language: &str) -> Option<LocaleName> {
        let territory = self.territory?;
        let own = TERRITORIES.iter().find(|(_, t, _)| *t == territory).map(|(.., l)| *l)?;
        let spoken = ALSO_SPOKEN.contains(&(language, territory));
        Some(LocaleName { language: if spoken { language } else { own }.into(), territory: territory.into() })
    }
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
    pub fn is_regional(self) -> bool { matches!(self, Self::Time | Self::Money | Self::Numbers) }
}

/// The longest text of [`Said::parse`].
pub const MAX_SAID: usize = 256;

/// The most languages of a list.
pub const MAX_LANGUAGES: usize = 8;

/// The languages of `text`, a list as in gettext's `LANGUAGE`: names, best
/// first, a `:` between two. One that is no locale's name is passed over,
/// as is one named before.
pub fn languages(text: &str) -> Vec<LocaleName> {
    let mut list = Vec::new();
    for name in text.split(':').filter_map(LocaleName::parse) {
        if list.len() < MAX_LANGUAGES && !list.contains(&name) { list.push(name); }
    }
    list
}

/// As [`languages`], for a list somebody typed: `None` when a part of it is
/// unknown.
pub fn known_languages(text: &str) -> Option<Vec<LocaleName>> {
    let names: Option<Vec<_>> = text.split(':').map(|t| LocaleName::parse(t).filter(LocaleName::is_known)).collect();
    names.filter(|n| n.len() <= MAX_LANGUAGES)?;
    Some(languages(text))
}

/// A list as `LANGUAGE` has it.
pub fn list_text(names: &[LocaleName]) -> String {
    names.iter().map(LocaleName::to_string).collect::<Vec<_>>().join(":")
}

/// Those of `offered`, a list as [`languages`] reads it, that a reader of
/// `wanted` reads, in the reader's order: each language's best name first,
/// then others of the language.
pub fn offered_for<'a>(wanted: &[LocaleName], offered: &'a str) -> Vec<&'a str> {
    let offered: Vec<(&str, LocaleName)> = offered.split(':').filter_map(|t| Some((t.trim(), LocaleName::parse(t)?))).collect();
    let mut out: Vec<&str> = Vec::new();
    for want in wanted {
        let names = want.stand_ins();
        let mut read: Vec<_> = offered.iter().filter(|(_, n)| want.is_read_as(n)).collect();
        read.sort_by_key(|(_, n)| names.iter().position(|s| s == n).unwrap_or(names.len()));
        for (text, _) in read { if !out.contains(text) { out.push(text); } }
    }
    out
}

/// The names of the translations of a program whose own texts are in `own`
/// to look for, best first, for a reader of `wanted`: none after its own
/// language, which needs none (ADR-0236 decision 3).
pub fn translations_for(wanted: &[LocaleName], own: &LocaleName) -> Vec<LocaleName> {
    let mut out: Vec<LocaleName> = Vec::new();
    for want in wanted {
        for name in want.stand_ins() {
            if name.full() == own.full() { return out; }
            if !out.contains(&name) { out.push(name); }
        }
        if want.is_read_as(own) { break; }
    }
    out
}

/// What one source says about the locale: Warpine's settings, CONFIG.SYS,
/// the session (`WrpSetSessionLocale`) or the host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// The aspects set alone, by [`Aspect`].
    pub own: [Option<LocaleName>; 6],
    /// The language, where it is a choice apart from the region.
    pub language: Option<LocaleName>,
    /// The languages of texts, best first (`LANGUAGE`, ADR-0236).
    pub list: Vec<LocaleName>,
    pub region: Option<Region>,
    /// `LANG`: what is said about nothing else.
    pub rest: Option<LocaleName>,
    /// A code page Warpine has.
    pub codepage: Option<u32>,
}

impl Said {
    /// What the text of `WrpSetSessionLocale` says: `COUNTRY=`, `LANG=` and
    /// `LC_...=` as in CONFIG.SYS, a `;` between two. `None` when a name or
    /// a value is unknown, so that nobody hears half of it.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_SAID { return None; }
        let mut said = Self::default();
        for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let (name, value) = part.split_once('=')?;
            let locale = || LocaleName::parse(value).filter(LocaleName::is_known);
            match name.trim() {
                "COUNTRY" => said.region = Some(Region::parse(value)?),
                "LANGUAGE" => said.list = known_languages(value)?,
                "LANG" => said.rest = Some(locale()?),
                name => said.own[Aspect::ALL.iter().position(|a| a.category() == name)?] = Some(locale()?),
            }
        }
        Some(said)
    }

    /// POSIX's variables, as `var` finds them: an empty one is none, and
    /// one that is no locale's name is passed over (a host may have locales
    /// of its own making).
    pub fn by_variables(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let name = |v: &str| var(v).filter(|t| !t.is_empty()).and_then(|t| LocaleName::parse(&t));
        let all = name("LC_ALL");
        Self { own: Aspect::ALL.map(|a| all.clone().or_else(|| name(a.category()))), rest: name("LANG"),
               list: var("LANGUAGE").map(|t| languages(&t)).unwrap_or_default(), ..Self::default() }
    }

    /// The host's variables. As gettext has it, `LANGUAGE` comes before
    /// every other one for messages, unless their locale is C or none.
    pub fn by_host(var: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut said = Self::by_variables(var);
        let list = std::mem::take(&mut said.list);
        if said.name(Aspect::Messages, "").is_some_and(|n| n != LocaleName::default()) { said.list = list; }
        if let Some(first) = said.list.first() { said.own[Aspect::Messages as usize] = Some(first.clone()); }
        said
    }

    /// The languages of texts, best first: the messages' own, then the
    /// list's others. Empty when nothing is said about either.
    pub fn languages(&self) -> Vec<LocaleName> {
        let mut all: Vec<LocaleName> = Vec::new();
        for n in self.name(Aspect::Messages, "").iter().chain(&self.list).map(LocaleName::full) {
            if all.len() < MAX_LANGUAGES && !all.contains(&n) { all.push(n); }
        }
        all
    }

    /// The locale of `aspect`, if this says any. A region's is named in
    /// `language` where that is spoken there.
    pub fn name(&self, aspect: Aspect, language: &str) -> Option<LocaleName> {
        self.own[aspect as usize].clone()
            .or_else(|| if aspect.is_regional() { self.region?.locale(language) } else { self.language.clone() })
            .or_else(|| self.rest.clone())
            .or_else(|| self.list.first().filter(|_| aspect == Aspect::Messages).cloned())
    }
}

/// As [`Said::parse`] reads it (the session says neither a language apart
/// from `LANG` nor a code page).
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        if let Some(r) = self.region { parts.push(r.territory.map_or_else(|| format!("COUNTRY={}", r.country), |t| format!("COUNTRY={t}"))); }
        if let Some(l) = &self.rest { parts.push(format!("LANG={l}")); }
        if !self.list.is_empty() { parts.push(format!("LANGUAGE={}", list_text(&self.list))); }
        for a in Aspect::ALL {
            if let Some(l) = &self.own[a as usize] { parts.push(format!("{}={l}", a.category())); }
        }
        f.write_str(&parts.join(";"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> String { LocaleName::parse(text).map_or("-".into(), |n| n.to_string()) }

    #[test]
    fn every_language_of_a_territory_has_texts() {
        assert!(LANGUAGES.is_sorted());
        for l in TERRITORIES.iter().map(|(.., l)| l).chain(ALSO_SPOKEN.iter().map(|(l, _)| l)) { assert!(LANGUAGES.contains(l), "{l}"); }
        for l in LANGUAGES { assert!(LocaleName::parse(l).expect("a name").full().is_known() , "{l}"); }
    }

    #[test]
    fn names_are_read_in_the_forms_people_write() {
        for (text, want) in [("ja_JP.UTF-8", "ja_JP"), ("JA_jp", "ja_JP"), ("de_DE@euro", "de_DE"), ("fr-CH", "fr_CH"), ("ja", "ja"),
                             ("zh-Hant-TW", "zh_TW"), ("zh-Hant", "zh_TW"), ("zh_Hans", "zh_CN"), ("sr-Latn-RS", "sr_RS"), ("sr_Latn", "sr"),
                             ("C", "C"), ("c.utf8", "C"), ("POSIX", "C"), (" en_US ", "en_US"), ("eo", "eo")] {
            assert_eq!(name(text), want, "{text}");
        }
        for bad in ["", "j", "japan", "ja_", "ja_J", "ja_JPN", "ja_JP_x", "81", "ja_81", "_JP", "ja=JP", "日本", "zh-Hant-TW-u-rg-jpzzzz", &"a".repeat(80)] {
            assert_eq!(name(bad), "-", "{bad}");
        }
        assert!(LocaleName::parse("ja_JP").unwrap().is_known() && LocaleName::parse("eo").unwrap().is_known());
        assert!(!LocaleName::parse("ja_XX").unwrap().is_known());
    }

    #[test]
    fn a_name_the_table_lacks_is_its_language_s_or_its_territory_s() {
        let of = |t: &str| { let n = LocaleName::parse(t).unwrap(); (n.in_its_territory().to_string(), n.country()) };
        for (t, own, country) in [("ja_JP", "ja_JP", 81), ("de_LU", "de_DE", 49), ("fr_LU", "fr_FR", 33), ("es_US", "en_US", 1), ("en_DK", "da_DK", 45),
                                  ("fr_CH", "fr_CH", 41), ("de", "de_DE", 49), ("C", "en_US", 1), ("xx_YY", "xx_YY", 1)] {
            assert_eq!(of(t), (own.into(), country), "{t}");
        }
    }

    /// System Setup's lists (`apps/config/config.c`): every region here and
    /// no other, by the same country code and the same first of a code; and
    /// only languages whose names are read.
    #[test]
    fn system_setup_lists_the_same_regions() {
        let source = include_str!("../../apps/config/config.c");
        let table = |start: &str| source.split(start).nth(1).and_then(|t| t.split("};").next()).expect("the table").to_string();
        let mut listed: Vec<(u32, String, bool)> = table("REGION regions[] = {").split('{').skip(1).map(|row| {
            let f: Vec<&str> = row.split(',').map(str::trim).collect();
            (f[0].parse().unwrap(), f[1].trim_matches('"').to_string(), f[3].starts_with("TRUE"))
        }).collect();
        let mut known: Vec<(u32, String, bool)> = TERRITORIES.iter()
            .map(|(c, t, l)| (*c, format!("{l}_{t}"), Region::of_country(*c).unwrap().territory == Some(t))).collect();
        listed.sort();
        known.sort();
        assert_eq!(listed, known);
        let mut spoken: Vec<(String, String)> = table("also_spoken[] = {").split('{').skip(1)
            .map(|row| { let f: Vec<&str> = row.split('"').collect(); (f[1].into(), f[3].into()) }).collect();
        let mut also: Vec<(String, String)> = ALSO_SPOKEN.iter().map(|(l, t)| (l.to_string(), t.to_string())).collect();
        spoken.sort();
        also.sort();
        assert_eq!(spoken, also);
        let languages = table("LANGUAGE languages[] = {");
        let names: Vec<&str> = languages.split('{').skip(1).map(|row| row.split('"').nth(1).unwrap()).collect();
        assert!(names.len() > 30);
        for n in names {
            let name = LocaleName::parse(n).expect(n);
            assert!(name.is_known() && name.to_string() == n, "{n}");
        }
    }

    #[test]
    fn a_session_s_text_is_read_whole_or_not_at_all() {
        for text in ["", "LANGUAGE=zh_TW:ja:en_US", "COUNTRY=JP;LANG=zh_TW;LANGUAGE=zh_TW:ja_JP", "LANG=zh_TW", "COUNTRY=JP;LANG=zh_TW;LC_COLLATE=ja_JP;LC_NUMERIC=de_DE", "COUNTRY=999", "COUNTRY=AR", "LANG=C"] {
            assert_eq!(Said::parse(text).expect(text).to_string(), text);
        }
        assert_eq!(Said::parse(" COUNTRY = 081 ; LANG=zh-Hant-TW;").unwrap().to_string(), "COUNTRY=JP;LANG=zh_TW");
        for bad in ["LANG", "LANG=", "LANG=ja_XX", "COUNTRY=0", "LC_ALL=ja_JP", "PATH=C:\\", "COUNTRY=JP;LC_TIME=x", "LANGUAGE=", "LANGUAGE=ja:", "LANGUAGE=ja:xx_YY", "LANGUAGE=a1:b2", "LANGUAGE=ja:ko:en:de:fr:it:es:pt:sv", &format!("LANG=ja{}", ";".repeat(MAX_SAID))] {
            assert_eq!(Said::parse(bad), None, "{bad}");
        }
        // The longest there is fits.
        let list = ["fil_PH"; MAX_LANGUAGES].map(|n| LocaleName::parse(n).unwrap()).to_vec();
        let all = Said { list, own: Aspect::ALL.map(|_| LocaleName::parse("fil_PH")), rest: LocaleName::parse("zh_TW"), region: Region::of_country(999), ..Said::default() };
        assert!(all.to_string().len() <= MAX_SAID);
    }

    #[test]
    fn languages_are_a_list_in_order() {
        let list = |t: &str| list_text(&languages(t));
        assert_eq!(list("zh_TW:ja:en_US"), "zh_TW:ja:en_US");
        assert_eq!(list("zh-Hant:ja_JP.UTF-8:?:zh_TW::en"), "zh_TW:ja_JP:en", "what is no name is passed over, and what was named");
        assert_eq!(list("aa:bb:cc:dd:ee:ff:gg:hh:ii").len(), "aa:bb:cc:dd:ee:ff:gg:hh".len());
        assert_eq!(list(""), "");
    }

    /// gettext's precedence on the host; in CONFIG.SYS and in a program's
    /// environment the messages' locale comes first.
    #[test]
    fn a_source_s_languages_follow_its_message_locale() {
        let var = |vars: &'static str| move |v: &str| vars.split(' ').find_map(|s| s.strip_prefix(v)?.strip_prefix('=')).map(String::from);
        let own = |vars| list_text(&Said::by_variables(&var(vars)).languages());
        let host = |vars| { let s = Said::by_host(&var(vars)); (list_text(&s.languages()), s.name(Aspect::Characters, "").map(|n| n.to_string())) };
        assert_eq!(own("LANG=zh_TW LANGUAGE=zh_TW:ja:en"), "zh_TW:ja_JP:en_US");
        assert_eq!(own("LANG=en_US LANGUAGE=zh_TW:ja_JP"), "en_US:zh_TW:ja_JP", "SET LANG= alone is enough");
        assert_eq!([own("LANGUAGE=ja:en"), own("LANG=ja"), own("LC_TIME=ja"), own("LANG=ja LC_ALL=de LANGUAGE=ja")], ["ja_JP:en_US", "ja_JP", "", "de_DE:ja_JP"]);
        assert_eq!(host("LANG=ja_JP.UTF-8 LANGUAGE=zh_TW:ja"), ("zh_TW:ja_JP".into(), Some("ja_JP".into())));
        assert_eq!(host("LANG=ja_JP LC_ALL=de_DE LANGUAGE=en_GB:en"), ("en_GB:en_US".into(), Some("de_DE".into())));
        assert_eq!(host("LANG=C.UTF-8 LANGUAGE=ja"), ("en_US".into(), Some("C".into())), "none of it in the C locale");
        assert_eq!(host("LANGUAGE=ja"), ("".into(), None));
    }

    #[test]
    fn a_reader_s_texts_may_have_several_names() {
        let names = |t: &str| list_text(&LocaleName::parse(t).unwrap().stand_ins());
        for (t, want) in [("ja", "ja_JP:ja"), ("en_GB", "en_GB:en:en_US"), ("pt_BR", "pt_BR:pt:pt_PT"), ("zh_TW", "zh_TW"), ("zh_HK", "zh_HK:zh_TW"),
                          ("zh", "zh_CN:zh"), ("zh_SG", "zh_SG:zh:zh_CN"), ("C", "en_US:en"), ("eo", "eo")] {
            assert_eq!(names(t), want, "{t}");
        }
        let read = |a: &str, b: &str| LocaleName::parse(a).unwrap().is_read_as(&LocaleName::parse(b).unwrap());
        assert!(read("en_GB", "en") && read("zh_HK", "zh_TW") && read("zh_SG", "zh") && read("C", "en"));
        assert!(!read("zh_TW", "zh") && !read("ja", "zh") && !read("nn", "nb"));
    }

    #[test]
    fn a_program_s_languages_are_put_in_the_reader_s_order() {
        let of = |wanted: &str, offered: &str| offered_for(&languages(wanted), offered).join(":");
        assert_eq!(of("zh_TW:ja_JP:en_US", "en:ja:zh_TW:de"), "zh_TW:ja:en");
        assert_eq!(of("zh_TW:en_GB", "zh:en_US:en-GB:EN"), "en-GB:EN:en_US", "as they are written, the nearest first");
        assert_eq!((of("ja_JP", "en:de"), of("ja_JP", ""), of("ja", "ja_JP:?: ja_JP ")), ("".into(), "".into(), "ja_JP".into()));
    }

    #[test]
    fn translations_are_looked_for_up_to_the_program_s_own_language() {
        let of = |wanted: &str, own: &str| list_text(&translations_for(&languages(wanted), &LocaleName::parse(own).unwrap()));
        assert_eq!(of("zh_TW:ja_JP:en_US", "en"), "zh_TW:ja_JP:ja");
        assert_eq!(of("zh_TW:ja_JP:en_US", "ja"), "zh_TW");
        assert_eq!(of("zh_TW:ja_JP", "de"), "zh_TW:ja_JP:ja");
        assert_eq!([of("en_US:ja", "en"), of("en_GB:ja", "en"), of("en_GB:ja", "en_AU")], ["", "en_GB", "en_GB:en:en_US"]);
        assert_eq!(of("zh_HK:en", "zh_TW"), "zh_HK");
    }

    #[test]
    fn a_language_alone_is_its_main_territorys() {
        let full = |t: &str| LocaleName::parse(t).unwrap().full().to_string();
        assert_eq!([full("ja"), full("es"), full("pt"), full("de"), full("en"), full("zh"), full("C"), full("eo"), full("fr_CH")],
                   ["ja_JP", "es_ES", "pt_PT", "de_DE", "en_US", "zh_CN", "en_US", "eo", "fr_CH"]);
        let country = |t: &str| LocaleName::parse(t).unwrap().country();
        assert_eq!([country("zh_TW"), country("de_AT"), country("fr"), country("es_AR"), country("eo"), country("C")], [88, 43, 33, 3, 1, 1]);
    }

    #[test]
    fn a_region_is_a_number_or_two_letters() {
        assert_eq!(Region::parse("081"), Region::parse("jp"));
        assert_eq!(Region::parse("42").unwrap().territory, Some("CZ"));
        assert_eq!(Region::parse("SK").unwrap(), Region { country: 42, territory: Some("SK") });
        assert_eq!(Region::parse("999").unwrap(), Region { country: 999, territory: None });
        for bad in ["0", "1000", "", "J", "XX", "-1", "8.1", "JPN"] { assert_eq!(Region::parse(bad), None, "{bad}"); }
        // Every code gives back itself.
        for &(country, t, _) in TERRITORIES {
            assert_eq!(Region::of_territory(t).unwrap().country, country, "{t}");
            assert_eq!(Region::of_country(country).unwrap().locale("").unwrap().country(), country, "{t}");
        }
    }

    #[test]
    fn a_regions_formats_are_in_a_language_spoken_there() {
        let of = |r: &str, l: &str| Region::parse(r).unwrap().locale(l).map(|n| n.to_string());
        assert_eq!(of("JP", "zh").as_deref(), Some("ja_JP"), "a reader of Chinese in Japan");
        assert_eq!((of("CH", "fr").as_deref(), of("CH", "ja").as_deref()), (Some("fr_CH"), Some("de_CH")));
        assert_eq!(of("999", "en"), None);
    }
}
