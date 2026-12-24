// SPDX-License-Identifier: GPL-3.0-or-later
//! Typing Pinyin (ADR-0230), without a system call: `src/input/sdk_tests.rs`
//! includes this file and runs it on the host.

use alloc::string::String;
use alloc::vec::Vec;

use super::convert::{Offer, Piece, Words, MARK};
use super::ime::{Answer, Engine, Key, Kind, MAX_CANDIDATES};
use super::learned::Learned;
use super::words::{Lexicon, Reading, Syllables};

pub const VK_BACKSPACE: u16 = 0x05;
pub const VK_NEWLINE: u16 = 0x08;
pub const VK_SHIFT: u16 = 0x09;
pub const VK_CAPSLOCK: u16 = 0x0E;
pub const VK_ESC: u16 = 0x0F;
pub const VK_SPACE: u16 = 0x10;
pub const VK_PAGEUP: u16 = 0x11;
pub const VK_PAGEDOWN: u16 = 0x12;
pub const VK_UP: u16 = 0x16;
pub const VK_DOWN: u16 = 0x18;
/// The numeric keypad's.
pub const VK_ENTER: u16 = 0x1E;

/// The keys that take the candidates of a page.
const SELECT: &str = "123456789";
const PAGE: usize = SELECT.len();
/// The candidates Warpine is told of at once: whole pages.
const WINDOW: usize = MAX_CANDIDATES / PAGE * PAGE;
/// The most letters composed.
const MAX_LETTERS: usize = 60;
const MODE: &str = "拼";
const MODE_WIDE: &str = "全拼";

/// Where what was learned is kept: as bytes, whole.
pub trait Keeper {
    fn keep(&mut self, what: &[u8]);
}

/// A choice made while more letters wait.
struct Choice {
    offer: Offer,
    /// Another was offered before it.
    passed: bool,
}

pub struct Composer<K> {
    syllables: Syllables,
    list: Lexicon,
    learned: Learned,
    /// `learned`, to look up.
    own: Lexicon,
    keeper: K,
    /// What was typed, all of it; the first of it is `chosen`.
    letters: Vec<u8>,
    chosen: Vec<Choice>,
    offers: Vec<Offer>,
    selected: usize,
    /// Every other character is typed in full width.
    wide: bool,
    /// The next quotation mark, single and double, ends a quotation.
    quoting: [bool; 2],
    /// The last key typed a digit, so a full stop is a decimal point.
    digit: bool,
}

impl<K: Keeper> Composer<K> {
    /// The word list, and the file kept last, if there is one.
    pub fn new(words: &[u8], kept: Option<&[u8]>, keeper: K) -> Result<Composer<K>, super::words::Damaged> {
        let (syllables, list) = Lexicon::parse(words)?;
        let learned = kept.and_then(|k| Learned::unpack(k, &syllables)).unwrap_or_default();
        let own = learned.lexicon();
        Ok(Composer { syllables, list, learned, own, keeper, letters: Vec::new(), chosen: Vec::new(), offers: Vec::new(), selected: 0,
                      wide: false, quoting: [false; 2], digit: false })
    }

    /// The letters no choice was made for yet.
    fn waiting(&self) -> &[u8] {
        let chosen: usize = self.chosen.iter().map(|c| c.offer.letters()).sum();
        self.letters.get(chosen..).unwrap_or_default()
    }

    /// The first of the offers Warpine is told of.
    fn window(&self) -> usize { self.selected / WINDOW * WINDOW }

    fn answer(&self, taken: bool, commit: String) -> Answer {
        let mut composition: String = self.chosen.iter().map(|c| c.offer.text()).collect();
        let mut segments = Vec::new();
        let done = composition.chars().count();
        if done > 0 { segments.push((done, Kind::Converted)); }
        // The letters that wait, a space between two syllables as the first
        // offer has them.
        let mut rest = self.waiting();
        let cuts = self.offers.first().into_iter().flat_map(|o| o.pieces.iter().flat_map(|p| p.cuts.iter().copied()));
        for (i, n) in cuts.enumerate() {
            let Some((syllable, more)) = rest.split_at_checked(n) else { break };
            if i > 0 && !composition.ends_with(char::from(MARK)) { composition.push(' '); }
            composition.extend(syllable.iter().map(|&c| char::from(c)));
            rest = more;
        }
        let cursor = composition.chars().count();
        if cursor > done { segments.push((cursor - done, Kind::Raw)); }
        let from = self.window();
        Answer {
            taken, commit, composition, cursor, segments,
            candidates: self.offers.iter().skip(from).take(WINDOW).map(|o| o.text().chars().take(super::ime::MAX_CANDIDATE).collect()).collect(),
            selected: self.selected - from,
            mode: String::from(if self.wide { MODE_WIDE } else { MODE }),
            keys: String::from(SELECT),
        }
    }

