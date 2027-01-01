// SPDX-License-Identifier: GPL-3.0-or-later
//! The marks of calls and headers (ADR-0243): `targets/api_marks.toml`
//! checked against the calls and the SDK's headers, and the manual's list
//! made from it.

#[path = "../../loader/api_marks.rs"]
pub mod api_marks;

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{fs, io};

use api_marks::{parse, Entry, Mark, Table, CONSTANTS, HEADERS, MARKS};

/// The document with the list, and the comments the list stands between.
pub const MANUAL: &str = "doc/reference_manual.md";
const BEGIN: &str = "<!-- api-marks:begin (gen_api gen-marks) -->\n";
const END: &str = "<!-- api-marks:end -->";

/// How a header names the private calls it declares.
const PRIVATE_NOTE: &str = "Private (ADR-0243): ";

/// The word in a header's reason when some of its calls have another mark
/// than it.
pub const HEADER_MIXED: &str = "mixed";

/// The libraries programs carry inside themselves, with the least their
/// calls must promise (ADR-0243 rule 4).
const CARRIED: [(&str, Mark); 4] = [("sdk/libc", Mark::Stable), ("sdk/libcxx", Mark::Stable), ("sdk/somir", Mark::Provisional), ("sdk/wps", Mark::Provisional)];

/// Whether a line of the headers' table is about `header`: its path, a
/// folder (`c++/`), or the beginning of names (`som*`).
pub fn covers(name: &str, header: &str) -> bool {
    match name.strip_suffix('*') {
        Some(start) => header.starts_with(start),
        None if name.ends_with('/') => header.starts_with(name),
        None => name == header,
    }
}

/// Every file below `dir`, by its path from there.
pub fn files_below(dir: &Path) -> io::Result<Vec<String>> {
    let (mut found, mut left) = (Vec::new(), vec![PathBuf::new()]);
    while let Some(at) = left.pop() {
        for entry in fs::read_dir(dir.join(&at))? {
            let path = at.join(entry?.file_name());
            if dir.join(&path).is_dir() { left.push(path) } else { found.push(path.to_string_lossy().into_owned()) }
        }
    }
    found.sort();
    Ok(found)
}

/// The calls a header's comments name as private: after [`PRIVATE_NOTE`],
/// with commas between them, up to a full stop.
fn named_private(header: &str) -> BTreeSet<String> {
    header.split(PRIVATE_NOTE).skip(1).filter_map(|rest| rest.split_once('.'))
        .flat_map(|(names, _)| names.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|n| !n.is_empty()).map(str::to_owned))
        .collect()
}

/// C source without its comments (a `//` in a string ends its line too).
fn without_comments(source: &str) -> String {
    let (mut out, mut rest) = (String::new(), source);
    while let Some(at) = rest.find("/*").into_iter().chain(rest.find("//")).min() {
        out.push_str(&rest[..at]);
        let end = if rest[at..].starts_with("/*") { rest[at + 2..].find("*/").map(|e| at + 2 + e + 2) } else { rest[at..].find('\n').map(|e| at + e) };
        rest = end.map_or("", |e| &rest[e..]);
        out.push(' ');
    }
    out + rest
}

/// The macro that declares a call of the text console: `(type, Name, …)`.
const PASCAL_API: &str = "OS2_PASCAL_API(";

/// The names in C source with an opening bracket behind them, or named to
/// [`PASCAL_API`]: what it declares or calls.
fn names_called(source: &str) -> BTreeSet<String> {
    let source = without_comments(source);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let by_macro = source.match_indices(PASCAL_API).filter_map(|(at, _)| Some(source[at + PASCAL_API.len()..].split(',').nth(1)?.trim().to_owned()));
    source.match_indices('(').filter_map(|(at, _)| {
        let before = source[..at].trim_end();
        let name = &before[before.rfind(|c| !word(c)).map_or(0, |i| i + 1)..];
        (!name.is_empty()).then(|| name.to_owned())
    }).chain(by_macro).collect()
}

/// A file by its path, and its text.
type Source = (String, String);

