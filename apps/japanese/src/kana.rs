// SPDX-License-Identifier: GPL-3.0-or-later
//! From Latin letters to Kana (ADR-0241), by the table of Mozc
//! (`data/preedit/romanji-hiragana.tsv`, BSD-3-Clause) that lies in the
//! dictionary file, without a system call: `src/input/sdk_tests.rs` includes
//! this file and runs it on the host.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// What letters become: Kana, and letters that go on (`tt`: `っ` and `t`).
#[derive(Debug, Default)]
pub struct Romaji(BTreeMap<String, (String, String)>);

impl Romaji {
    /// Lines of letters, a tab, Kana, and perhaps another tab and letters:
    /// fewer than before, or reading them would not end.
    pub fn parse(table: &str) -> Romaji {
        let line = |l: &str| {
            let mut parts = l.split('\t');
            let (letters, kana, more) = (parts.next()?, parts.next()?, parts.next().unwrap_or(""));
            (more.len() < letters.len()).then(|| (letters.into(), (kana.into(), more.into())))
        };
        Romaji(table.lines().filter_map(line).collect())
    }

    /// Some longer letters begin with `s`.
    fn goes_on(&self, s: &str) -> bool {
        self.0.range::<str, _>((core::ops::Bound::Excluded(s), core::ops::Bound::Unbounded)).next().is_some_and(|(k, _)| k.starts_with(s))
    }
}

/// A character of the reading, and the letters typed for it; none for one
/// that came with the character before it (`ゃ` of `kya`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kana { pub kana: char, pub typed: String }

/// A reading as it is typed.
#[derive(Debug, Default)]
pub struct Reading {
    pub kana: Vec<Kana>,
    /// Where the next one goes.
    pub cursor: usize,
    /// Letters that are no Kana yet, at the cursor.
    pub waiting: String,
}

impl Reading {
    pub fn is_empty(&self) -> bool { self.kana.is_empty() && self.waiting.is_empty() }
    pub fn clear(&mut self) { *self = Reading::default(); }

    /// The reading with the letters that wait, and the cursor in it.
    pub fn text(&self) -> (String, usize) {
        let mut text: String = self.kana[..self.cursor].iter().map(|k| k.kana).collect();
        text.push_str(&self.waiting);
        let cursor = text.chars().count();
        text.extend(self.kana[self.cursor..].iter().map(|k| k.kana));
        (text, cursor)
    }

    pub fn chars(&self) -> Vec<char> { self.kana.iter().map(|k| k.kana).collect() }

    fn put(&mut self, kana: &str, typed: &str) {
        for (i, c) in kana.chars().enumerate() {
            self.kana.insert(self.cursor, Kana { kana: c, typed: if i == 0 { typed.into() } else { String::new() } });
            self.cursor += 1;
        }
    }

    /// Letter `c` is typed, by `table`.
    pub fn letter(&mut self, table: &Romaji, c: char) {
        self.waiting.push(c);
        self.settle(table, false);
    }

    /// Make Kana of the letters that wait, of the last ones only if they can
    /// become nothing longer, or if the reading `ends`.
    pub fn settle(&mut self, table: &Romaji, ends: bool) {
        while !self.waiting.is_empty() && (ends || !table.goes_on(&self.waiting)) {
            // The longest beginning that is Kana.
            let cut = (1..=self.waiting.len()).rev().filter(|&n| self.waiting.is_char_boundary(n)).find(|&n| table.0.contains_key(&self.waiting[..n]));
            let Some(n) = cut else {
                // The first letter stands for itself, a sign for a wide one.
                let c = self.waiting.remove(0);
                let kana = if c.is_ascii_punctuation() { wide(c) } else { c };
                self.put(kana.encode_utf8(&mut [0; 4]), c.encode_utf8(&mut [0; 4]));
                continue;
            };
            let (kana, more) = &table.0[&self.waiting[..n]];
            let rest = self.waiting.split_off(n);
            let typed = core::mem::take(&mut self.waiting);
            if ends && rest.is_empty() && !more.is_empty() {
                // Nothing comes behind them: `ww` is no `っw` then.
                for c in typed.chars() { self.put(c.encode_utf8(&mut [0; 4]), c.encode_utf8(&mut [0; 4])); }
                break;
            }
            self.put(kana, typed.strip_suffix(more.as_str()).unwrap_or(&typed));
            self.waiting = more.clone() + &rest;
        }
    }

