// SPDX-License-Identifier: GPL-3.0-or-later
//! What becomes of each public call Warpine does not have (ADR-0245):
//! `targets/missing_calls.toml` read, held against the calls that are
//! missing, and counted for the reference manual.

use std::collections::BTreeMap;

/// The file of the answers.
pub const ANSWERS: &str = "targets/missing_calls.toml";
/// The manual with the list, between [`BEGIN`] and [`END`].
pub const MANUAL: &str = "doc/reference_manual.md";
const BEGIN: &str = "<!-- missing-calls:begin (gen_compat render) -->";
const END: &str = "<!-- missing-calls:end -->";
/// The key of a module's own answer.
const MODULE_ANSWER: &str = "answer";
/// The tables that are no module's: the 16-bit entry points together, and
/// the calls WE programs lack, which a test of `loader/missing.rs` checks.
const FAR16: &str = "16-bit";
const WE: &str = "WE";

/// What becomes of a missing call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Answer { BeforeOne, Later, Never }

impl Answer {
    const ALL: [Answer; 3] = [Answer::BeforeOne, Answer::Later, Answer::Never];
    fn word(self) -> &'static str {
        match self { Answer::BeforeOne => "before 1.0", Answer::Later => "later", Answer::Never => "never" }
    }
}

/// A table of the file: the answer of what it does not name, and those of
/// what it does.
#[derive(Debug, Default, PartialEq)]
pub struct Table<'a> { all: Option<Answer>, named: BTreeMap<&'a str, Answer> }

/// The tables by their names. An error names its line.
pub fn parse(text: &str) -> Result<BTreeMap<&str, Table<'_>>, String> {
    let mut tables: BTreeMap<&str, Table> = BTreeMap::new();
    let mut current = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let bad = |what: &str| format!("{ANSWERS}:{}: {what}: {line}", n + 1);
        if line.is_empty() || line.starts_with('#') { continue; }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.strip_suffix(']').ok_or_else(|| bad("no closing bracket"))?;
            if tables.insert(name, Table::default()).is_some() { return Err(bad("a table twice")); }
            current = Some(name);
            continue;
        }
        let table = current.and_then(|c| tables.get_mut(c)).ok_or_else(|| bad("before the first table"))?;
        let (name, value) = line.split_once(" = ").ok_or_else(|| bad("not name = \"answer: reason\""))?;
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| bad("a value not in quotes"))?;
        let (word, why) = value.split_once(": ").ok_or_else(|| bad("no reason"))?;
        if why.trim().is_empty() { return Err(bad("no reason")); }
        let answer = Answer::ALL.into_iter().find(|a| a.word() == word).ok_or_else(|| bad("no such answer"))?;
        let again = if name == MODULE_ANSWER { table.all.replace(answer) } else { table.named.insert(name, answer) };
        if again.is_some() { return Err(bad("a name twice")); }
    }
    Ok(tables)
}

