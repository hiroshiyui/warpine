// SPDX-License-Identifier: GPL-3.0-or-later
//! The Japanese engine's dictionary file from Mozc's (ADR-0241):
//!
//!     rustc --edition 2024 -O -o pack pack.rs && ./pack MOZC_DATA OUT
//!
//! MOZC_DATA is Mozc's `src/data` (`vendor/setup_mozc.sh`, which runs this).
//! Read are, there:
//!
//! - `dictionary_oss/`: the words with their costs, the costs of two word
//!   classes beside each other, the classes' names, words that belong
//!   together;
//! - `rules/`: where a phrase ends, and what one seldom begins or ends with;
//! - `preedit/`: Kana by Latin letters;
//! - `single_kanji/`, `symbol/`: single characters and signs by readings.
//!
//! How the file is laid out is in `../src/dictionary.rs`, which has to take
//! what is written. This needs the standard library alone.

extern crate alloc;
#[allow(dead_code)]
#[path = "../src/dictionary.rs"]
mod dictionary;

use dictionary::{flag, AS_KATAKANA, AS_READING};
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::path::Path;

/// A letter of a reading is a byte.
const LETTERS: usize = 255;

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", path.as_ref().display()))
}

/// The lines of a file that say something.
fn said(text: &str) -> impl Iterator<Item = &str> { text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) }

fn u16s(v: impl IntoIterator<Item = u16>) -> Vec<u8> { v.into_iter().flat_map(u16::to_le_bytes).collect() }
fn u32s(v: impl IntoIterator<Item = usize>) -> Vec<u8> { v.into_iter().flat_map(|n| u32::try_from(n).expect("32 bits").to_le_bytes()).collect() }

/// The way Mozc's lists name classes and readings: `(a|b)`, `[a-z]`, `c?`,
/// `.*`, and `*` for a field between commas. Whether what `p` says stands at
/// the start of `s`, with a rest that `then` takes.
fn stands(p: &[char], s: &[char], then: &dyn Fn(&[char]) -> bool) -> bool {
    let runs = |rest: &[char], least: usize, fits: &dyn Fn(char) -> bool| {
        let most = s.iter().take_while(|&&c| fits(c)).count();
        (least..=most).rev().any(|n| stands(rest, &s[n..], then))
    };
    match p {
        [] => then(s),
        ['.', '*', rest @ ..] => runs(rest, 0, &|_| true),
        ['*', rest @ ..] => runs(rest, 1, &|c| c != ','),
        // Only ever at the start.
        ['^', rest @ ..] => stands(rest, s, then),
        ['$', rest @ ..] => s.is_empty() && stands(rest, s, then),
        ['(', ..] => {
            let (mut depth, mut from, mut ways) = (0, 1, Vec::new());
            let end = p.iter().enumerate().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    '|' if depth == 1 => { ways.push(&p[from..i]); from = i + 1; }
                    ')' if depth == 1 => { ways.push(&p[from..i]); return Some(i + 1); }
                    ')' => depth -= 1,
                    _ => {}
                }
                None
            }).expect("a bracket that ends");
            ways.iter().any(|w| stands(w, s, &|rest| stands(&p[end..], rest, then)))
        }
        ['[', ..] => {
            let end = p.iter().position(|c| *c == ']').expect("a bracket that ends");
            let set = &p[1..end];
            let within = |c: char| set.contains(&c) || set.windows(3).any(|w| w[1] == '-' && (w[0]..=w[2]).contains(&c));
            s.first().is_some_and(|&c| within(c)) && stands(&p[end + 1..], &s[1..], then)
        }
        [c, '?', rest @ ..] => (s.first() == Some(c) && stands(rest, &s[1..], then)) || stands(rest, s, then),
        [c, rest @ ..] => s.first() == Some(c) && stands(rest, &s[1..], then),
    }
}

struct Pattern(Vec<char>);
impl Pattern {
    fn new(p: &str) -> Pattern { Pattern(p.chars().collect()) }
    fn stands_with(&self, s: &str, then: &dyn Fn(&[char]) -> bool) -> bool { stands(&self.0, &s.chars().collect::<Vec<_>>(), then) }
    fn begins(&self, s: &str) -> bool { self.stands_with(s, &|_| true) }
    fn is(&self, s: &str) -> bool { self.stands_with(s, &|rest| rest.is_empty()) }
    /// To the end of a field.
    fn is_field(&self, s: &str) -> bool { self.0.last() == Some(&',') && self.begins(s) || self.stands_with(s, &|rest| matches!(rest.first(), None | Some(','))) }
}

