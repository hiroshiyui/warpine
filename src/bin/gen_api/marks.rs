// SPDX-License-Identifier: GPL-3.0-or-later
//! The marks of calls and headers (ADR-0243): `targets/api_marks.toml`
//! checked against the calls and the SDK's headers, and the manual's list
//! made from it.

#[path = "../../loader/api_marks.rs"]
mod api_marks;

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{fs, io};

use api_marks::{parse, Entry, Mark, Table, HEADERS, MARKS};

/// The document with the list, and the comments the list stands between.
pub const MANUAL: &str = "doc/reference_manual.md";
const BEGIN: &str = "<!-- api-marks:begin (gen_api gen-marks) -->\n";
const END: &str = "<!-- api-marks:end -->";

/// Warpine's own header, and how it names the private calls it declares.
const WARPINE_HEADER: &str = "os2/warpine.h";
const PRIVATE_NOTE: &str = "Private (ADR-0243): ";

/// Whether a line of the headers' table is about `header`: its path, a
/// folder (`c++/`), or the beginning of names (`som*`).
fn covers(name: &str, header: &str) -> bool {
    match name.strip_suffix('*') {
        Some(start) => header.starts_with(start),
        None if name.ends_with('/') => header.starts_with(name),
        None => name == header,
    }
}

/// Every file below `dir`, by its path from there.
fn files_below(dir: &Path) -> io::Result<Vec<String>> {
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

/// What is wrong with the marks, given the calls (module, name), the
/// headers' paths and Warpine's own header.
fn problems(tables: &[Table], calls: &[(&str, &str)], headers: &[String], warpine_h: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    for module in calls.iter().map(|c| c.0).collect::<BTreeSet<_>>() {
        if !tables.iter().any(|t| t.name == module && t.mark.is_some()) { wrong.push(format!("module {module} has no mark")); }
    }
    for table in tables.iter().filter(|t| t.name != HEADERS) {
        if !calls.iter().any(|c| c.0 == table.name) { wrong.push(format!("[{}] is no module", table.name)); }
        for e in &table.entries {
            if !calls.contains(&(table.name, e.name)) { wrong.push(format!("[{}] {}: no such call", table.name, e.name)); }
            if e.why.is_empty() { wrong.push(format!("[{}] {}: no reason", table.name, e.name)); }
        }
    }
    let marked: &[Entry] = tables.iter().find(|t| t.name == HEADERS).map_or(&[], |t| &t.entries);
    for h in headers {
        match marked.iter().filter(|e| covers(e.name, h)).count() {
            1 => {}
            0 => wrong.push(format!("header {h} has no mark")),
            n => wrong.push(format!("header {h} has {n} marks")),
        }
    }
    for e in marked {
        if !headers.iter().any(|h| covers(e.name, h)) { wrong.push(format!("[{HEADERS}] {}: no such header", e.name)); }
    }
    // The header tells its reader which calls are not for them.
    let private: BTreeSet<String> = tables.iter().filter(|t| t.name != HEADERS).flat_map(|t| &t.entries)
        .filter(|e| e.mark == Mark::Private && warpine_h.contains(&format!("APIENTRY {}(", e.name))).map(|e| e.name.to_owned()).collect();
    let named = named_private(warpine_h);
    for name in private.symmetric_difference(&named) {
        let what = if private.contains(name) { "is private, which its comment does not say" } else { "is called private, which it is not" };
        wrong.push(format!("{WARPINE_HEADER}: {name} {what} (\"{PRIVATE_NOTE}{name}.\")"));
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
    let mut counts = [0usize; 3];
    for table in tables.iter().filter(|t| t.name != HEADERS) {
        let of_module: Vec<&str> = calls.iter().filter(|c| c.0 == table.name).map(|c| c.1).collect();
        for (mark, _) in of_module.iter().filter_map(|name| table.of(name)) { counts[mark as usize] += 1; }
        let mark = table.mark.map_or("", Mark::word);
        writeln!(out, "| {} | {} | {mark} | {} |", table.name, of_module.len(), by_reason(&table.entries)).unwrap();
    }
    let [stable, provisional, private] = counts.map(grouped);
    writeln!(out, "\nIn all {} calls: {stable} stable, {provisional} provisional, {private} private.\n", grouped(calls.len())).unwrap();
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
    let headers = files_below(include).map_err(|e| one(format!("{}: {e}", include.display())))?;
    let read = |p: &Path| fs::read_to_string(p).map_err(|e| one(format!("{}: {e}", p.display())));
    let wrong = problems(&tables, calls, &headers, &read(&include.join(WARPINE_HEADER))?);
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
                        [headers]\n\"os2.h\" = \"stable\"\n\"som*\" = \"provisional: SOM\"\n\"GL/\" = \"provisional: OpenGL\"\n";
    const HEADER: &str = "/* X. Private (ADR-0243):\n */\n/* Private (ADR-0243): WrpX. */\nAPIRET APIENTRY WrpX(VOID);\n";

    fn headers(names: &[&str]) -> Vec<String> { names.iter().map(|n| n.to_string()).collect() }

    #[test]
    fn whole_marks_have_no_problems() {
        assert_eq!(problems(&parse(FILE).unwrap(), CALLS, &headers(&["os2.h", "som.h", "somobj.idl", "GL/gl.h"]), HEADER), Vec::<String>::new());
    }

    /// Each mistake is named: a module, call or header too many or too few,
    /// no reason, and a header that hides or invents a private call.
    #[test]
    fn each_mistake_is_named() {
        let all = headers(&["os2.h", "som.h", "GL/gl.h"]);
        let find = |file: &str, calls: &[(&str, &str)], headers: &[String], header: &str, says: &str| {
            let found = problems(&parse(file).unwrap(), calls, headers, header);
            assert_eq!(found.len(), 1, "{says}: {found:?}");
            assert!(found[0].contains(says), "{says}: {found:?}");
        };
        find(FILE, &[CALLS, &[("B", "New")]].concat(), &all, HEADER, "module B has no mark");
        find(&format!("[Z]\nmark = \"stable\"\n{FILE}"), CALLS, &all, HEADER, "[Z] is no module");
        find(FILE, &[("A", "Bar"), ("W", "WrpX")], &all, HEADER, "Foo: no such call");
        find(&FILE.replace(": a stub", ""), CALLS, &all, HEADER, "Foo: no reason");
        find(FILE, CALLS, &[all.clone(), headers(&["new.h"])].concat(), HEADER, "header new.h has no mark");
        find(&format!("{FILE}\"som.h\" = \"stable\"\n"), CALLS, &all, HEADER, "header som.h has 2 marks");
        find(FILE, CALLS, &headers(&["os2.h", "GL/gl.h"]), HEADER, "som*: no such header");
        find(FILE, CALLS, &all, "APIRET APIENTRY WrpX(VOID);", "WrpX is private, which its comment does not say");
        find(FILE, CALLS, &all, &format!("{HEADER}/* Private (ADR-0243): WrpY. */"), "WrpY is called private");
    }

    #[test]
    fn the_list_counts_each_call_by_its_own_mark() {
        let list = render(&parse(FILE).unwrap(), CALLS);
        assert!(list.contains("| A | 2 | stable | **provisional**, a stub: `Foo` |"), "{list}");
        assert!(list.contains("In all 3 calls: 1 stable, 1 provisional, 1 private."), "{list}");
        assert!(list.contains("- **provisional**, SOM: `som*`"), "{list}");
        assert_eq!(with_list(&format!("x\n{BEGIN}old\n{END}\ny"), "new\n").unwrap(), format!("x\n{BEGIN}\nnew\n{END}\ny"));
        assert!(with_list("x", "new").is_err());
    }
}