    /// Character `c` as it is.
    pub fn plain(&mut self, table: &Romaji, c: char) {
        self.settle(table, true);
        self.put(c.encode_utf8(&mut [0; 4]), c.encode_utf8(&mut [0; 4]));
    }

    /// The letters typed for a part of it. Where the part has some of the
    /// characters of one go only (`き` of `kyo`), these stand for themselves.
    pub fn letters(&self, part: core::ops::Range<usize>) -> String {
        let (mut out, mut i) = (String::new(), part.start);
        while i < part.end.min(self.kana.len()) {
            let from = self.kana[..=i].iter().rposition(|k| !k.typed.is_empty()).unwrap_or(0);
            let to = i + 1 + self.kana[i + 1..].iter().take_while(|k| k.typed.is_empty()).count();
            if from == i && to <= part.end { out.push_str(&self.kana[i].typed); } else { out.extend(self.kana[i..to.min(part.end)].iter().map(|k| k.kana)); }
            i = to;
        }
        out
    }

    /// Take the character before the cursor away.
    pub fn back(&mut self) {
        if self.waiting.pop().is_some() || self.cursor == 0 { return; }
        self.cursor -= 1;
        let gone = self.kana.remove(self.cursor);
        // What is left of several characters of one key is known by itself.
        if gone.typed.is_empty() {
            let first = self.kana[..self.cursor].iter().rposition(|k| !k.typed.is_empty()).unwrap_or(0);
            for k in &mut self.kana[first..self.cursor] { k.typed = k.kana.into(); }
        } else if let Some(k) = self.kana.get_mut(self.cursor).filter(|k| k.typed.is_empty()) {
            k.typed = k.kana.into();
        }
    }

    /// Take the character behind the cursor away.
    pub fn delete(&mut self, table: &Romaji) {
        self.settle(table, true);
        if self.cursor < self.kana.len() { self.cursor += 1; self.back(); }
    }

    /// Move the cursor by `by` characters, or as far as there are any.
    pub fn go(&mut self, table: &Romaji, by: isize) {
        self.settle(table, true);
        self.cursor = self.cursor.saturating_add_signed(by).min(self.kana.len());
    }
}

/// The full-width form of a character of ASCII.
pub fn wide(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '!'..='~' => char::from_u32(u32::from(c) + 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// `s`, in Hiragana or Katakana, in half-width Katakana.
pub fn half(s: &str) -> String {
    /// U+30A1 and on, with `ﾞ` and `ﾟ` behind the letters they are on.
    const HALF: &str = "ｧ ｱ ｨ ｲ ｩ ｳ ｪ ｴ ｫ ｵ ｶ ｶﾞ ｷ ｷﾞ ｸ ｸﾞ ｹ ｹﾞ ｺ ｺﾞ ｻ ｻﾞ ｼ ｼﾞ ｽ ｽﾞ ｾ ｾﾞ ｿ ｿﾞ ﾀ ﾀﾞ ﾁ ﾁﾞ ｯ ﾂ ﾂﾞ ﾃ ﾃﾞ ﾄ ﾄﾞ ﾅ ﾆ ﾇ ﾈ ﾉ ﾊ ﾊﾞ ﾊﾟ ﾋ ﾋﾞ ﾋﾟ ﾌ ﾌﾞ ﾌﾟ ﾍ ﾍﾞ ﾍﾟ ﾎ ﾎﾞ ﾎﾟ ﾏ ﾐ ﾑ ﾒ ﾓ ｬ ﾔ ｭ ﾕ ｮ ﾖ ﾗ ﾘ ﾙ ﾚ ﾛ ヮ ﾜ ヰ ヱ ｦ ﾝ ｳﾞ";
    let mut out = String::new();
    for c in super::dictionary::katakana(s).chars() {
        match c {
            'ァ'..='ヴ' => out.push_str(HALF.split(' ').nth((c as usize) - 'ァ' as usize).unwrap_or("")),
            'ー' => out.push('ｰ'),
            '。' => out.push('｡'),
            '、' => out.push('､'),
            '「' => out.push('｢'),
            '」' => out.push('｣'),
            '・' => out.push('･'),
            c => out.push(c),
        }
    }
    out
}
