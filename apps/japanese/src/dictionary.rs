// SPDX-License-Identifier: GPL-3.0-or-later
//! Mozc's words and costs (ADR-0241), as `dictionary/pack.rs` packs
//! them, without a system call: `src/input/sdk_tests.rs` includes this file
//! and runs it on the host.
//!
//! The file is read in place. What it says is checked once, in
//! [`Dictionary::new`], so that a damaged one is refused and no lookup can
//! leave it.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

const MAGIC: &[u8] = b"WJD1";
const PARTS: usize = 19;
/// Of a word: where its text is, the classes of its two sides, its cost, its
/// length and a byte of nothing.
const WORD: usize = 12;
/// In the place of a text: the reading itself, and it in Katakana.
pub const AS_READING: u32 = u32::MAX;
pub const AS_KATAKANA: u32 = u32::MAX - 1;
/// The longest reading, in letters.
pub const MAX_READING: usize = 255;

/// What is so of a word class.
pub mod flag {
    /// A sign, only offered alone.
    pub const SYMBOL: u8 = 1;
    /// `書い`, which stands before `て` or `た`, and `買い`, which does not.
    pub const BEFORE_TE: u8 = 2;
    pub const NOT_BEFORE_TE: u8 = 4;
    /// What stands behind a verb, and of that `て` and its like.
    pub const VERB_SUFFIX: u8 = 8;
    pub const TE: u8 = 16;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// A word of the dictionary: the classes of its left and its right side, and
/// how rare it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word { pub left: u16, pub right: u16, pub cost: u16, text: u32, len: u8 }

pub struct Dictionary {
    file: Vec<u8>,
    parts: [Range<usize>; PARTS],
    readings: usize,
    /// The word classes, and by how many kinds of a left side the costs and
    /// the ends of phrases are told apart.
    classes: usize,
    rows: usize,
    kinds: usize,
    pub unknown: u16,
    pub number: u16,
    /// Where the lines of `Part::More` are.
    more: Vec<Range<usize>>,
}

/// The parts of the file, in their order.
#[derive(Clone, Copy)]
enum Part { Letters, ReadingAt, Readings, FirstWord, Words, Texts, Row, Column, Costs, EndKind, BeginKind, Ends, First, Last, Flags, Numbers, Romaji, More, Together }

fn u16_at(b: &[u8], i: usize) -> u16 {
    b.get(i * 2..).and_then(|b| b.first_chunk()).map_or(0, |b| u16::from_le_bytes(*b))
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(i * 4..).and_then(|b| b.first_chunk()).map_or(0, |b| u32::from_le_bytes(*b))
}

pub fn katakana(s: &str) -> String {
    s.chars().map(|c| if matches!(c, 'ぁ'..='ゖ') { char::from_u32(u32::from(c) + 0x60).unwrap_or(c) } else { c }).collect()
}

impl Dictionary {
    pub fn new(file: Vec<u8>) -> Result<Dictionary, Damaged> {
        if !file.starts_with(MAGIC) { return Err(Damaged); }
        let mut at = MAGIC.len() + PARTS * 4;
        let mut parts = [const { 0..0 }; PARTS];
        for (i, p) in parts.iter_mut().enumerate() {
            let n = u32_at(&file[MAGIC.len()..], i) as usize;
            let end = at.checked_add(n).filter(|&e| e <= file.len()).ok_or(Damaged)?;
            *p = at..end;
            at = end.next_multiple_of(4);
        }
        let mut d = Dictionary { file, parts, readings: 0, classes: 0, rows: 0, kinds: 0, unknown: 0, number: 0, more: Vec::new() };
        let len = |p: Part| d.parts[p as usize].len();
        let readings = (len(Part::ReadingAt) / 4).checked_sub(1).ok_or(Damaged)?;
        let classes = len(Part::Flags);
        let numbers = d.part(Part::Numbers);
        let [unknown, number, rows, kinds] = [0, 1, 2, 3].map(|i| u16_at(numbers, i));
        let (rows, kinds) = (usize::from(rows), usize::from(kinds));
        let words = len(Part::Words) / WORD;
        let sound = len(Part::Letters) <= 255 * 4 && len(Part::FirstWord) == len(Part::ReadingAt) && len(Part::Words) % WORD == 0
            && [Part::Row, Part::Column, Part::EndKind, Part::BeginKind, Part::First, Part::Last].iter().all(|&p| len(p) == classes * 2)
            && usize::from(unknown) < classes && usize::from(number) < classes && rows > 0 && kinds > 0;
        if !sound { return Err(Damaged); }
        // Every number that leads somewhere leads into its part.
        let below = |p: Part, end: usize| (0..classes).all(|i| usize::from(u16_at(d.part(p), i)) < end);
        let columns = len(Part::Costs) / 2 / rows;
        let rising = |p: Part, end: usize| {
            let b = d.part(p);
            (0..readings).all(|i| u32_at(b, i) <= u32_at(b, i + 1)) && u32_at(b, readings) as usize == end
        };
        let text = |p: Part| core::str::from_utf8(d.part(p)).map_err(|_| Damaged);
        let (texts, more, romaji) = (text(Part::Texts)?, text(Part::More)?, text(Part::Romaji)?);
        // An answer of the engine may have no control character, nor nothing
        // for a phrase.
        let plain = |s: &str| !s.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n'));
        let sound = !texts.chars().any(char::is_control) && plain(more) && plain(romaji) && more.lines().all(|l| l.matches('\t').count() == 1);
        if !sound { return Err(Damaged); }
        let fits = below(Part::Row, rows) && below(Part::Column, columns) && below(Part::BeginKind, kinds)
            && below(Part::EndKind, len(Part::Ends) / kinds)
            && rising(Part::ReadingAt, len(Part::Readings)) && rising(Part::FirstWord, words)
            && (0..words).all(|i| {
                let w = d.word(i);
                let known = w.text >= AS_KATAKANA || w.len > 0 && texts.get(w.text as usize..w.text as usize + usize::from(w.len)).is_some();
                known && usize::from(w.left) < classes && usize::from(w.right) < classes
            });
        if !fits { return Err(Damaged); }
        text(Part::Together)?;
        let mut at = 0;
        let lines: Vec<Range<usize>> = more.split_inclusive('\n').map(|l| { at += l.len(); at - l.len()..at - 1 }).collect();
        d.more = lines;
        (d.readings, d.classes, d.rows, d.kinds, d.unknown, d.number) = (readings, classes, rows, kinds, unknown, number);
        Ok(d)
    }