/// What is wrong with the answers for `missing` (module, name), and the
/// answer of each call that has one.
fn answered<'m>(tables: &BTreeMap<&str, Table>, missing: &[(&'m str, &str)]) -> (Vec<String>, Vec<(&'m str, Answer)>) {
    let mut problems = Vec::new();
    let mut answers = Vec::new();
    for &(module, name) in missing {
        match tables.get(module).and_then(|t| t.named.get(name).copied().or(t.all)) {
            Some(a) => answers.push((module, a)),
            None => problems.push(format!("{module}.{name} is missing and has no answer")),
        }
    }
    for (&module, table) in tables.iter().filter(|(m, _)| ![FAR16, WE].contains(*m)) {
        for name in table.named.keys().filter(|n| !missing.contains(&(module, **n))) {
            problems.push(format!("{module}.{name} has an answer and is not missing"));
        }
        if table.all.is_some() && !missing.iter().any(|(m, _)| *m == module) { problems.push(format!("{module} has an answer and nothing missing")); }
    }
    if tables.get(FAR16).is_none_or(|t| t.all.is_none()) { problems.push(format!("[{FAR16}] has no answer")); }
    (problems, answers)
}

/// The manual's table: how many calls of each module have which answer.
fn render(answers: &[(&str, Answer)]) -> String {
    let mut rows: BTreeMap<&str, [usize; 3]> = BTreeMap::new();
    let mut sum = [0; 3];
    for &(module, answer) in answers {
        rows.entry(module).or_default()[answer as usize] += 1;
        sum[answer as usize] += 1;
    }
    let mut out = String::from("| Module | Before 1.0 | Later | Never |\n|---|---:|---:|---:|\n");
    let mut row = |name: &str, n: [usize; 3]| {
        let cells = n.map(|n| if n == 0 { String::new() } else { n.to_string() });
        out.push_str(&format!("| {name} | {} | {} | {} |\n", cells[0], cells[1], cells[2]));
    };
    for (name, n) in rows { row(name, n); }
    row("**All**", sum);
    out
}

/// `manual` with its list replaced by the one of these answers, or what is
/// wrong with them.
pub fn manual_with_list(answers: &str, missing: &[(&str, &str)], manual: &str) -> Result<String, String> {
    let tables = parse(answers)?;
    let (problems, answers) = answered(&tables, missing);
    if !problems.is_empty() { return Err(format!("{ANSWERS}:\n  {}", problems.join("\n  "))); }
    let (before, rest) = manual.split_once(BEGIN).ok_or_else(|| format!("{MANUAL}: no {BEGIN}"))?;
    let (_, after) = rest.split_once(END).ok_or_else(|| format!("{MANUAL}: no {END}"))?;
    Ok(format!("{before}{BEGIN}\n\n{}\n{END}{after}", render(&answers)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# x\n[A]\nFoo = \"before 1.0: used\"\nBar = \"never: gone\"\n[B]\nanswer = \"later: whole\"\n[WE]\nA.X = \"later: x\"\n[16-bit]\nanswer = \"never: x\"\n";
    const MISSING: &[(&str, &str)] = &[("A", "Foo"), ("A", "Bar"), ("B", "One"), ("B", "Two")];

    #[test]
    fn the_list_counts_each_answer() {
        let manual = format!("top\n{BEGIN}\nold\n{END}\nend\n");
        let new = manual_with_list(FILE, MISSING, &manual).unwrap();
        assert!(new.starts_with("top\n") && new.ends_with("\nend\n") && !new.contains("old"));
        assert!(new.contains("| A | 1 |  | 1 |\n| B |  | 2 |  |\n| **All** | 1 | 2 | 1 |\n"), "{new}");
        assert_eq!(manual_with_list(FILE, MISSING, &new).unwrap(), new);
        assert!(manual_with_list(FILE, MISSING, "no list").is_err());
    }

    #[test]
    fn a_call_without_an_answer_and_an_answer_without_a_call_are_named() {
        let says = |missing: &[(&str, &str)]| answered(&parse(FILE).unwrap(), missing).0;
        assert!(says(MISSING).is_empty());
        assert_eq!(says(&[MISSING, &[("A", "New"), ("C", "Other")]].concat()), ["A.New is missing and has no answer", "C.Other is missing and has no answer"]);
        assert_eq!(says(&MISSING[..1]), ["A.Bar has an answer and is not missing", "B has an answer and nothing missing"]);
        let no_16 = FILE.split("[16-bit]").next().unwrap();
        assert_eq!(answered(&parse(no_16).unwrap(), MISSING).0, ["[16-bit] has no answer"]);
    }

    #[test]
    fn a_wrong_line_is_named() {
        for (text, says) in [("Foo = \"never: x\"", ":1: before the first"), ("[A", ":1: no closing"), ("[A]\n[A]", ":2: a table twice"), ("[A]\nFoo", ":2: not name"),
                             ("[A]\nFoo = never: x", ":2: a value"), ("[A]\nFoo = \"never\"", ":2: no reason"), ("[A]\nFoo = \"never: \"", ":2: no reason"),
                             ("[A]\nFoo = \"soon: x\"", ":2: no such answer"), ("[A]\nFoo = \"never: x\"\nFoo = \"later: x\"", ":3: a name twice")] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(says), "{text:?}: {e}");
        }
    }
}
