// SPDX-License-Identifier: GPL-3.0-or-later
//
// gen_locales — make LIBUNI's table of the locales' texts (ADR-0234).
//
// The sources: `src/settings/locale_names.rs` has the languages and the
// territories Warpine knows (ADR-0233), Unicode's CLDR (vendor/cldr, fetched
// by `vendor/setup_cldr.sh`) what days, months, languages and territories
// are called, how a long date is written, and a territory's week, paper and
// currency. From them, src/uls/texts.rs.
//
//   gen_locales check    whether it is what the sources give (exit 1 if not)
//   gen_locales write    write it
//
// A locale CLDR has nothing of its own for is its language's. Chinese is in
// simplified characters but where CLDR writes the traditional ones.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

#[path = "../settings/locale_names.rs"]
#[allow(dead_code)] // Warpine's binary uses the rest.
mod locale_names;
use locale_names::{LANGUAGES, TERRITORIES};

const CLDR: &str = "vendor/cldr";
const TABLE: &str = "src/uls/texts.rs";
const MONTHS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12"];
/// From Monday, as LIBUNI's items number them.
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

type Result<T> = std::result::Result<T, String>;

fn is_there() -> bool { Path::new(CLDR).join("VERSION").exists() }

fn read(path: &str) -> Result<String> { std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}")) }

fn json(path: &str) -> Result<Value> { serde_json::from_str(&read(path)?).map_err(|e| format!("{path}: {e}")) }

