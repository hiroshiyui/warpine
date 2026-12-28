// SPDX-License-Identifier: GPL-3.0-or-later
//! What programs may count on (ADR-0243): the marks of
//! `targets/api_marks.toml`, stable, provisional, private or retired, for the
//! compatibility report. `gen_api` includes this file too (`#[path]`) and
//! checks the marks against `targets/os2api.def` and the SDK's headers.

/// The file, as built in.
pub const MARKS: &str = include_str!("../../targets/api_marks.toml");

/// The table of the headers' marks. But for it and [`CONSTANTS`] every
/// table is a module's.
#[cfg_attr(not(test), allow(dead_code))]
pub const HEADERS: &str = "headers";

/// The table of constants with another mark than their header. Only
/// `gen_api` asks for it.
#[allow(dead_code)]
pub const CONSTANTS: &str = "constants";

/// The key of a module's own mark.
const MODULE_MARK: &str = "mark";

/// What a call or header promises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark { Stable, Provisional, Private,
                /// A call that ended (ADR-0246): its ordinal stays taken, and it
                /// answers a program built with it with an error.
                Retired }

impl Mark {
    /// Its word in the file, the report and the manual.
    pub fn word(self) -> &'static str {
        match self { Mark::Stable => "stable", Mark::Provisional => "provisional", Mark::Private => "private", Mark::Retired => "retired" }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Mark::Stable, Mark::Provisional, Mark::Private, Mark::Retired].into_iter().find(|m| m.word() == word)
    }
}

/// One line of a table: a call or header with its mark and the reason
/// (empty when the line gives none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> { pub name: &'a str, pub mark: Mark, pub why: &'a str }

/// A module, or the headers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table<'a> {
    pub name: &'a str,
    /// The mark of what no entry names; none for the headers.
    pub mark: Option<Mark>,
    pub entries: Vec<Entry<'a>>,
}

impl<'a> Table<'a> {
    /// The mark of call `name` and the reason, empty for the module's own.
    pub fn of(&self, name: &str) -> Option<(Mark, &'a str)> {
        match self.entries.iter().find(|e| e.name == name) {
            Some(e) => Some((e.mark, e.why)),
            None => self.mark.map(|m| (m, "")),
        }
    }
}

/// Read the marks: `[TABLE]`, then `name = "mark"` or `name = "mark: reason"`
/// a line, a name in quotes or not. An error names its line.
pub fn parse(text: &str) -> Result<Vec<Table<'_>>, String> {
    let mut tables: Vec<Table> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let bad = |what: &str| format!("line {}: {what}: {line}", n + 1);
        if line.is_empty() || line.starts_with('#') { continue; }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.strip_suffix(']').ok_or_else(|| bad("no closing bracket"))?;
            if tables.iter().any(|t| t.name == name) { return Err(bad("a table twice")); }
            tables.push(Table { name, mark: None, entries: Vec::new() });
            continue;
        }
        let table = tables.last_mut().ok_or_else(|| bad("before the first table"))?;
        let (name, value) = line.split_once(" = ").ok_or_else(|| bad("not name = \"mark\""))?;
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| bad("a value not in quotes"))?;
        let (word, why) = value.split_once(": ").unwrap_or((value, ""));
        let mark = Mark::from_word(word).ok_or_else(|| bad("no such mark"))?;
        let name = match name.strip_prefix('"') {
            Some(rest) => rest.strip_suffix('"').ok_or_else(|| bad("a name without its second quote"))?,
            None => name,
        };
        if name.contains('"') { return Err(bad("a quote in a name")); }
        if name == MODULE_MARK {
            if !why.is_empty() { return Err(bad("a module's mark takes no reason")); }
            if table.mark.replace(mark).is_some() { return Err(bad("a mark twice")); }
        } else {
            if table.entries.iter().any(|e| e.name == name) { return Err(bad("a name twice")); }
            table.entries.push(Entry { name, mark, why });
        }
    }
    Ok(tables)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_has_its_own_mark_or_its_modules() {
        let tables = parse("# note\n[A]\nmark = \"stable\"\nFoo = \"provisional: a stub\"\n\n[headers]\n\"a/b.h\" = \"private\"\n").unwrap();
        assert_eq!(tables[0].of("Foo"), Some((Mark::Provisional, "a stub")));
        assert_eq!(tables[0].of("Bar"), Some((Mark::Stable, "")));
        assert_eq!((tables[1].name, tables[1].of("a/b.h"), tables[1].of("c.h")), (HEADERS, Some((Mark::Private, "")), None));
    }

    #[test]
    fn a_wrong_line_is_named() {
        for (text, says) in [("Foo = \"stable\"", "line 1: before"), ("[A\n", "line 1: no closing"), ("[A]\n[A]", "line 2: a table twice"),
                             ("[A]\nmark = \"steady\"", "line 2: no such mark"), ("[A]\nmark = stable", "line 2: a value"), ("[A]\nmark", "line 2: not name"),
                             ("[A]\n\"B = \"stable\"", "line 2: a name without"), ("[A]\nB\" = \"stable\"", "line 2: a quote in"), ("[A]\nmark = \"stable: x\"", "line 2: a module's mark takes"),
                             ("[A]\nmark = \"stable\"\nmark = \"private\"", "line 3: a mark twice"), ("[A]\nB = \"stable\"\nB = \"stable\"", "line 3: a name twice")] {
            let e = parse(text).unwrap_err();
            assert!(e.starts_with(says), "{text:?}: {e}");
        }
    }

    #[test]
    fn the_real_file_reads() { assert!(parse(MARKS).unwrap().len() > 30); }
}
