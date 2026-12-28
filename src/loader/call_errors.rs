// SPDX-License-Identifier: GPL-3.0-or-later
//! What becomes of each error on the pages of the kernel's calls
//! (ADR-0247): `targets/call_errors.toml` read. Debug builds hold the calls'
//! answers to it (`table_checks.rs`), `gen_compat` makes the manual's list
//! from it and the integration test compares it with what the sample
//! `kernel_errors` shows: each includes this file.
#![allow(dead_code, reason = "each of the three programs that include it uses its part")]

use std::collections::BTreeMap;

/// The file.
pub const LIST: &str = "targets/call_errors.toml";
/// The table whose errors are every call's.
pub const EVERY_CALL: &str = "every call";
/// The key that names the call whose errors a call has too.
const LIKE: &str = "like";

/// What becomes of an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The call gives it, as its page lists it.
    Answers,
    /// The call gives it, and its page does not list it.
    Own,
    /// It cannot happen.
    Never,
    /// Its page names no case, and the call does not give it.
    Unsaid,
}

impl Fate {
    const ALL: [(Fate, &str); 4] = [(Fate::Answers, "answers"), (Fate::Own, "own"), (Fate::Never, "never"), (Fate::Unsaid, "unsaid")];
    /// Whether the call gives the error.
    pub fn is_given(self) -> bool { matches!(self, Fate::Answers | Fate::Own) }
}

/// A line of a call's table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub fate: Fate,
    /// The unit test that shows it, for one no program can provoke.
    pub test: Option<&'a str>,
    /// When, or why not.
    pub text: &'a str,
}

/// A call's table.
#[derive(Debug, Default, PartialEq)]
pub struct Call<'a> {
    /// The call whose errors are this one's too.
    pub like: Option<&'a str>,
    pub errors: BTreeMap<&'a str, Entry<'a>>,
}

/// The tables, by their calls.
#[derive(Debug, Default)]
pub struct CallErrors<'a> { pub calls: BTreeMap<&'a str, Call<'a>> }

impl<'a> CallErrors<'a> {
    /// The list `text` holds. An error names its line.
    pub fn parse(text: &'a str) -> Result<Self, String> {
        let mut calls: BTreeMap<&str, Call> = BTreeMap::new();
        let mut current = None;
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            let bad = |what: &str| format!("{LIST}:{}: {what}: {line}", n + 1);
            if line.is_empty() || line.starts_with('#') { continue; }
            if let Some(name) = line.strip_prefix('[') {
                let name = name.strip_suffix(']').ok_or_else(|| bad("no closing bracket"))?;
                if calls.insert(name, Call::default()).is_some() { return Err(bad("a call twice")); }
                current = Some(name);
                continue;
            }
            let call = current.and_then(|c| calls.get_mut(c)).ok_or_else(|| bad("before the first call"))?;
            let (name, value) = line.split_once(" = ").ok_or_else(|| bad("not ERROR = \"fate: text\""))?;
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| bad("a value not in quotes"))?;
            if name == LIKE {
                if call.like.replace(value).is_some() { return Err(bad("like twice")); }
                continue;
            }
            let (fate, text) = value.split_once(": ").filter(|(_, t)| !t.trim().is_empty()).ok_or_else(|| bad("no text"))?;
            let (word, test) = match fate.split_once(" (") {
                Some((word, test)) => (word, Some(test.strip_suffix(')').ok_or_else(|| bad("no closing parenthesis"))?)),
                None => (fate, None),
            };
            let fate = Fate::ALL.iter().find(|(_, w)| *w == word).ok_or_else(|| bad("no such fate"))?.0;
            if test.is_some() && !fate.is_given() { return Err(bad("a test of what does not happen")); }
            if call.errors.insert(name, Entry { fate, test, text }).is_some() { return Err(bad("an error twice")); }
        }
        for (name, call) in &calls {
            let Some(like) = call.like else { continue };
            if calls.get(like).is_none_or(|c| c.like.is_some()) || like == EVERY_CALL {
                return Err(format!("{LIST}: [{name}] is like {like}, which has no table of its own"));
            }
        }
        Ok(CallErrors { calls })
    }

    /// What the list says of `error` for `call`: the call's own line, that
    /// of the one it is like, or every call's.
    pub fn entry(&self, call: &str, error: &str) -> Option<Entry<'a>> {
        let own = self.calls.get(call)?;
        let like = own.like.and_then(|l| self.calls.get(l));
        [Some(own), like, self.calls.get(EVERY_CALL)].into_iter().flatten().find_map(|c| c.errors.get(error)).copied()
    }
}

/// The names and numbers of the errors in the SDK's header `errors.h`.
pub fn numbers(header: &str) -> BTreeMap<&str, u32> {
    header.lines().filter_map(|line| {
        let mut words = line.strip_prefix("#define ")?.split_whitespace();
        let name = words.next().filter(|n| n.starts_with("ERROR_"))?;
        Some((name, words.next()?.parse().ok()?))
    }).collect()
}
