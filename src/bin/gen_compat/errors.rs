// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference manual's lists of the errors the kernel's calls (ADR-0247),
//! PM's (ADR-0249, 0250), the text console's and the sockets' (ADR-0251)
//! give, made from `targets/call_errors.toml`.

#[path = "../../loader/call_errors.rs"]
mod call_errors;

pub use call_errors::LIST;
use call_errors::{Call, CallErrors, Fate, Kind, is_for_all};

/// What a list's marks in the manual are named after, and whose errors it
/// has.
const LISTS: [(&str, Kind); 6] = [
    ("call-errors", Kind::Kernel),
    ("pm-errors", Kind::Pm),
    ("gpi-errors", Kind::Gpi),
    ("console-errors", Kind::Console),
    ("socket-errors", Kind::Sockets),
    ("we-socket-errors", Kind::WeSockets),
];

/// The marks a list stands between.
fn marks(name: &str) -> (String, String) {
    (format!("<!-- {name}:begin (gen_compat render) -->"), format!("<!-- {name}:end -->"))
}

/// The errors a call gives, those its page does not list in italics.
fn given(call: &Call) -> String {
    let names: Vec<String> = call.errors.iter().filter(|(_, e)| e.fate.is_given()).map(|(name, e)| {
        let name = ["PMERR_", "ERROR_", "SOC"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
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

/// `manual` with its lists replaced by those of `text`.
pub fn manual_with_list(text: &str, manual: &str) -> Result<String, String> {
    let list = CallErrors::parse(text)?;
    LISTS.iter().try_fold(manual.to_string(), |manual, &(name, kind)| {
        let (begin, end) = marks(name);
        let (before, rest) = manual.split_once(&begin).ok_or_else(|| format!("the manual has no {begin}"))?;
        let (_, after) = rest.split_once(&end).ok_or_else(|| format!("the manual has no {end}"))?;
        let table = if kind == Kind::Kernel { render(&list) } else { render_alike(&list, kind) };
        Ok(format!("{before}{begin}\n\n{table}\n{end}{after}"))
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
                    [every WE socket call]\n[tcpip64_l]\nEX = \"own: x\"\n";
        let old: String = LISTS.iter().map(|(name, _)| { let (begin, end) = marks(name); format!("{begin}\nold\n{end}\n") }).collect();
        let new = manual_with_list(text, &format!("top\n{old}end\n")).unwrap();
        assert!(new.starts_with("top\n") && new.ends_with("\nend\n") && !new.contains("old"));
        assert!(new.contains("| `A`, `B` | `X`, *`Z`* |\n| `C` | as `A`, and *`W`* |\n| `D` | none |\n| every call | *`E`* |\n"), "{new}");
        assert!(new.contains("| `P`, `Q`, `S` | `X` |\n| `R` | its window's |\n| every call | *`E`* |\n"), "{new}");
        assert!(new.contains("| `U` | `X` |\n| every call | *`G`* |\n"), "{new}");
        assert!(new.contains("| `K` | `X` |\n\n<") && new.contains("| `L` | *`EX`* |\n\n<") && new.contains("| `l` | *`EX`* |\n\n<"), "{new}");
        assert_eq!(manual_with_list(text, &new).unwrap(), new);
        assert!(manual_with_list(text, "no list").is_err());
    }
}