    fn lines(&self, p: Part) -> &str { core::str::from_utf8(self.part(p)).unwrap_or("") }

    /// The table from Latin letters to Kana.
    pub fn romaji(&self) -> &str { self.lines(Part::Romaji) }

    /// Phrases whose words belong together.
    pub fn together(&self) -> impl Iterator<Item = &str> { self.lines(Part::Together).lines() }

    /// Single characters and signs that `reading` stands for.
    pub fn more(&self, reading: &str) -> impl Iterator<Item = &str> {
        let line = |r: &Range<usize>| self.part(Part::More).get(r.clone()).and_then(|l| core::str::from_utf8(l).ok()).and_then(|l| l.split_once('\t')).unwrap_or(("", ""));
        let found = self.more.binary_search_by(|r| line(r).0.cmp(reading)).ok();
        found.map_or("", |i| line(&self.more[i]).1).split(' ').filter(|s| !s.is_empty())
    }

    fn part(&self, p: Part) -> &[u8] { self.file.get(self.parts[p as usize].clone()).unwrap_or_default() }

    /// The letters of `s` as the readings have them; one no reading has ends
    /// it.
    pub fn letters(&self, s: &[char]) -> Vec<u8> {
        let known = self.part(Part::Letters);
        let find = |c: char| {
            let (mut from, mut to) = (0, known.len() / 4);
            while from < to {
                let middle = (from + to) / 2;
                match u32_at(known, middle).cmp(&u32::from(c)) {
                    core::cmp::Ordering::Less => from = middle + 1,
                    core::cmp::Ordering::Greater => to = middle,
                    core::cmp::Ordering::Equal => return u8::try_from(middle).ok(),
                }
            }
            None
        };
        s.iter().map_while(|&c| find(c)).collect()
    }

