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
const LISTED: [&str; 61] = [
    "PL_", "WM_", "CS_", "WS_",
    "BM_", "BN_", "BS_", "BDS_", "SM_", "SS_", "EM_", "EN_", "ES_", "LM_", "LN_", "LS_", "CBM_", "CBN_", "CBS_",
    "MM_", "MS_", "MIS_", "MIA_", "MLM_", "MLN_", "MLS_", "SBM_", "SBS_", "SB_",
    "SPBM_", "SPBN_", "SPBS_", "SPBQ_", "TBM_", "FDM_", "FNTM_", "FDS_", "FNTS_", "DLGC_",
    "CM_", "CN_", "CCS_", "CV_", "CA_", "CFA_", "CRA_", "BKM_", "BKN_", "BKS_", "SLM_", "SLN_", "SLS_",
    "CSM_", "CSN_", "CSS_", "VM_", "VN_", "VS_", "VIA_", "DM_", "HM_",
];
/// Names that begin so and are GPI's: the mixes of colours, the flag of a
/// bit map to be made, the character modes and the drawing modes; and what
/// HM_DISPLAY_HELP's parameters mean, with the number the HM_ ones count from.
const NOT_LISTED: [&str; 17] = ["HM_MSG_BASE", "HM_RESOURCEID", "HM_PANELNAME", "DM_ERROR", "DM_DRAW", "DM_RETAIN", "DM_DRAWANDRETAIN", "CM_MODE1", "CM_MODE2", "CM_MODE3", "BM_DEFAULT", "BM_OR", "BM_OVERPAINT", "BM_LEAVEALONE", "BM_SRCTRANSPARENT", "BM_DESTTRANSPARENT", "CBM_INIT"];

/// What becomes of a message or style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// As its page says, kept by the test named.
    Stable,
    /// It works, and may change.
    Provisional,
    /// Not sent, or not acted on.
    Missing,
    /// As missing, and that is final: the text says why.
    Never,
    /// Warpine's own, on no page.
    Own,
    /// Not gone through yet.
    Open,
}

impl Fate {
    const ALL: [(Fate, &str); 6] = [(Fate::Stable, "stable"), (Fate::Provisional, "provisional"), (Fate::Missing, "missing"), (Fate::Never, "never"),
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
        if test.is_some() && !matches!(fate, Fate::Stable | Fate::Provisional | Fate::Never) { return Err(bad("a test of what is not there")); }
        chapters.last_mut().ok_or_else(|| bad("before the first chapter"))?.1.push(Line { names, fate, test, text });
    }
    Ok(chapters)
}

/// Whether `text` has `name` as a word of its own.
fn says(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(i, _)| !text[..i].ends_with(part) && !text[i + name.len()..].starts_with(part))
}

/// Rust or C `text` without its comments: a name in one is no test of it.
pub fn without_comments(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(i) = rest.find(['/', '"', '\'']) {
        let (before, at) = rest.split_at(i);
        out.push_str(before);
        let skipped = |end: &str, past: usize| at.find(end).map_or(at.len(), |n| n + past);
        let (kept, len) = if at.starts_with("//") { ("", skipped("\n", 0)) }
            else if at.starts_with("/*") { (" ", skipped("*/", 2)) }
            else if let Some(quote) = ["'\"'", "'\\\"'"].into_iter().find(|q| at.starts_with(*q)) { (quote, quote.len()) }
            else if let Some(string) = at.strip_prefix('"') {
                let mut escaped = false;
                let end = string.find(|c| { let ends = c == '"' && !escaped; escaped = c == '\\' && !escaped; ends });
                let len = end.map_or(at.len(), |n| n + 2);
                (&at[..len], len)
            } else { (&at[..1], 1) };
        out.push_str(kept);
        rest = &at[len..];
    }
    out + rest
}

/// The test `name` in `sources`: from its `fn` to the next test. (Modules
/// shared by path have it more than once.)
fn test_text(sources: &[String], name: &str) -> Option<String> {
    let head = format!("fn {name}(");
    let bodies: Vec<&str> = sources.iter().filter_map(|s| s.split_once(&head)).map(|(_, rest)| rest.split("#[test]").next().unwrap_or(rest)).collect();
    if bodies.is_empty() { None } else { Some(bodies.concat()) }
}

/// The names the test of `line` does not show: neither it nor a program it
/// runs (`programs`: a sample's folder and its sources), named in it or in
/// its own name, has them.
fn not_shown<'a>(line: &Line<'a>, sources: &[String], programs: &[(String, String)]) -> Vec<&'a str> {
    let Some(test) = line.test else { return Vec::new() };
    let Some(text) = test_text(sources, test) else { return Vec::new() };
    let run: Vec<&str> = programs.iter().filter(|(p, _)| says(&text, p) || test.contains(&format!("_{p}_"))).map(|(_, t)| t.as_str()).collect();
    line.names.iter().copied().filter(|n| !says(&text, n) && !run.iter().any(|t| says(t, n))).collect()
}