/// What is wrong with the marks, given the calls (module, name), the
/// headers and the libraries' sources, each with what it may call at least.
fn problems(tables: &[Table], calls: &[(&str, &str)], headers: &[Source], carried: &[(Mark, Source)]) -> Vec<String> {
    let mark_of = |name: &str| calls.iter().filter(|c| c.1 == name)
        .filter_map(|c| tables.iter().find(|t| t.name == c.0)?.of(name)).map(|m| m.0).min();
    let mut wrong = Vec::new();
    for module in calls.iter().map(|c| c.0).collect::<BTreeSet<_>>() {
        if !tables.iter().any(|t| t.name == module && t.mark.is_some()) { wrong.push(format!("module {module} has no mark")); }
    }
    for table in tables.iter().filter(|t| t.name != HEADERS && t.name != CONSTANTS) {
        if !calls.iter().any(|c| c.0 == table.name) { wrong.push(format!("[{}] is no module", table.name)); }
        for e in &table.entries {
            if !calls.contains(&(table.name, e.name)) { wrong.push(format!("[{}] {}: no such call", table.name, e.name)); }
            if e.why.is_empty() { wrong.push(format!("[{}] {}: no reason", table.name, e.name)); }
            if Some(e.mark) == table.mark { wrong.push(format!("[{}] {}: marked as its module is", table.name, e.name)); }
        }
    }
    let of_headers = tables.iter().find(|t| t.name == HEADERS);
    if of_headers.is_some_and(|t| t.mark.is_some()) { wrong.push(format!("[{HEADERS}] has a mark of its own")); }
    let marked: &[Entry] = of_headers.map_or(&[], |t| &t.entries);
    let mut private = BTreeSet::new();
    for (path, text) in headers {
        let declared: Vec<(String, Mark)> = names_called(text).into_iter().filter_map(|n| mark_of(&n).map(|m| (n, m))).collect();
        for (name, _) in declared.iter().filter(|d| d.1 == Mark::Retired) { wrong.push(format!("header {path} declares {name}, which is retired")); }
        private.extend(declared.iter().filter(|d| d.1 == Mark::Private).map(|d| d.0.clone()));
        let of: Vec<&Entry> = marked.iter().filter(|e| covers(e.name, path)).collect();
        match of[..] {
            [e] => {
                let other: Vec<&str> = declared.iter().filter(|d| d.1 != e.mark).map(|d| d.0.as_str()).collect();
                if !other.is_empty() && !e.why.contains(HEADER_MIXED) { wrong.push(format!("header {path} is {} but not {HEADER_MIXED}: {}", e.mark.word(), other.join(", "))); }
                if other.is_empty() && e.why.contains(HEADER_MIXED) { wrong.push(format!("header {path} is not {HEADER_MIXED}")); }
            }
            [] => wrong.push(format!("header {path} has no mark")),
            _ => wrong.push(format!("header {path} has {} marks", of.len())),
        }
    }
    for (least, (path, text)) in carried {
        for name in names_called(text) {
            if let Some(mark) = mark_of(&name).filter(|m| m > least) {
                wrong.push(format!("{path} calls {name}, which is {}: programs carry it, and it is {}", mark.word(), least.word()));
            }
        }
    }
    for e in marked {
        if !headers.iter().any(|h| covers(e.name, &h.0)) { wrong.push(format!("[{HEADERS}] {}: no such header", e.name)); }
    }
    // The header tells its reader which calls are not for them.
    let named: BTreeSet<String> = headers.iter().flat_map(|h| named_private(&h.1)).collect();
    for name in private.symmetric_difference(&named) {
        let what = if private.contains(name) { "is private, which its comment does not say" } else { "is called private, which it is not" };
        wrong.push(format!("the headers: {name} {what} (\"{PRIVATE_NOTE}{name}.\")"));
    }
    wrong
}

/// `1234` as `1,234`.
fn grouped(n: usize) -> String { if n < 1000 { n.to_string() } else { format!("{},{:03}", n / 1000, n % 1000) } }

/// The names of `entries` by their mark and reason, in the file's order:
/// "**provisional**, a stub: `A`, `B`".
fn by_reason(entries: &[Entry]) -> String {
    let mut groups: Vec<(Mark, &str, Vec<String>)> = Vec::new();
    for e in entries {
        let name = format!("`{}`", e.name);
        match groups.iter_mut().find(|g| (g.0, g.1) == (e.mark, e.why)) {
            Some(g) => g.2.push(name),
            None => groups.push((e.mark, e.why, vec![name])),
        }
    }
    groups.iter().map(|(mark, why, names)| {
        let why = if why.is_empty() { String::new() } else { format!(", {why}") };
        format!("**{}**{why}: {}", mark.word(), names.join(", "))
    }).collect::<Vec<_>>().join("; ")
}

