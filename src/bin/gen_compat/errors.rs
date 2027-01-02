// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference manual's lists of the errors the kernel's calls (ADR-0247),
//! Warpine's own, PM's (ADR-0249, 0250), the text console's and the sockets'
//! (ADR-0251), and Unicode's give, made from `targets/call_errors.toml`, and of the C library's
//! (ADR-0248), from `targets/libc_errors.toml`.

#[path = "../../loader/call_errors.rs"]
mod call_errors;

pub use call_errors::{LIBRARY_LIST, LIST};
use call_errors::{Call, CallErrors, Fate, Kind, NEVER_FAILS, is_for_all};

/// What a list's marks in the manual are named after, and whose errors it
/// has.
const LISTS: [(&str, Kind); 7] = [
    ("call-errors", Kind::Kernel),
    ("pm-errors", Kind::Pm),
    ("gpi-errors", Kind::Gpi),
    ("console-errors", Kind::Console),
    ("socket-errors", Kind::Sockets),
    ("we-socket-errors", Kind::WeSockets),
    ("uls-errors", Kind::Uls),
];

/// The marks a list stands between.
fn marks(name: &str) -> (String, String) {
    (format!("<!-- {name}:begin (gen_compat render) -->"), format!("<!-- {name}:end -->"))
}