/// Equal ones are one kind: the kind of each, and what the kinds are.
fn kinds<T: Eq + Hash + Clone>(rows: impl IntoIterator<Item = T>) -> (Vec<u16>, Vec<T>) {
    let (mut known, mut of, mut kept) = (HashMap::new(), Vec::new(), Vec::new());
    for r in rows {
        let k = *known.entry(r.clone()).or_insert_with(|| { kept.push(r); kept.len() - 1 });
        of.push(u16::try_from(k).expect("16 bits"));
    }
    (of, kept)
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Word { cost: i64, left: u16, right: u16, text: String }

fn words(oss: &Path) -> BTreeMap<String, Vec<Word>> {
    let mut words: BTreeMap<String, Vec<Word>> = BTreeMap::new();
    for i in 0..10 {
        for l in read(oss.join(format!("dictionary0{i}.txt"))).lines().filter(|l| !l.is_empty()) {
            let f: Vec<&str> = l.split('\t').collect();
            let n = |i: usize| f[i].parse::<u16>().unwrap_or_else(|_| panic!("{l}"));
            words.entry(f[0].into()).or_default().push(Word { cost: n(3).into(), left: n(1), right: n(2), text: f[4].into() });
        }
    }
    let filter = read(oss.join("dictionary_filter.tsv"));
    for (reading, text) in said(&filter).map(|l| l.split_once('\t').expect("two fields")).map(|(r, t)| (Pattern::new(r), Pattern::new(t))) {
        for (r, list) in &mut words { if reading.is(r) { list.retain(|w| !text.is(&w.text)); } }
    }
    let more = read(oss.join("aux_dictionary.tsv"));
    for l in said(&more) {
        let f: Vec<&str> = l.split('\t').collect();
        let offset: i64 = f[4].parse().expect("a number");
        let like: Vec<Word> = words.get(f[2]).into_iter().flatten().filter(|w| w.text == f[3]).cloned().collect();
        // One that is there keeps its cost, as in Mozc's gen_aux_dictionary.py.
        let list = words.entry(f[0].into()).or_default();
        for w in like {
            if list.iter().any(|x| (&*x.text, x.left, x.right) == (f[1], w.left, w.right)) { continue; }
            list.push(Word { cost: (w.cost + offset).max(0), text: f[1].into(), ..w });
        }
    }
    words.retain(|_, list| !list.is_empty());
    words
}

/// Kana and nothing else, as a reading is.
fn is_kana(s: &str) -> bool { s.chars().all(|c| ('ぁ'..='ー').contains(&c)) }

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, data, out] = &arguments[..] else { panic!("pack MOZC_DATA OUT") };
    let data = Path::new(data);
    let (oss, rules) = (data.join("dictionary_oss"), data.join("rules"));
    let id = read(oss.join("id.def"));
    let names: Vec<&str> = said(&id).map(|l| l.split_whitespace().nth(1).expect("a class")).collect();
    let n = names.len();

    // The words. The few with one of the rarest letters are left out.
    let mut words = words(&oss);
    let mut often: BTreeMap<char, usize> = BTreeMap::new();
    for c in words.keys().flat_map(|k| k.chars()) { *often.entry(c).or_default() += 1; }
    let mut letters: Vec<(char, usize)> = often.into_iter().collect();
    letters.sort_by_key(|&(c, n)| (std::cmp::Reverse(n), c));
    letters.truncate(LETTERS);
    let mut letters: Vec<char> = letters.into_iter().map(|l| l.0).collect();
    letters.sort();
    words.retain(|k, _| k.chars().all(|c| letters.binary_search(&c).is_ok()));
    let (mut reading_at, mut readings, mut first, mut packed) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut texts, mut known, mut count) = (String::new(), HashMap::new(), 0);
    // In the order of the letters' numbers, which is that of the letters.
    for (reading, list) in &mut words {
        reading_at.push(readings.len());
        first.push(count);
        let before = readings.len();
        readings.extend(reading.chars().filter_map(|c| letters.binary_search(&c).ok()).map(|i| i as u8));
        assert!(readings.len() - before <= dictionary::MAX_READING, "{reading}");
        list.sort_by(|a, b| (a.cost, a.left, a.right, &a.text).cmp(&(b.cost, b.left, b.right, &b.text)));
        let in_katakana = dictionary::katakana(reading);
        for w in list {
            let (at, len) = if w.text == *reading { (AS_READING, 0) } else if w.text == in_katakana { (AS_KATAKANA, 0) } else {
                let at = *known.entry(w.text.clone()).or_insert_with(|| { texts.push_str(&w.text); texts.len() - w.text.len() });
                (u32::try_from(at).expect("32 bits"), u8::try_from(w.text.len()).expect("a short text"))
            };
            packed.extend(at.to_le_bytes());
            packed.extend(u16s([w.left, w.right, u16::try_from(w.cost).unwrap_or(u16::MAX)]));
            packed.extend([len, 0]);
            count += 1;
        }
    }
    reading_at.push(readings.len());
    first.push(count);

    // What it costs that a right side stands before a left side.
    let column = read(oss.join("connection_single_column.txt"));
    let mut column = column.split_ascii_whitespace().map(|v| v.parse::<u16>().expect("a cost"));
    assert_eq!(column.next().map(usize::from), Some(n), "the classes of the costs");
    let costs: Vec<u16> = column.collect();
    assert_eq!(costs.len(), n * n);
    let (row_of, rows) = kinds(costs.chunks(n));
    let (column_of, columns) = kinds((0..n).map(|j| rows.iter().map(|r| r[j]).collect::<Vec<u16>>()));

    // Where a phrase ends: the first rule that takes both sides says it.
    let segmenter = read(rules.join("segmenter.def"));
    let ends: Vec<(Pattern, Pattern, bool)> = said(&segmenter).map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (Pattern::new(f[0]), Pattern::new(f[1]), f[2] == "true")
    }).collect();
    let (end_kind, right) = kinds(names.iter().map(|x| ends.iter().map(|e| e.0.begins(x)).collect::<Vec<bool>>()));
    let (begin_kind, left) = kinds(names.iter().map(|x| ends.iter().map(|e| e.1.begins(x)).collect::<Vec<bool>>()));
    let table: Vec<u8> = right.iter().flat_map(|a| left.iter().map(|b| (0..ends.len()).find(|&i| a[i] && b[i]).is_none_or(|i| ends[i].2).into()).collect::<Vec<u8>>()).collect();

    // What a phrase seldom begins or ends with.
    let boundary = read(rules.join("boundary.def"));
    let edges: Vec<(&str, Pattern, u16)> = said(&boundary).map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f[0], Pattern::new(f[1]), f[2].parse().expect("a cost"))
    }).collect();
    let edge = |which: &str| u16s(names.iter().map(|x| edges.iter().find(|e| e.0 == which && e.1.is_field(x)).map_or(0, |e| e.2)));
    let matchers = read(rules.join("pos_matcher_rule.def"));
    let class = |name: &str| said(&matchers).map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f[0] == name).map(|f| Pattern::new(f[1])).unwrap_or_else(|| panic!("{name}"));
    let flags = [("GeneralSymbol", flag::SYMBOL), ("KagyoTaConnectionVerb", flag::BEFORE_TE), ("WagyoRenyoConnectionVerb", flag::NOT_BEFORE_TE), ("VerbSuffix", flag::VERB_SUFFIX), ("TeSuffix", flag::TE)]
        .map(|(name, flag)| (class(name), flag));
    let flags: Vec<u8> = names.iter().map(|x| flags.iter().filter(|(c, _)| c.begins(x)).map(|(_, flag)| flag).sum()).collect();
    let find = |name: &str| { let p = class(name); u16::try_from(names.iter().position(|x| p.begins(x)).expect("a class")).expect("16 bits") };

    // Single characters and signs.
    let mut more: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |reading: &str, text: String| {
        let list = more.entry(reading.into()).or_default();
        if !list.contains(&text) { list.push(text); }
    };
    for l in said(&read(data.join("single_kanji/single_kanji.tsv"))) {
        let mut f = l.split('\t');
        let (reading, characters) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        for c in characters.chars() { add(reading, c.into()); }
    }
    for l in said(&read(data.join("symbol/symbol.tsv"))) {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 3 || f[0] == "POS" || f[1].is_empty() || f[1].contains(' ') { continue; }
        for reading in f[2].split_whitespace().filter(|r| is_kana(r)) { add(reading, f[1].into()); }
    }
    let more: String = more.iter().map(|(r, t)| format!("{r}\t{}\n", t.join(" "))).collect();
    let romaji: String = said(&read(data.join("preedit/romanji-hiragana.tsv"))).map(|l| format!("{l}\n")).collect();
    let together: String = said(&read(oss.join("collocation.txt"))).map(|l| format!("{}\n", l.split('\t').next().unwrap_or(""))).collect();

    let parts = [
        u32s(letters.iter().map(|&c| c as usize)), u32s(reading_at), readings, u32s(first), packed, texts.into_bytes(),
        u16s(row_of), u16s(column_of), u16s(columns.iter().flatten().copied()),
        u16s(end_kind), u16s(begin_kind), table, edge("PREFIX"), edge("SUFFIX"), flags,
        u16s([find("Unknown"), find("Number"), rows.len() as u16, left.len() as u16]),
        romaji.into_bytes(), more.into_bytes(), together.into_bytes(),
    ];
    let mut file = b"WJD1".to_vec();
    file.extend(u32s(parts.iter().map(Vec::len)));
    for p in &parts {
        file.extend(p);
        file.resize(file.len().next_multiple_of(4), 0);
    }
    println!("{} readings, {count} words, {} bytes", words.len(), file.len());
    std::fs::write(out, &file).unwrap_or_else(|e| panic!("{out}: {e}"));
    assert!(dictionary::Dictionary::new(file).is_ok(), "the engine would refuse it");
}
