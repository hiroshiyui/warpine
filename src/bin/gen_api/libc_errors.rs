// SPDX-License-Identifier: GPL-3.0-or-later
//! `targets/libc_errors.toml` against the C library itself (ADR-0248): every
//! function of its stable headers is in the list, and every `errno` its
//! source gives too.
#![cfg(test)]

#[path = "../../loader/call_errors.rs"]
mod call_errors;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use call_errors::{numbers, CallErrors, LIBRARY_LIST};

/// The reason in `targets/api_marks.toml` of a header that is the library's.
const LIBRARY_HEADER: &str = "\" = \"stable: the C library\"";

/// `source` without its comments and preprocessor lines.
fn code(source: &str) -> String {
    let mut out = String::new();
    let mut rest = source;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    let mut continued = false;
    out.lines().filter(|l| {
        let directive = continued || l.trim_start().starts_with('#');
        continued = directive && l.ends_with('\\');
        !directive
    }).collect::<Vec<_>>().join("\n")
}

/// The identifier that ends `text`.
fn last_word(text: &str) -> &str {
    let text = text.trim_end();
    text.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("")
}

/// The function whose declaration or definition begins with `line`: in the
/// library's files those begin a line, and nothing else with a parenthesis
/// does.
fn function_of(line: &str) -> Option<&str> {
    if line.starts_with(|c: char| !c.is_ascii_alphabetic() && c != '_') || ["typedef", "extern", "_Static_assert"].iter().any(|w| line.starts_with(w)) { return None; }
    Some(last_word(line.split_once('(')?.0)).filter(|n| !n.is_empty())
}

/// The functions `header` has, but for imports: their errors are those of
/// Warpine's calls.
fn functions(header: &str) -> BTreeSet<String> {
    code(header).lines().filter(|l| !l.contains("OS2_IMPORT(")).filter_map(function_of).map(str::to_string).collect()
}

/// What a line has that gives an error.
const GIVES: [&str; 3] = ["errno = ", "out_error(", "return E"];

/// The names of `errors` that each function of `source` gives.
fn errors_in<'a>(source: &str, errors: &BTreeMap<&'a str, u32>) -> BTreeMap<String, BTreeSet<&'a str>> {
    let (mut found, mut current): (BTreeMap<String, BTreeSet<&str>>, _) = (BTreeMap::new(), String::new());
    for line in code(source).lines() {
        if let Some(name) = function_of(line) { current = name.to_string(); }
        if !GIVES.iter().any(|g| line.contains(g)) { continue; }
        let words = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        for (&error, _) in words.filter_map(|w| errors.get_key_value(w)) { found.entry(current.clone()).or_default().insert(error); }
    }
    found
}

/// What the list and the library say otherwise.
fn differences(list: &CallErrors, headers: &[String], sources: &[String], errno: &str) -> Vec<String> {
    let has: BTreeSet<String> = headers.iter().flat_map(|h| functions(h)).collect();
    let mut wrong: Vec<String> = has.iter().filter(|f| !list.calls.contains_key(f.as_str())).map(|f| format!("{f} is not in the list")).collect();
    wrong.extend(list.calls.keys().filter(|f| !call_errors::is_for_all(f) && !has.contains(**f)).map(|f| format!("{f} is in no header")));
    let errors = numbers(errno);
    for (function, given) in sources.iter().flat_map(|s| errors_in(s, &errors)) {
        for error in given {
            let is_listed = if has.contains(&function) { list.entry(&function, error).is_some_and(|e| e.fate.is_given()) }
                // A part of several functions: one of them has it.
                else { list.calls.keys().any(|f| list.entry(f, error).is_some_and(|e| e.fate.is_given())) };
            if !is_listed { wrong.push(format!("{function} gives {error}, which the list does not have")); }
        }
    }
    wrong
}

/// The list against the SDK in `root`.
pub fn check(root: &Path) -> Result<(), Vec<String>> {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).map_err(|e| vec![format!("{path}: {e}")]);
    let marks = read("targets/api_marks.toml")?;
    let mut headers = Vec::new();
    for header in marks.lines().filter_map(|l| l.strip_prefix('"')?.strip_suffix(LIBRARY_HEADER)) { headers.push(read(&format!("sdk/include/{header}"))?); }
    let mut sources = Vec::new();
    for file in super::marks::files_below(&root.join("sdk/libc")).map_err(|e| vec![e.to_string()])? {
        // The input method engines' part is a library of its own.
        if file.ends_with(".c") && file != "wrpime.c" { sources.push(read(&format!("sdk/libc/{file}"))?); }
    }
    let text = read(LIBRARY_LIST)?;
    let list = CallErrors::parse_library(&text).map_err(|e| vec![e])?;
    let wrong = differences(&list, &headers, &sources, &read("sdk/include/errno.h")?);
    if wrong.is_empty() { Ok(()) } else { Err(wrong) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "#define x(a) \\\n  f(a)\n/* int no(void); */\nextern \"C\" {\ntypedef int (*t)(int);\nint  *f(int a,\n       int (*g)(int));\n\
                          static __inline__ int h(int c) { return k(c); }\nint close(int fd) OS2_IMPORT(tcpip64_close);\n";

    #[test]
    fn a_header_has_its_functions() {
        assert_eq!(functions(HEADER).into_iter().collect::<Vec<_>>(), ["f", "h"]);
    }

    #[test]
    fn each_difference_is_named() {
        let errno = "#define EX 1\n#define EY 2\n#define EZ 3\n";
        let list = CallErrors::parse_library("[f]\nfails = \"0\"\nEX = \"answers: x\"\n[i]\nfails = \"never\"\n").unwrap();
        let source = "/* EZ */\nint *f(int a)\n{\n    errno = EX;\n    if (a) errno = EY;\n}\nstatic void part(void)\n{\n    errno = EX;\n    return EZ;\n    case EX: say(EY);\n}\n";
        assert_eq!(differences(&list, &[HEADER.into()], &[source.into()], errno),
                   ["h is not in the list", "i is in no header", "f gives EY, which the list does not have", "part gives EZ, which the list does not have"]);
    }

    /// ADR-0248: the list has all of the library.
    #[test]
    fn the_list_has_the_library() {
        check(Path::new(".")).unwrap_or_else(|e| panic!("{}", e.join("\n")));
    }
}
