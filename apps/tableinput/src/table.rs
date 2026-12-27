// SPDX-License-Identifier: GPL-3.0-or-later
//! A table of codes in the `.cin` format (ADR-0228), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.
//!
//! The format came with xcin and is used by many input methods since; it is
//! read as OpenVanilla describes it. A line is a directive (`%selkey 123`), a
//! remark (`#`) or, between `%NAME begin` and `%NAME end`, a pair: a code or
//! key, white space, a text. Read are `keyname` (the keys, and what each is
//! called), `chardef` (the codes) and `quickkey` (what a code offers before
//! it is ended, each place of a page filled). A directive or a pair that
//! cannot be used is left out, so a table made for another program is one
//! here too.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::ime::{MAX_CANDIDATE, MAX_KEYS, MAX_LABELS, MAX_MODE};

/// The longest code, in characters.
pub const MAX_CODE: usize = 16;
/// The most keys with a name.
const MAX_NAMES: usize = 1024;
/// The most pairs of a table.
const MAX_PAIRS: usize = 1 << 20;
/// An empty place of a quick page, as Array's tables write it.
pub const VACANT: &str = "⎔";
const USUAL_KEYS: &str = "123456789";

/// A code and one of its texts, both in [`Table::text`].
#[derive(Debug, Clone, Copy)]
struct Pair {
    code: (u32, u8),
    text: (u32, u8),
}

/// Pairs in the order of their codes; those of one code as in the file.
#[derive(Debug, Default)]
struct Pairs(Vec<Pair>);

#[derive(Debug, Default)]
pub struct Table {
    text: String,
    codes: Pairs,
    quick: Pairs,
    /// Each key with what the composition shows for it.
    names: Vec<(char, String)>,
    /// The longest code, in characters.
    pub longest: usize,
    /// The keys that take a candidate.
    pub select: String,
    /// The keys that end a code.
    pub ends: String,
    /// What the mode indicator shows.
    pub mode: String,
    /// Capital letters are other keys than small ones.
    cased: bool,
    /// `?` and `*` are keys of codes, so they do not ask.
    plain: [bool; 2],
}

/// What asks for any key and for some.
const MARKS: [char; 2] = ['?', '*'];

/// Why a file is no table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// It is not in UTF-8.
    Encoding,
    /// It has no code.
    Empty,
}

#[derive(Clone, Copy, PartialEq)]
enum Section { None, Names, Codes, Quick, Other }

