// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference manual's list of the errors the kernel's calls give
//! (ADR-0247), made from `targets/call_errors.toml`.

#[path = "../../loader/call_errors.rs"]
mod call_errors;

pub use call_errors::LIST;
use call_errors::{Call, CallErrors, EVERY_CALL, Fate};

const BEGIN: &str = "<!-- call-errors:begin (gen_compat render) -->";
const END: &str = "<!-- call-errors:end -->";

/// The errors a call gives, those its page does not list in italics.
fn given(call: &Call) -> String {
    let names: Vec<String> = call.errors.iter().filter(|(_, e)| e.fate.is_given()).map(|(name, e)| {
        let name = name.trim_start_matches("ERROR_");
        if e.fate == Fate::Own { format!("*`{name}`*") } else { format!("`{name}`") }
    }).collect();
    if names.is_empty() { "none".into() } else { names.join(", ") }
}

/// A row for each call, with the calls like it that have no error of their own.
fn render(list: &CallErrors) -> String {
    let mut out = String::from("| Calls | Errors |\n|---|---|\n");
    for (name, call) in list.calls.iter().filter(|(n, _)| **n != EVERY_CALL) {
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
    if let Some(every) = list.calls.get(EVERY_CALL) { out.push_str(&format!("| every call | {} |\n", given(every))); }
    out
}

/// `manual` with its list replaced by the one of `text`.
pub fn manual_with_list(text: &str, manual: &str) -> Result<String, String> {
    let list = CallErrors::parse(text)?;
    let (before, rest) = manual.split_once(BEGIN).ok_or_else(|| format!("the manual has no {BEGIN}"))?;
    let (_, after) = rest.split_once(END).ok_or_else(|| format!("the manual has no {END}"))?;
    Ok(format!("{before}{BEGIN}\n\n{}\n{END}{after}", render(&list)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_has_the_calls_that_are_alike() {
        let text = "[every call]\nERROR_E = \"own: e\"\n[A]\nERROR_X = \"answers: x\"\nERROR_Y = \"never: y\"\nERROR_Z = \"own: z\"\n\
                    [B]\nlike = \"A\"\n[C]\nlike = \"A\"\nERROR_W = \"own: w\"\n[D]\n";
        let new = manual_with_list(text, &format!("top\n{BEGIN}\nold\n{END}\nend\n")).unwrap();
        assert!(new.starts_with("top\n") && new.ends_with("\nend\n") && !new.contains("old"));
        assert!(new.contains("| `A`, `B` | `X`, *`Z`* |\n| `C` | as `A`, and *`W`* |\n| `D` | none |\n| every call | *`E`* |\n"), "{new}");
        assert_eq!(manual_with_list(text, &new).unwrap(), new);
        assert!(manual_with_list(text, "no list").is_err());
    }
}
