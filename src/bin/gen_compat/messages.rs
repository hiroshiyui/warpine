// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference manual's tables of PM's messages and styles (ADR-0249),
//! made from `targets/pm_messages.toml`, and the checks of that list.

use std::collections::{BTreeMap, BTreeSet};

/// The list.
pub const LIST: &str = "targets/pm_messages.toml";
/// Where the tables stand in the manual.
const BEGIN: &str = "<!-- pm-messages:begin (gen_compat render) -->";
const END: &str = "<!-- pm-messages:end -->";
/// What the names of the SDK's headers begin with that have to be listed.
/// A chapter gone through adds its own.
const LISTED: [&str; 4] = ["PL_", "WM_", "CS_", "WS_"];

/// What becomes of a message or style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// As its page says, kept by the test named.
    Stable,
    /// It works, and may change.
    Provisional,
    /// Not sent, or not acted on.
    Missing,
    /// Warpine's own, on no page.
    Own,
    /// Not gone through yet.
    Open,
}

impl Fate {
    const ALL: [(Fate, &str); 5] = [(Fate::Stable, "stable"), (Fate::Provisional, "provisional"), (Fate::Missing, "missing"),
                                    (Fate::Own, "own"), (Fate::Open, "open")];
    fn word(self) -> &'static str { Fate::ALL.iter().find(|(f, _)| *f == self).map_or("", |(_, w)| w) }
}

/// A line of the list.
#[derive(Debug, PartialEq)]
struct Line<'a> { names: Vec<&'a str>, fate: Fate, test: Option<&'a str>, text: &'a str }

/// The chapters and their lines, in the file's order.
fn parse(text: &str) -> Result<Vec<(&str, Vec<Line<'_>>)>, String> {
    let mut chapters: Vec<(&str, Vec<Line>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let bad = |what: &str| format!("{LIST}:{}: {what}: {line}", n + 1);
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((names, value)) = line.split_once(" = ") else {
            let name = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')).ok_or_else(|| bad("neither a chapter nor NAME = \"…\""))?;
            chapters.push((name, Vec::new()));
            continue;
        };
        let names: Vec<&str> = names.trim_start_matches('[').trim_end_matches(']').split(", ").collect();
        if let Some(twice) = names.iter().find(|n| !seen.insert(**n)) { return Err(bad(&format!("{twice} twice"))); }
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| bad("a value not in quotes"))?;
        let (fate, text) = value.split_once(": ").filter(|(_, t)| !t.trim().is_empty()).ok_or_else(|| bad("no text"))?;
        let (word, test) = match fate.split_once(" (") {
            Some((word, test)) => (word, Some(test.strip_suffix(')').ok_or_else(|| bad("no closing parenthesis"))?)),
            None => (fate, None),
        };
        let fate = Fate::ALL.iter().find(|(_, w)| *w == word).ok_or_else(|| bad("no such fate"))?.0;
        if fate == Fate::Stable && test.is_none() { return Err(bad("stable, and no test holds it")); }
        if test.is_some() && !matches!(fate, Fate::Stable | Fate::Provisional) { return Err(bad("a test of what is not there")); }
        chapters.last_mut().ok_or_else(|| bad("before the first chapter"))?.1.push(Line { names, fate, test, text });
    }
    Ok(chapters)
}

/// What is wrong with the list: a test that `sources` (the tests' and
/// Warpine's own) do not have, a name of `headers` that is not in it, and
/// one that is, though a program cannot name it.
pub fn problems(text: &str, headers: &[String], sources: &[String]) -> Result<Vec<String>, String> {
    let chapters = parse(text)?;
    let lines = || chapters.iter().flat_map(|(_, lines)| lines);
    let named: BTreeMap<&str, Fate> = lines().flat_map(|l| l.names.iter().map(|n| (*n, l.fate))).collect();
    let defined: BTreeSet<&str> = headers.iter().flat_map(|h| h.lines())
        .filter_map(|l| l.strip_prefix("#define ")?.split_whitespace().next())
        .filter(|n| LISTED.iter().any(|p| n.starts_with(p))).collect();
    let tests = lines().filter_map(|l| l.test).collect::<BTreeSet<_>>().into_iter()
        .filter(|t| !sources.iter().any(|s| s.contains(&format!("fn {t}("))))
        .map(|t| format!("{LIST} names the test {t}, which is not there"));
    let unlisted = defined.iter().filter(|n| !named.contains_key(*n)).map(|n| format!("{LIST} does not have {n} of the SDK's headers"));
    let unnamed = named.iter().filter(|(n, fate)| **fate != Fate::Missing && !defined.contains(*n) && LISTED.iter().any(|p| n.starts_with(p)))
        .map(|(n, _)| format!("{LIST} has {n}, which the SDK's headers do not"));
    Ok(tests.chain(unlisted).chain(unnamed).collect())
}