impl Table {
    pub fn parse(file: &[u8]) -> Result<Table, Bad> {
        let mut t = Table { text: core::str::from_utf8(file).map_err(|_| Bad::Encoding)?.to_string(), ..Table::default() };
        let text = core::mem::take(&mut t.text);
        // The order of the directives is free, and this one changes how all else is read.
        t.cased = text.lines().any(|l| l.split_whitespace().next() == Some("%keep_key_case"));
        let (mut section, mut prompt) = (Section::None, None);
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let line = line.trim();
            let (word, rest) = match line.split_once(char::is_whitespace) {
                Some((w, r)) => (w, r.trim_start()),
                None => (line, ""),
            };
            if word.is_empty() || (word.starts_with('#') && !(section != Section::None && word == "#" && rest.chars().count() == 1)) { continue; }
            if let Some(name) = word.strip_prefix('%').filter(|n| !n.is_empty()) {
                match (name, rest) {
                    (_, "end") => section = Section::None,
                    ("keyname", "begin") => section = Section::Names,
                    ("chardef", "begin") => section = Section::Codes,
                    ("quickkey", "begin") => section = Section::Quick,
                    (_, "begin") => section = Section::Other,
                    ("selkey", keys) => t.select = keys.chars().filter(|c| !c.is_control()).take(MAX_KEYS).collect(),
                    ("endkey", keys) => t.ends = keys.into(),
                    ("cname", name) if prompt.is_none() => t.mode = short(name),
                    ("prompt", name) => prompt = Some(short(name)),
                    _ => {}
                }
                continue;
            }
            match section {
                Section::Names => {
                    let mut key = word.chars();
                    if let (Some(k), None) = (key.next(), key.next()) && !rest.is_empty() && printable(rest) {
                        let k = t.key(k);
                        if t.names.len() < MAX_NAMES && t.name(k).is_none() { t.names.push((k, short(rest))); }
                    }
                }
                Section::Codes | Section::Quick => {
                    let chars = word.chars().count();
                    if chars > MAX_CODE || rest.is_empty() || rest.chars().count() > MAX_CANDIDATE || !printable(rest) { continue; }
                    let pairs = if section == Section::Codes { &mut t.codes } else { &mut t.quick };
                    let (Some(code), Some(text)) = (place(&text, word), place(&text, rest)) else { continue };
                    if pairs.0.len() == MAX_PAIRS { continue; }
                    pairs.0.push(Pair { code, text });
                    if section == Section::Codes { t.longest = t.longest.max(chars); }
                }
                Section::None | Section::Other => {}
            }
        }
        t.text = text;
        if !t.cased { t.lower_codes(); }
        if t.codes.0.is_empty() { return Err(Bad::Empty); }
        t.plain = MARKS.map(|m| t.codes.0.iter().any(|p| cut(&t.text, p.code).contains(m)));
        let whole = &t.text;
        // Stable: the texts of a code keep their order, which is by use.
        for pairs in [&mut t.codes, &mut t.quick] { pairs.0.sort_by(|a, b| cut(whole, a.code).cmp(cut(whole, b.code))); }
        if t.select.is_empty() { t.select = USUAL_KEYS.into(); }
        if let Some(p) = prompt { t.mode = p; }
        Ok(t)
    }

    /// Capital letters of codes are the small ones' keys. In place, as a
    /// letter of ASCII is as long in both.
    fn lower_codes(&mut self) {
        let mut bytes = core::mem::take(&mut self.text).into_bytes();
        for p in self.codes.0.iter().chain(&self.quick.0) {
            let (at, n) = (p.code.0 as usize, usize::from(p.code.1));
            bytes[at..at + n].make_ascii_lowercase();
        }
        // It was UTF-8, and only letters of ASCII changed.
        self.text = String::from_utf8(bytes).unwrap_or_default();
    }

    /// The key that character `c` is.
    pub fn key(&self, c: char) -> char { if self.cased { c } else { c.to_ascii_lowercase() } }

    /// What key `key` is called, if the table has it.
    pub fn name(&self, key: char) -> Option<&str> { self.names.iter().find(|(k, _)| *k == key).map(|(_, n)| &**n) }

    /// What the keys are called, for the keyboard on the screen.
    pub fn labels(&self) -> String {
        let all = self.names.iter().filter(|(k, n)| !k.is_whitespace() && !k.is_control() && !n.contains(char::is_whitespace)).map(|(k, n)| alloc::format!("{k}{n}")).collect::<Vec<_>>().join(" ");
        if all.chars().count() > MAX_LABELS { String::new() } else { all }
    }

    fn range(&self, pairs: &Pairs, code: &str) -> core::ops::Range<usize> {
        let first = pairs.0.partition_point(|p| cut(&self.text, p.code) < code);
        first..first + pairs.0[first..].partition_point(|p| cut(&self.text, p.code) == code)
    }

    fn texts(&self, pairs: &Pairs, code: &str, most: usize) -> Vec<String> {
        pairs.0[self.range(pairs, code)].iter().take(most).map(|p| cut(&self.text, p.text).into()).collect()
    }

    /// What `code` stands for, in the table's order.
    pub fn exact(&self, code: &str, most: usize) -> Vec<String> { self.texts(&self.codes, code, most) }

    /// What `code` offers while it is typed: its quick page, or else what it
    /// stands for.
    pub fn quick(&self, code: &str, most: usize) -> Vec<String> {
        let quick = self.texts(&self.quick, code, most);
        // A page of empty places offers nothing.
        if quick.iter().any(|t| t != VACANT) { quick } else { self.exact(code, most) }
    }

    /// Whether `c` asks for other keys.
    pub fn asks(&self, c: char) -> bool { MARKS.iter().zip(self.plain).any(|(&m, plain)| m == c && !plain) }

    /// Whether a code begins with `start` and is longer.
    pub fn goes_on(&self, start: &str) -> bool {
        let after = self.range(&self.codes, start).end;
        self.codes.0.get(after).is_some_and(|p| cut(&self.text, p.code).starts_with(start))
    }

    /// Whether a code begins with `start`.
    pub fn leads(&self, start: &str) -> bool {
        let first = self.codes.0.partition_point(|p| cut(&self.text, p.code) < start);
        self.codes.0.get(first).is_some_and(|p| cut(&self.text, p.code).starts_with(start))
    }

    /// What the codes that `pattern` fits stand for, each once (the inventor
    /// of Array describes these patterns). `?` is one key. `*` before other
    /// keys asks for them in any order; between two it is at least one key,
    /// at the end any number. Codes with a key that has no name, such as the
    /// digit of a symbol page, are not asked; in a table without names all are.
    pub fn search(&self, pattern: &str, most: usize) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        let any_order = pattern.strip_prefix('*');
        for p in &self.codes.0 {
            let code = cut(&self.text, p.code);
            if !(match any_order { Some(keys) => has_all(code, keys), None => fits(pattern, code) }) { continue; }
            if !self.names.is_empty() && !code.chars().all(|c| self.name(c).is_some()) { continue; }
            let text = cut(&self.text, p.text);
            if !seen.insert(text) { continue; }
            found.push(text.into());
            if found.len() == most { break; }
        }
        found
    }
}

/// `keys` are among those of `code`, each as often as there.
fn has_all(code: &str, keys: &str) -> bool {
    let mut left: Vec<char> = code.chars().collect();
    !keys.is_empty() && keys.chars().all(|k| left.iter().position(|&c| c == k).map(|i| left.swap_remove(i)).is_some())
}

fn fits(pattern: &str, code: &str) -> bool {
    let one = |p: char, c: char| p == '?' || p == c;
    let same = |p: &str, c: &str| p.chars().count() == c.chars().count() && p.chars().zip(c.chars()).all(|(p, c)| one(p, c));
    let Some((head, tail)) = pattern.split_once('*') else { return same(pattern, code) };
    let (n, h, t) = (code.chars().count(), head.chars().count(), tail.chars().count());
    let between = usize::from(t > 0);
    if n < h + t + between { return false; }
    let at = |i: usize| code.char_indices().nth(i).map_or(code.len(), |(at, _)| at);
    same(head, &code[..at(h)]) && same(tail, &code[at(n - t)..])
}

fn printable(text: &str) -> bool { !text.chars().any(char::is_control) }

fn short(name: &str) -> String { name.chars().filter(|c| !c.is_control()).take(MAX_MODE).collect() }

/// Where `part`, a slice of `whole`, is in it.
fn place(whole: &str, part: &str) -> Option<(u32, u8)> {
    let at = (part.as_ptr() as usize).checked_sub(whole.as_ptr() as usize)?;
    Some((u32::try_from(at).ok()?, u8::try_from(part.len()).ok()?))
}

fn cut(whole: &str, (at, n): (u32, u8)) -> &str { whole.get(at as usize..at as usize + usize::from(n)).unwrap_or_default() }