/// What is wrong with the list: a test that `sources` (the tests' and
/// Warpine's own) do not have, or that has nothing of what it is to hold
/// (nor has a sample of `programs` it runs), a name of `headers` that is
/// not in the list, and one that is, though a program cannot name it.
pub fn problems(text: &str, headers: &[String], sources: &[String], programs: &[(String, String)]) -> Result<Vec<String>, String> {
    let chapters = parse(text)?;
    let lines = || chapters.iter().flat_map(|(_, lines)| lines);
    let named: BTreeMap<&str, Fate> = lines().flat_map(|l| l.names.iter().map(|n| (*n, l.fate))).collect();
    let defined: BTreeSet<&str> = headers.iter().flat_map(|h| h.lines())
        .filter_map(|l| l.strip_prefix("#define ")?.split_whitespace().next())
        .filter(|n| LISTED.iter().any(|p| n.starts_with(p)) && !NOT_LISTED.contains(n)).collect();
    let tests = lines().filter_map(|l| l.test).collect::<BTreeSet<_>>().into_iter()
        .filter(|t| test_text(sources, t).is_none())
        .map(|t| format!("{LIST} names the test {t}, which is not there"));
    let unheld = lines().flat_map(|l| not_shown(l, sources, programs).into_iter().map(|n| {
        format!("{LIST}: the test {} has nothing of {n}", l.test.unwrap_or_default())
    }));
    let unlisted = defined.iter().filter(|n| !named.contains_key(*n)).map(|n| format!("{LIST} does not have {n} of the SDK's headers"));
    let unnamed = named.iter().filter(|(n, fate)| !matches!(fate, Fate::Missing | Fate::Never) && !defined.contains(*n) && LISTED.iter().any(|p| n.starts_with(p)))
        .map(|(n, _)| format!("{LIST} has {n}, which the SDK's headers do not"));
    Ok(tests.chain(unheld).chain(unlisted).chain(unnamed).collect())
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

    const TEXT: &str = "# words\n[Messages]\nWM_A = \"stable (holds_a): sent\"\n[WM_B, WM_C] = \"provisional: posted\"\nWM_D = \"missing: not sent\"\nWM_G = \"never: a program sends it\"\n\
                        [Later]\nWM_E = \"open: of later\"\n";

    #[test]
    fn the_tables_have_the_chapters_gone_through() {
        let manual = format!("top\n{BEGIN}\nold\n{END}\nend\n");
        let new = manual_with_list(TEXT, &manual).unwrap();
        assert!(new.contains("**Messages**\n\n| Names | | What |\n|---|---|---|\n| `WM_A` | stable | sent |\n| `WM_B`, `WM_C` | provisional | posted |\n\
                              | `WM_D` | missing | not sent |\n| `WM_G` | never | a program sends it |\n\n<!--"), "{new}");
        assert!(!new.contains("old") && !new.contains("WM_E") && !new.contains("Later"), "{new}");
        assert_eq!(manual_with_list(TEXT, &new).unwrap(), new);
        assert!(manual_with_list(TEXT, "no table").is_err());
    }

    #[test]
    fn comments_hold_no_message() {
        let text = "a // WM_A \"\n\"http://WM_B\\\" // c\" /* WM_C\n */ '\"' '/' b / 2 // end";
        assert_eq!(without_comments(text), "a \n\"http://WM_B\\\" // c\"   '\"' '/' b / 2 ");
    }

    #[test]
    fn the_list_is_held_to_the_headers_and_the_tests() {
        let headers = ["#define WM_A 1\n#define WM_B 2\n#define WM_C 3\n#define WM_E 5\n#define BM_OR 2\n#define OD_X 6\n".to_string()];
        let sources = ["    fn holds_a() { send(WM_A);\n#[test]\n fn other() { WM_B }".to_string()];
        assert_eq!(problems(TEXT, &headers, &sources, &[]), Ok(vec![]));
        assert_eq!(problems(TEXT, &headers, &[], &[]).unwrap().len(), 1, "the test is gone");
        let more = ["#define WM_A 1\n#define WM_C 3\n#define WM_E 5\n#define WM_F 6\n".to_string()];
        let wrong = problems(TEXT, &more, &sources, &[]).unwrap();
        assert!(wrong.len() == 2 && wrong[0].contains("WM_F") && wrong[1].contains("WM_B"), "{wrong:?}");
        // A test that shows the name itself, or runs a program that does.
        let run = |test: &str, sample: &str| {
            let program = [("a_test".to_string(), sample.to_string())];
            problems(TEXT, &headers, &[test.to_string()], &program).unwrap().len()
        };
        assert_eq!(run("fn holds_a() { WM_AB }\n#[test]\nfn b() { WM_A }", ""), 1, "another name, another test");
        assert_eq!((run("fn holds_a() { run(\"a_test/a_test.exe\") }", "WM_A"), run("fn holds_a() {}", "WM_A")), (0, 1));
        for bad in ["WM_A = \"stable (t): x\"", "[C]\nWM_A = \"stable: x\"", "[C]\nWM_A = \"missing (t): x\"", "[C]\nWM_A = \"gone: x\"",
                    "[C]\nWM_A = \"own: x\"\nWM_A = \"own: x\"", "[C]\nWM_A = \"own: \"", "[C]\nWM_A"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