    fn reading(&self, i: usize) -> &[u8] {
        let at = self.part(Part::ReadingAt);
        self.part(Part::Readings).get(u32_at(at, i) as usize..u32_at(at, i + 1) as usize).unwrap_or_default()
    }

    /// The readings of `among`, alike before letter `n`, whose letter `n` is
    /// `letter`.
    fn with(&self, among: Range<usize>, n: usize, letter: u8) -> Range<usize> {
        let first = |past: bool| {
            let (mut from, mut to) = (among.start, among.end);
            while from < to {
                let middle = (from + to) / 2;
                // One that ends before letter `n` is in front of all.
                let before = self.reading(middle).get(n).is_none_or(|&l| l < letter || (past && l == letter));
                if before { from = middle + 1; } else { to = middle; }
            }
            from
        };
        first(false)..first(true)
    }

    /// The words whose readings `letters` begins with, each with how many
    /// letters it takes.
    pub fn prefixes(&self, letters: &[u8]) -> Vec<(usize, Word)> {
        let mut found = Vec::new();
        let mut among = 0..self.readings;
        for (n, &l) in letters.iter().enumerate().take(MAX_READING) {
            among = self.with(among, n, l);
            if among.is_empty() { break; }
            if self.reading(among.start).len() == n + 1 {
                let first = self.part(Part::FirstWord);
                found.extend((u32_at(first, among.start)..u32_at(first, among.start + 1)).map(|i| (n + 1, self.word(i as usize))));
            }
        }
        found
    }

    fn word(&self, i: usize) -> Word {
        let b = self.part(Part::Words).get(i * WORD..).and_then(|b| b.first_chunk::<WORD>()).copied().unwrap_or_default();
        Word { text: u32_at(&b, 0), left: u16_at(&b, 2), right: u16_at(&b, 3), cost: u16_at(&b, 4), len: b[10] }
    }

    /// How word `w` is written, whose reading is `reading`.
    pub fn text(&self, w: &Word, reading: &str) -> String {
        match w.text {
            AS_READING => reading.into(),
            AS_KATAKANA => katakana(reading),
            at => core::str::from_utf8(self.part(Part::Texts).get(at as usize..at as usize + usize::from(w.len)).unwrap_or_default()).unwrap_or("").into(),
        }
    }

    fn of(&self, p: Part, class: u16) -> usize { u16_at(self.part(p), class.into()).into() }

    /// What it costs that a word whose right side is of class `right` stands
    /// before one whose left side is of class `left`.
    pub fn between(&self, right: u16, left: u16) -> i32 {
        u16_at(self.part(Part::Costs), self.of(Part::Column, left) * self.rows + self.of(Part::Row, right)).into()
    }

    /// Whether a phrase ends between the two.
    pub fn phrase_ends(&self, right: u16, left: u16) -> bool {
        self.part(Part::Ends).get(self.of(Part::EndKind, right) * self.kinds + self.of(Part::BeginKind, left)) != Some(&0)
    }

    /// What it costs to begin with a word of class `left`, and to end with one
    /// of class `right`.
    pub fn begins(&self, left: u16) -> i32 { u16_at(self.part(Part::First), left.into()).into() }
    pub fn ends(&self, right: u16) -> i32 { u16_at(self.part(Part::Last), right.into()).into() }

    pub fn is(&self, class: u16, flag: u8) -> bool { self.part(Part::Flags).get(usize::from(class)).is_some_and(|f| f & flag != 0) }
}