/// The value `keys` lead to.
fn at<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Value> {
    keys.iter().try_fold(v, |v, k| v.get(k)).ok_or_else(|| format!("no {}", keys.join("/")))
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a str> {
    at(v, keys)?.as_str().ok_or_else(|| format!("{} is no text", keys.join("/")))
}

fn texts(v: &Value, keys: &[&str]) -> Result<Vec<String>> { keys.iter().map(|k| text(v, &[k]).map(str::to_string)).collect() }

/// What CLDR calls the locale of `language` in `territory`, or of the
/// language alone.
fn cldr_name(language: &str, territory: &str) -> String {
    match (language, territory) {
        (l, "") => l.into(),
        ("zh", "TW") => "zh-Hant".into(),
        ("zh", "HK" | "MO") => format!("zh-Hant-{territory}"),
        ("zh", t) => format!("zh-Hans-{t}"),
        (l, t) => format!("{l}-{t}"),
    }
}

/// One of CLDR's files about locale `name`, below its name.
fn about(name: &str, file: &str) -> Result<Value> {
    let path = format!("{CLDR}/main/{name}/{file}.json");
    Ok(at(&json(&path)?, &["main", name]).map_err(|e| format!("{path}: {e}"))?.clone())
}

/// The texts of a locale: its row but for the name, and the names of
/// languages and territories.
fn locale(name: &str) -> Result<(String, String)> {
    let gregorian = about(name, "ca-gregorian")?;
    let g = at(&gregorian, &["dates", "calendars", "gregorian"])?;
    // Days as they are called alone, not "on Sunday" as in Finnish dates;
    // months that way and as a date has them ("of January" in Polish).
    let list = |kind: &str, width: &str, keys: &[&str]| texts(at(g, &[kind, "stand-alone", width])?, keys);
    let in_date = |width: &str| texts(at(g, &["months", "format", width])?, &MONTHS);
    let posix = about(name, "posix")?;
    let numbers = about(name, "numbers")?;
    let mut row = String::new();
    for (field, value) in [
        ("months", list("months", "wide", &MONTHS)?), ("short_months", list("months", "abbreviated", &MONTHS)?),
        ("months_in_date", in_date("wide")?), ("short_months_in_date", in_date("abbreviated")?),
        ("days", list("days", "wide", &DAYS)?), ("short_days", list("days", "abbreviated", &DAYS)?),
        ("halves", texts(at(g, &["dayPeriods", "format", "abbreviated"])?, &["am", "pm"])?),
        ("yes_no", texts(at(&posix, &["posix", "messages"])?, &["yesstr", "nostr"])?),
        // Finnish has a day's name as it stands alone there (`cccc`), a
        // letter Java and the others do not have.
        ("dates", texts(at(g, &["dateFormats"])?, &["full", "long", "medium"])?.iter().map(|d| d.replace("cccc", "EEEE")).collect()),
    ] {
        write!(row, " {field}: {value:?},").expect("a String");
    }
    write!(row, " percent: {:?},", text(&numbers, &["numbers", "percentFormats-numberSystem-latn", "standard"])?).expect("a String");

    let (languages, territories) = (about(name, "languages")?, about(name, "territories")?);
    let languages = texts(at(&languages, &["localeDisplayNames", "languages"])?, LANGUAGES)?;
    let of = at(&territories, &["localeDisplayNames", "territories"])?;
    let territories = TERRITORIES.iter().map(|(_, t, _)| match *t {
        // As people say, not "SAR China".
        "HK" | "MO" => text(of, &[&format!("{t}-alt-short")]),
        t => text(of, &[t]),
    }.map(str::to_string)).collect::<Result<Vec<_>>>()?;
    Ok((row, format!("Names {{ languages: {languages:?}, territories: {territories:?} }}")))
}

/// The currency a territory pays with: what it took up last and has not
/// given up.
fn currency(data: &Value, territory: &str) -> Result<String> {
    let of = at(data, &["supplemental", "currencyData", "region", territory])?.as_array().ok_or("no list of currencies")?;
    of.iter().filter_map(Value::as_object).flatten()
        .filter(|(_, use_)| use_.get("_to").is_none() && use_.get("_tender").is_none())
        .max_by_key(|(_, use_)| use_.get("_from").and_then(Value::as_str).unwrap_or(""))
        .map(|(code, _)| code.clone()).ok_or_else(|| format!("{territory} has no currency"))
}

fn table() -> Result<String> {
    let mut out = String::from("// SPDX-License-Identifier: GPL-3.0-or-later AND Unicode-3.0\n//! What the languages and territories Warpine knows call things (ADR-0234).\n//!\n//! Made by `gen_locales write` from Unicode's CLDR ");
    let version = read(&format!("{CLDR}/VERSION"))?;
    writeln!(out, "{}. Do not edit.\n//!\n//! Its notice:\n//!\n//! ```text", version.split(' ').next().unwrap_or("")).expect("a String");
    let licence = read(&format!("{CLDR}/LICENSE"))?;
    let notice = licence.split("SPDX-License-Identifier").next().unwrap_or("").trim_end();
    for line in notice.lines() { writeln!(out, "{}", format!("//! {line}").trim_end()).expect("a String"); }
    out.push_str("//! ```\n\nuse super::locale::{Names, Territory, Texts};\n\n");

    let supplemental = |file: &str| json(&format!("{CLDR}/supplemental/{file}.json"));
    let (weeks, measures, codes, money) = (supplemental("weekData")?, supplemental("measurementData")?, supplemental("codeMappings")?, supplemental("currencyData")?);
    // A territory's own value, else the world's.
    let of = |v: &Value, keys: &[&str], t: &str| -> Result<String> {
        let all = at(v, keys)?;
        text(all, &[t]).or_else(|_| text(all, &["001"])).map(str::to_string)
    };
    writeln!(out, "/// By `locale_names::TERRITORIES`.\npub static TERRITORIES: [Territory; {}] = [", TERRITORIES.len()).expect("a String");
    for (_, t, _) in TERRITORIES {
        let first = of(&weeks, &["supplemental", "weekData", "firstDay"], t)?;
        let first = DAYS.iter().position(|d| *d == first).ok_or_else(|| format!("{t}'s week begins with {first}"))?;
        let days: u8 = of(&weeks, &["supplemental", "weekData", "minDays"], t)?.parse().map_err(|e| format!("{t}'s first week: {e}"))?;
        let metric = of(&measures, &["supplemental", "measurementData", "measurementSystem"], t)? != "US";
        let a4 = of(&measures, &["supplemental", "measurementData", "paperSize"], t)? == "A4";
        writeln!(out, "    Territory {{ alpha3: {:?}, currency: {:?}, first_day: {first}, days_of_first_week: {days}, is_metric: {metric}, has_a4: {a4} }},",
                 text(&codes, &["supplemental", "codeMappings", t, "_alpha3"])?, currency(&money, t)?).expect("a String");
    }
    out.push_str("];\n\n");

    // Several locales share their names.
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    let mut rows = Vec::new();
    for language in LANGUAGES {
        let own = locale(cldr_name(language, "").as_str()).map_err(|e| format!("{language}: {e}"))?;
        for t in std::iter::once("").chain(TERRITORIES.iter().map(|(_, t, _)| *t)) {
            let name = cldr_name(language, t);
            let texts = if t.is_empty() { own.clone() }
                else if !Path::new(&format!("{CLDR}/main/{name}")).exists() { continue }
                else { locale(&name).map_err(|e| format!("{name}: {e}"))? };
            if !t.is_empty() && texts == own { continue; }
            let n = names.len();
            let n = *names.entry(texts.1).or_insert(n);
            rows.push(format!("    Texts {{ language: {language:?}, territory: {t:?},{} names: &NAMES[{n}] }},\n", texts.0));
        }
    }
    writeln!(out, "/// A language's, by its name alone, then those its territories write otherwise.\npub static TEXTS: [Texts; {}] = [\n{}];\n", rows.len(), rows.concat()).expect("a String");
    let mut names: Vec<_> = names.into_iter().map(|(text, n)| (n, text)).collect();
    names.sort();
    writeln!(out, "static NAMES: [Names; {}] = [", names.len()).expect("a String");
    for (_, text) in names { writeln!(out, "    {text},").expect("a String"); }
    out.push_str("];\n");
    Ok(out)
}

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if !matches!(mode.as_str(), "check" | "write") {
        eprintln!("usage: gen_locales check|write");
        return ExitCode::from(2);
    }
    if !is_there() && mode == "check" {
        println!("gen_locales: skipped, no {CLDR} (vendor/setup_cldr.sh)");
        return ExitCode::SUCCESS;
    }
    let done = table().and_then(|table| match mode.as_str() {
        "write" => std::fs::write(TABLE, table).map_err(|e| format!("{TABLE}: {e}")),
        _ if read(TABLE)? != table => Err(format!("{TABLE} is not what CLDR gives: gen_locales write")),
        _ => Ok(()),
    });
    match done {
        Ok(()) => { println!("✓  {TABLE} follows locale_names.rs and CLDR"); ExitCode::SUCCESS }
        Err(e) => { eprintln!("gen_locales: {e}"); ExitCode::FAILURE }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The committed table is what the sources give; where CLDR was not
    /// fetched there is nothing to compare.
    #[test]
    fn the_table_is_current() {
        if is_there() { assert!(table().unwrap() == read(TABLE).unwrap(), "{TABLE}: cargo run --bin gen_locales -- write"); }
    }

    #[test]
    fn the_currency_is_the_one_in_use() {
        let data = serde_json::json!({"supplemental": {"currencyData": {"region": {
            "HR": [{"EUR": {"_from": "2023-01-01"}}, {"HRK": {"_from": "1994-05-30", "_to": "2023-01-14"}}],
            "CH": [{"CHF": {"_from": "1799-03-17"}}, {"CHE": {"_tender": "false"}}],
            "XX": [{"OLD": {"_from": "1990-01-01", "_to": "1991-01-01"}}]}}}});
        assert_eq!(["HR", "CH"].map(|t| currency(&data, t).unwrap()), ["EUR", "CHF"]);
        assert!(currency(&data, "XX").is_err());
        assert!(currency(&data, "YY").is_err());
    }

    #[test]
    fn chinese_has_its_script() {
        assert_eq!([("zh", ""), ("zh", "TW"), ("zh", "HK"), ("zh", "SG"), ("de", "AT")].map(|(l, t)| cldr_name(l, t)), ["zh", "zh-Hant", "zh-Hant-HK", "zh-Hans-SG", "de-AT"]);
    }
}