/// `manual` with its tables replaced by those of `text`: the chapters of
/// PM's documentation that are gone through.
pub fn manual_with_list(text: &str, manual: &str) -> Result<String, String> {
    let (before, rest) = manual.split_once(BEGIN).ok_or_else(|| format!("the manual has no {BEGIN}"))?;
    let (_, after) = rest.split_once(END).ok_or_else(|| format!("the manual has no {END}"))?;
    let mut out = String::new();
    for (chapter, lines) in parse(text)? {
        let rows: String = lines.iter().filter(|l| !matches!(l.fate, Fate::Own | Fate::Open)).map(|l| {
            let names: Vec<String> = l.names.iter().map(|n| format!("`{n}`")).collect();
            format!("| {} | {} | {} |\n", names.join(", "), l.fate.word(), l.text)
        }).collect();
        if rows.is_empty() { continue; }
        out.push_str(&format!("**{chapter}**\n\n| Names | | What |\n|---|---|---|\n{rows}\n"));
    }
    Ok(format!("{before}{BEGIN}\n\n{out}{END}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# words\n[Messages]\nWM_A = \"stable (holds_a): sent\"\n[WM_B, WM_C] = \"provisional: posted\"\nWM_D = \"missing: not sent\"\n\
                        [Later]\nWM_E = \"open: of later\"\n";

    #[test]
    fn the_tables_have_the_chapters_gone_through() {
        let manual = format!("top\n{BEGIN}\nold\n{END}\nend\n");
        let new = manual_with_list(TEXT, &manual).unwrap();
        assert!(new.contains("**Messages**\n\n| Names | | What |\n|---|---|---|\n| `WM_A` | stable | sent |\n| `WM_B`, `WM_C` | provisional | posted |\n\
                              | `WM_D` | missing | not sent |\n\n<!--"), "{new}");
        assert!(!new.contains("old") && !new.contains("WM_E") && !new.contains("Later"), "{new}");
        assert_eq!(manual_with_list(TEXT, &new).unwrap(), new);
        assert!(manual_with_list(TEXT, "no table").is_err());
    }

    #[test]
    fn the_list_is_held_to_the_headers_and_the_tests() {
        let headers = ["#define WM_A 1\n#define WM_B 2\n#define WM_C 3\n#define WM_E 5\n#define BM_X 6\n".to_string()];
        let sources = ["    fn holds_a() {".to_string()];
        assert_eq!(problems(TEXT, &headers, &sources), Ok(vec![]));
        assert_eq!(problems(TEXT, &headers, &[]).unwrap().len(), 1, "the test is gone");
        let more = ["#define WM_A 1\n#define WM_C 3\n#define WM_E 5\n#define WM_F 6\n".to_string()];
        let wrong = problems(TEXT, &more, &sources).unwrap();
        assert!(wrong.len() == 2 && wrong[0].contains("WM_F") && wrong[1].contains("WM_B"), "{wrong:?}");
        for bad in ["WM_A = \"stable (t): x\"", "[C]\nWM_A = \"stable: x\"", "[C]\nWM_A = \"missing (t): x\"", "[C]\nWM_A = \"gone: x\"",
                    "[C]\nWM_A = \"own: x\"\nWM_A = \"own: x\"", "[C]\nWM_A = \"own: \"", "[C]\nWM_A"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