/// The errors a call gives, those its page does not list in italics.
fn given(call: &Call) -> String {
    let names: Vec<String> = call.errors.iter().filter(|(_, e)| e.fate.is_given()).map(|(name, e)| {
        let name = ["HMERR_DDF_", "PMERR_", "ERROR_", "SOC", "ULS_"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
        if e.fate == Fate::Own { format!("*`{name}`*") } else { format!("`{name}`") }
    }).collect();
    let any = call.any.map(str::to_string);
    let all: Vec<String> = names.into_iter().chain(any).collect();
    if all.is_empty() { "none".into() } else { all.join(", ") }
}

/// The calls of `kind` that give the same errors in one row: there are many.
fn render_alike(list: &CallErrors, kind: Kind) -> String {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for (name, call) in list.calls.iter().filter(|(n, c)| c.kind == kind && !is_for_all(n)) {
        // A call's name in a program, without what the import's begins with.
        let name = ["tcpip64_", "tcpip32_"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
        let (name, errors) = (format!("`{name}`"), given(call));
        match rows.iter_mut().find(|(e, _)| *e == errors) {
            Some((_, names)) => names.push(name),
            None => rows.push((errors, vec![name])),
        }
    }
    if let Some(every) = list.calls.get(kind.every()).filter(|e| !e.errors.is_empty()) { rows.push((given(every), vec!["every call".into()])); }
    let rows: String = rows.iter().map(|(errors, names)| format!("| {} | {errors} |\n", names.join(", "))).collect();
    format!("{HEAD}{rows}")
}

const HEAD: &str = "| Calls | Errors |\n|---|---|\n";

/// A row for each call of the kernel, with the calls like it that have no
/// error of their own.
fn render(list: &CallErrors) -> String {
    let mut out = String::from(HEAD);
    for (name, call) in list.calls.iter().filter(|(n, c)| c.kind == Kind::Kernel && !is_for_all(n)) {
        let (names, errors) = match call.like {
            Some(_) if call.errors.is_empty() => continue,
            Some(like) => (format!("`{name}`"), format!("as `{like}`, and {}", given(call))),
            None => {
                let alike = list.calls.iter().filter(|(_, c)| c.like == Some(*name) && c.errors.is_empty()).map(|(n, _)| *n);
                (std::iter::once(*name).chain(alike).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "), given(call))
            }
        };
        out.push_str(&format!("| {names} | {errors} |\n"));
    }
    if let Some(every) = list.calls.get(Kind::Kernel.every()) { out.push_str(&format!("| every call | {} |\n", given(every))); }
    out
}

/// The name of the list of the C library's functions.
const LIBRARY: &str = "libc-errors";

/// The functions of the C library that can fail, those that do it alike in
/// one row; `sin*` is `sin`, `sinf` and `sinl`.
fn render_library(list: &CallErrors) -> String {
    let mut rows: Vec<((&str, String), Vec<&str>)> = Vec::new();
    for (&name, call) in &list.calls {
        let Some(fails) = call.fails.filter(|f| *f != NEVER_FAILS) else { continue };
        // A list's row has all: what it is like is not looked up.
        let of = call.like.and_then(|l| list.calls.get(l)).map_or_else(Call::default, |l| Call { errors: l.errors.clone(), ..Call::default() });
        let all = Call { errors: of.errors.into_iter().chain(call.errors.iter().map(|(n, e)| (*n, *e))).collect(), ..Call::default() };
        let what = (fails, if all.errors.is_empty() { "as it was".into() } else { given(&all) });
        match rows.iter_mut().find(|(w, _)| *w == what) {
            Some((_, names)) => names.push(name),
            None => rows.push((what, vec![name])),
        }
    }
    let mut out = String::from("| Functions | Returns | `errno` |\n|---|---|---|\n");
    for ((fails, errors), names) in &rows {
        let has = |name: &str, end: &str| names.contains(&format!("{name}{end}").as_str());
        let shown: Vec<String> = names.iter().filter(|n| !["f", "l"].iter().any(|end| n.strip_suffix(end).is_some_and(|of| has(of, "") && has(of, "f") && has(of, "l"))))
            .map(|n| if has(n, "f") && has(n, "l") { format!("`{n}*`") } else { format!("`{n}`") }).collect();
        out.push_str(&format!("| {} | {fails} | {errors} |\n", shown.join(", ")));
    }
    if let Some(every) = list.calls.get(Kind::Library.every()) { out.push_str(&format!("| every function that takes memory or calls OS/2 | | {} |\n", given(every))); }
    out
}

/// `manual` with `table` as its list `name`.
fn with_table(manual: &str, name: &str, table: &str) -> Result<String, String> {
    let (begin, end) = marks(name);
    let (before, rest) = manual.split_once(&begin).ok_or_else(|| format!("the manual has no {begin}"))?;
    let (_, after) = rest.split_once(&end).ok_or_else(|| format!("the manual has no {end}"))?;
    Ok(format!("{before}{begin}\n\n{table}\n{end}{after}"))
}

/// `manual` with its list of the C library's functions made from `text`.
pub fn manual_with_library(text: &str, manual: &str) -> Result<String, String> {
    with_table(manual, LIBRARY, &render_library(&CallErrors::parse_library(text)?))
}

/// `manual` with its lists replaced by those of `text`.
pub fn manual_with_list(text: &str, manual: &str) -> Result<String, String> {
    let list = CallErrors::parse(text)?;
    LISTS.iter().try_fold(manual.to_string(), |manual, &(name, kind)| {
        with_table(&manual, name, &if kind == Kind::Kernel { render(&list) } else { render_alike(&list, kind) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_has_the_calls_that_are_alike() {
        let text = "[every call]\nERROR_E = \"own: e\"\n[A]\nERROR_X = \"answers: x\"\nERROR_Y = \"never: y\"\nERROR_Z = \"own: z\"\n\
                    [B]\nlike = \"A\"\n[C]\nlike = \"A\"\nERROR_W = \"own: w\"\n[D]\n\
                    [every PM call]\nPMERR_E = \"own: e\"\n[P, Q]\nPMERR_X = \"answers: x\"\n[R]\nany = \"its window's\"\n[S]\nPMERR_X = \"answers: other words\"\n\
                    [every GPI call]\nPMERR_G = \"own: g\"\n[U]\nPMERR_X = \"answers: x\"\n\
                    [every console call]\n[K]\nERROR_X = \"answers: x\"\n[every socket call]\n[L]\nSOCEX = \"own: x\"\n\
                    [every WE socket call]\n[tcpip64_l]\nEX = \"own: x\"\n[every ULS call]\nULS_E = \"own: e\"\n[V]\n[W]\nULS_X = \"answers: x\"\n";
        let old: String = LISTS.iter().map(|(name, _)| { let (begin, end) = marks(name); format!("{begin}\nold\n{end}\n") }).collect();
        let new = manual_with_list(text, &format!("top\n{old}end\n")).unwrap();
        assert!(new.starts_with("top\n") && new.ends_with("\nend\n") && !new.contains("old"));
        assert!(new.contains("| `A`, `B` | `X`, *`Z`* |\n| `C` | as `A`, and *`W`* |\n| `D` | none |\n| every call | *`E`* |\n"), "{new}");
        assert!(new.contains("| `P`, `Q`, `S` | `X` |\n| `R` | its window's |\n| every call | *`E`* |\n"), "{new}");
        assert!(new.contains("| `U` | `X` |\n| every call | *`G`* |\n"), "{new}");
        assert!(new.contains("| `K` | `X` |\n\n<") && new.contains("| `L` | *`EX`* |\n\n<") && new.contains("| `l` | *`EX`* |\n\n<"), "{new}");
        assert!(new.contains("| `V` | none |\n| `W` | `X` |\n| every call | *`E`* |\n\n<"), "{new}");
        assert_eq!(manual_with_list(text, &new).unwrap(), new);
        assert!(manual_with_list(text, "no list").is_err());
    }

    /// Of the C library: what fails, in rows, and the three of a function
    /// of mathematics as one.
    #[test]
    fn the_librarys_rows_have_what_a_function_returns() {
        let text = "[every C library function]\nENOMEM = \"answers: m\"\n[f]\nfails = \"NULL\"\nEX = \"answers: x\"\n[g]\nfails = \"EOF\"\nlike = \"f\"\nEY = \"own: y\"\n\
                    [sin, sinf, sinl, ceil]\nfails = \"NaN\"\nEDOM = \"answers: d\"\n[h]\nfails = \"0\"\n[strlen]\nfails = \"never\"\n";
        let (begin, end) = marks(LIBRARY);
        let new = manual_with_library(text, &format!("top\n{begin}old{end}\nend\n")).unwrap();
        assert!(new.ends_with("| Functions | Returns | `errno` |\n|---|---|---|\n| `ceil`, `sin*` | NaN | `EDOM` |\n| `f` | NULL | `EX` |\n| `g` | EOF | `EX`, *`EY`* |\n\
                               | `h` | 0 | as it was |\n| every function that takes memory or calls OS/2 | | `ENOMEM` |\n\n<!-- libc-errors:end -->\nend\n"), "{new}");
        for bad in ["[f]\nEX = \"answers: x\"\n", "[f]\nfails = \"never\"\nEX = \"answers: x\"\n"] { assert!(manual_with_library(bad, &new).is_err(), "{bad}"); }
    }
}