/// The manual's list.
fn render(tables: &[Table], calls: &[(&str, &str)]) -> String {
    let mut out = String::from("| Module | Calls | Mark | But for |\n|---|---:|---|---|\n");
    let mut counts = [0usize; 4];
    for table in tables.iter().filter(|t| t.name != HEADERS && t.name != CONSTANTS) {
        let of_module: Vec<&str> = calls.iter().filter(|c| c.0 == table.name).map(|c| c.1).collect();
        let mut ended = 0;
        for (mark, _) in of_module.iter().filter_map(|name| table.of(name)) {
            counts[mark as usize] += 1;
            ended += usize::from(mark == Mark::Retired);
        }
        let mark = table.mark.map_or("", Mark::word);
        writeln!(out, "| {} | {} | {mark} | {} |", table.name, of_module.len() - ended, by_reason(&table.entries)).unwrap();
    }
    let there = grouped(counts[..Mark::Retired as usize].iter().sum());
    let [stable, provisional, private, retired] = counts.map(grouped);
    writeln!(out, "\nIn all {there} calls: {stable} stable, {provisional} provisional, {private} private. Retired: {retired}.\n").unwrap();
    if let Some(headers) = tables.iter().find(|t| t.name == HEADERS) {
        out.push_str("Headers:\n\n");
        for e in headers.entries.chunk_by(|a, b| (a.mark, a.why) == (b.mark, b.why)) { writeln!(out, "- {}", by_reason(e)).unwrap(); }
        out.push('\n');
    }
    out
}

/// `manual` with `list` between the two comments.
fn with_list(manual: &str, list: &str) -> Result<String, String> {
    let (before, rest) = manual.split_once(BEGIN).ok_or("no api-marks:begin comment")?;
    let (_, after) = rest.split_once(END).ok_or("no api-marks:end comment")?;
    Ok(format!("{before}{BEGIN}\n{list}{END}{after}"))
}