    fn state(&self, taken: bool) -> Answer { self.answer(taken, String::new()) }

    /// The letters have changed: what they stand for now.
    fn convert(&mut self) {
        let words = Words { syllables: &self.syllables, lexicons: [&self.list, &self.own] };
        self.offers = words.offers(self.waiting());
        self.selected = 0;
    }

    fn clear(&mut self) {
        self.letters.clear();
        self.chosen.clear();
        self.offers.clear();
        self.selected = 0;
    }

    /// Take offer `index`; where there is none nothing changes. With no
    /// letter left the text is typed.
    fn take(&mut self, index: usize) -> Answer {
        let Some(offer) = self.offers.get(index).cloned() else { return self.state(true) };
        let passed = self.offers[..index].iter().any(|o| o.letters() == offer.letters());
        self.chosen.push(Choice { offer, passed });
        if !self.waiting().is_empty() {
            self.convert();
            return self.state(true);
        }
        let commit = self.chosen.iter().map(|c| c.offer.text()).collect();
        self.learn();
        self.clear();
        self.answer(true, commit)
    }

    /// What the choices made teach: a word taken although another was
    /// offered before it, and the phrase that several choices made.
    fn learn(&mut self) {
        let mut taught = false;
        // Measured by what the list alone would offer first for the letters.
        let list = Words { syllables: &self.syllables, lexicons: [&self.list, &Lexicon::default()] };
        let enough = |letters: Option<&[u8]>, offer: &Offer| list.offers(letters.unwrap_or_default()).first().map_or(0, |o| o.overtaken_at(offer));
        let mut from = 0;
        for c in &self.chosen {
            let letters = from..from + c.offer.letters();
            from = letters.end;
            if let (true, [Piece { reading: Some(reading), text, frequency, .. }]) = (c.passed, c.offer.pieces.as_slice()) {
                self.learned.taken(*reading, text, *frequency, enough(self.letters.get(letters), &c.offer));
                taught = true;
            }
        }
        if self.chosen.len() > 1 {
            let pieces = || self.chosen.iter().flat_map(|c| &c.offer.pieces);
            let ids: Option<Vec<Reading>> = pieces().map(|p| p.reading).collect();
            let ids: Vec<u16> = ids.unwrap_or_default().iter().flat_map(|r| r.ids().collect::<Vec<_>>()).collect();
            if let Some(reading) = Reading::new(&ids) {
                let whole = Offer { pieces: pieces().cloned().collect() };
                self.learned.phrase(reading, &whole.text(), enough(Some(&self.letters), &whole));
                taught = true;
            }
        }
        if taught {
            self.own = self.learned.lexicon();
            self.keeper.keep(&self.learned.pack(&self.syllables));
        }
    }

    /// Everything composed, as the first offer has it.
    fn finish(&mut self) -> String {
        let mut a = self.take(self.selected);
        while !self.letters.is_empty() { a = self.take(0); }
        a.commit
    }

    /// Move the choice by `by`, round the list.
    fn turn(&mut self, by: isize) -> Answer {
        if let (Ok(at), Ok(n)) = (isize::try_from(self.selected), isize::try_from(self.offers.len())) && n > 0 {
            self.selected = usize::try_from((at + by).rem_euclid(n)).unwrap_or(0);
        }
        self.state(true)
    }

    /// Show the page `by` pages on, its first offer chosen; there is none
    /// before the first and behind the last.
    fn turn_page(&mut self, by: isize) -> Answer {
        let to = (self.selected / PAGE).checked_add_signed(by).map(|p| p * PAGE);
        if let Some(to) = to.filter(|&to| to < self.offers.len()) { self.selected = to; }
        self.state(true)
    }