/// `check-marks`, or `gen-marks` with `write`: the summary to print, or
/// what is wrong, a line each.
pub fn run(calls: &[(&str, &str)], include: &Path, manual: &Path, write: bool) -> Result<String, Vec<String>> {
    let one = |e: String| vec![e];
    let tables = parse(MARKS).map_err(|e| one(format!("targets/api_marks.toml: {e}")))?;
    let read = |p: &Path| fs::read_to_string(p).map_err(|e| one(format!("{}: {e}", p.display())));
    let sources = |dir: &Path| -> Result<Vec<Source>, Vec<String>> {
        files_below(dir).map_err(|e| one(format!("{}: {e}", dir.display())))?.into_iter().map(|f| Ok((f.clone(), read(&dir.join(f))?))).collect()
    };
    let headers = sources(include)?;
    let mut carried = Vec::new();
    for (dir, least) in CARRIED {
        carried.extend(sources(Path::new(dir))?.into_iter().map(|(file, text)| (least, (format!("{dir}/{file}"), text))));
    }
    let wrong = problems(&tables, calls, &headers, &carried);
    if !wrong.is_empty() { return Err(wrong); }
    let current = read(manual)?;
    let made = with_list(&current, &render(&tables, calls)).map_err(|e| one(format!("{}: {e}", manual.display())))?;
    if write {
        fs::write(manual, &made).map_err(|e| one(format!("{}: {e}", manual.display())))?;
    } else if made != current {
        return Err(one(format!("the list in {} is stale: cargo run --bin gen_api -- gen-marks", manual.display())));
    }
    Ok(format!("✓  targets/api_marks.toml: a mark for each of {} calls and {} headers", grouped(calls.len()), headers.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALLS: &[(&str, &str)] = &[("A", "Foo"), ("A", "Bar"), ("W", "WrpX")];
    const FILE: &str = "[A]\nmark = \"stable\"\nFoo = \"provisional: a stub\"\n[W]\nmark = \"provisional\"\nWrpX = \"private: the Shell's\"\n\
                        [headers]\n\"os2.h\" = \"stable: mixed, some\"\n\"som*\" = \"provisional: SOM\"\n\"GL/\" = \"provisional: OpenGL\"\n";
    const HEADER: &str = "/* X. Private (ADR-0243):\n */\n/* Private (ADR-0243): WrpX. */\nAPIRET APIENTRY WrpX(VOID);\n";

    fn headers(names: &[&str]) -> Vec<Source> { with(HEADER, names) }

    /// Headers without a call but `os2.h`, which holds `text`.
    fn with(text: &str, names: &[&str]) -> Vec<Source> {
        names.iter().map(|&n| (n.to_owned(), if n == "os2.h" { text.to_owned() } else { String::new() })).collect()
    }

    #[test]
    fn whole_marks_have_no_problems() {
        assert_eq!(problems(&parse(FILE).unwrap(), CALLS, &headers(&["os2.h", "som.h", "somobj.idl", "GL/gl.h"]), &[]), Vec::<String>::new());
    }

    /// Each mistake is named: a module, call or header too many or too few,
    /// no reason, and a header that hides or invents a private call.
    #[test]
    fn each_mistake_is_named() {
        const NAMES: &[&str] = &["os2.h", "som.h", "GL/gl.h"];
        let all = headers(NAMES);
        let find = |file: &str, calls: &[(&str, &str)], headers: &[Source], says: &str| {
            let found = problems(&parse(file).unwrap(), calls, headers, &[]);
            assert_eq!(found.len(), 1, "{says}: {found:?}");
            assert!(found[0].contains(says), "{says}: {found:?}");
        };
        find(FILE, &[CALLS, &[("B", "New")]].concat(), &all, "module B has no mark");
        find(&format!("[Z]\nmark = \"stable\"\n{FILE}"), CALLS, &all, "[Z] is no module");
        find(FILE, &[("A", "Bar"), ("W", "WrpX")], &all, "Foo: no such call");
        find(&FILE.replace(": a stub", ""), CALLS, &all, "Foo: no reason");
        find(FILE, CALLS, &[all.clone(), headers(&["new.h"])].concat(), "header new.h has no mark");
        find(&format!("{FILE}\"som.h\" = \"stable\"\n"), CALLS, &all, "header som.h has 2 marks");
        find(FILE, CALLS, &headers(&["os2.h", "GL/gl.h"]), "som*: no such header");
        find(FILE, CALLS, &with("APIRET APIENTRY WrpX(VOID);", NAMES), "WrpX is private, which its comment does not say");
        find(FILE, CALLS, &with("MRESULT EXPENTRY WrpX( HWND h );", NAMES), "WrpX is private, which its comment does not say");
        find(FILE, CALLS, &with("OS2_PASCAL_API(APIRET16, WrpX, (HKBD h), (ULONG h), (h))", NAMES), "WrpX is private, which its comment does not say");
        find(FILE, CALLS, &with(&format!("{HEADER}/* Private (ADR-0243): WrpY. */"), NAMES), "WrpY is called private");
        find(&FILE.replace("stable: mixed", "stable: not"), CALLS, &all, "header os2.h is stable but not mixed: WrpX");
        find(FILE, CALLS, &with("/* Private (ADR-0243): . */ void Bar(int);", NAMES), "header os2.h is not mixed");
        find(&format!("{FILE}mark = \"stable\"\n"), CALLS, &all, "[headers] has a mark of its own");
        find(&FILE.replace("provisional: a stub", "stable: a stub"), CALLS, &all, "Foo: marked as its module is");
    }

    /// What a library in every program calls promises as much as it does.
    #[test]
    fn a_library_calls_nothing_that_promises_less() {
        let found = |least: Mark, text: &str| problems(&parse(FILE).unwrap(), CALLS, &headers(&["os2.h", "som.h", "GL/gl.h"]), &[(least, ("lib.c".to_owned(), text.to_owned()))]);
        assert_eq!(found(Mark::Stable, "int f(void) { return Bar( 1 ); } /* Foo( ) */ // Foo()\n"), Vec::<String>::new());
        assert_eq!(found(Mark::Stable, "x = Foo( 1 );"), ["lib.c calls Foo, which is provisional: programs carry it, and it is stable"]);
        assert_eq!(found(Mark::Provisional, "x = Foo( 1 );"), Vec::<String>::new());
        assert_eq!(found(Mark::Provisional, "WrpX();").len(), 1);
    }

    #[test]
    fn the_list_counts_each_call_by_its_own_mark() {
        let list = render(&parse(FILE).unwrap(), CALLS);
        assert!(list.contains("| A | 2 | stable | **provisional**, a stub: `Foo` |"), "{list}");
        assert!(list.contains("In all 3 calls: 1 stable, 1 provisional, 1 private. Retired: 0."), "{list}");
        assert!(list.contains("- **provisional**, SOM: `som*`"), "{list}");
        assert_eq!(with_list(&format!("x\n{BEGIN}old\n{END}\ny"), "new\n").unwrap(), format!("x\n{BEGIN}\nnew\n{END}\ny"));
        assert!(with_list("x", "new").is_err());
    }
}