    fn character(&mut self, c: char) -> Answer {
        let composing = !self.letters.is_empty();
        match c {
            'a'..='z' => self.letter(c as u8),
            '\'' if composing => self.letter(MARK),
            '1'..='9' if composing => self.take(self.selected / PAGE * PAGE + (c as usize - '1' as usize)),
            '-' if composing => self.turn_page(-1),
            '=' if composing => self.turn_page(1),
            // A capital or 0 is a slip.
            c if composing && !c.is_ascii_punctuation() => self.state(true),
            c if composing => {
                // A sign goes behind the text.
                let sign = self.sign(c).unwrap_or_else(|| wide(c).filter(|_| self.wide).unwrap_or(c).into());
                let mut commit = self.finish();
                commit.push_str(&sign);
                self.answer(true, commit)
            }
            c => {
                let digit = core::mem::replace(&mut self.digit, c.is_ascii_digit());
                if digit && matches!(c, '.' | ',' | ':') && !self.wide { return self.state(false); }
                match self.sign(c).or_else(|| wide(c).filter(|_| self.wide).map(String::from)) {
                    Some(sign) => self.answer(true, sign),
                    None => self.state(false),
                }
            }
        }
    }

    fn letter(&mut self, c: u8) -> Answer {
        if self.letters.len() < MAX_LETTERS {
            self.digit = false;
            self.letters.push(c);
            self.convert();
        }
        self.state(true)
    }

    /// The Chinese sign for the key of `c`.
    fn sign(&mut self, c: char) -> Option<String> {
        let mut pair = |i: usize, marks: [&str; 2]| {
            let ends = &mut self.quoting[i];
            *ends = !*ends;
            String::from(marks[usize::from(!*ends)])
        };
        Some(match c {
            '\'' => pair(0, ["‘", "’"]),
            '"' => pair(1, ["“", "”"]),
            ',' => "，".into(),
            '.' => "。".into(),
            '?' => "？".into(),
            '!' => "！".into(),
            ':' => "：".into(),
            ';' => "；".into(),
            '(' => "（".into(),
            ')' => "）".into(),
            '[' => "【".into(),
            ']' => "】".into(),
            '<' => "《".into(),
            '>' => "》".into(),
            '\\' => "、".into(),
            '^' => "……".into(),
            '_' => "——".into(),
            '$' => "￥".into(),
            _ => return None,
        })
    }

    /// One letter back, or the last choice made.
    fn back(&mut self) -> Answer {
        if self.chosen.pop().is_none() { self.letters.pop(); }
        self.convert();
        self.state(true)
    }
}

/// The full-width form of a character of ASCII.
fn wide(c: char) -> Option<char> {
    match c {
        ' ' => Some('\u{3000}'),
        '!'..='~' => char::from_u32(u32::from(c) + 0xFEE0),
        _ => None,
    }
}

impl<K: Keeper> Engine for Composer<K> {
    fn focus(&mut self, _text: bool) -> Answer {
        self.clear();
        (self.quoting, self.digit) = ([false; 2], false);
        self.state(false)
    }

    fn key(&mut self, key: Key) -> Answer {
        if key.released() || matches!(key.vk, VK_SHIFT..=VK_CAPSLOCK) { return self.state(false); }
        // A shortcut is the program's; the letters wait on.
        if key.shortcut() { return self.state(false); }
        let composing = !self.letters.is_empty();
        match key.vk {
            VK_SPACE if key.shift() => {
                self.wide = !self.wide;
                self.state(true)
            }
            VK_SPACE if composing => self.take(self.selected),
            VK_SPACE => self.character(' '),
            // The letters as they are, for a word of another language.
            VK_NEWLINE | VK_ENTER if composing => {
                let mut commit: String = self.chosen.iter().map(|c| c.offer.text()).collect();
                commit.extend(self.waiting().iter().map(|&c| char::from(c)));
                self.clear();
                self.answer(true, commit)
            }
            VK_BACKSPACE if composing => self.back(),
            VK_ESC if composing => {
                self.clear();
                self.state(true)
            }
            VK_PAGEDOWN if composing => self.turn_page(1),
            VK_PAGEUP if composing => self.turn_page(-1),
            VK_DOWN if composing => self.turn(1),
            VK_UP if composing => self.turn(-1),
            _ => match key.ch {
                Some(c) if !c.is_control() => self.character(c),
                // The cursor stays behind the letters.
                _ if composing => self.state(true),
                _ => {
                    self.digit = false;
                    self.state(false)
                }
            },
        }
    }

    fn choose(&mut self, index: usize) -> Answer { self.take(self.window().saturating_add(index)) }
}
