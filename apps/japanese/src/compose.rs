// SPDX-License-Identifier: GPL-3.0-or-later
//! Typing Japanese (ADR-0241), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.
//!
//! The keys are those most Japanese input methods share: Latin letters make
//! Hiragana, Space converts it into phrases, Space again goes through what
//! the phrase in turn can be, the arrows go to another phrase, with Shift
//! they make it longer or shorter, and Enter types it all.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use super::convert::convert;
use super::dictionary::{katakana, Dictionary};
use super::ime::{Answer, Engine, Key, Kind, MAX_CANDIDATE, MAX_CANDIDATES, MAX_COMPOSITION, MAX_SEGMENTS};
use super::kana::{half, wide, Reading, Romaji};
use super::learned::Learned;

pub const VK_BACKSPACE: u16 = 0x05;
pub const VK_NEWLINE: u16 = 0x08;
pub const VK_SHIFT: u16 = 0x09;
pub const VK_CAPSLOCK: u16 = 0x0E;
pub const VK_ESC: u16 = 0x0F;
pub const VK_SPACE: u16 = 0x10;
pub const VK_PAGEUP: u16 = 0x11;
pub const VK_PAGEDOWN: u16 = 0x12;
pub const VK_END: u16 = 0x13;
pub const VK_HOME: u16 = 0x14;
pub const VK_LEFT: u16 = 0x15;
pub const VK_UP: u16 = 0x16;
pub const VK_RIGHT: u16 = 0x17;
pub const VK_DOWN: u16 = 0x18;
pub const VK_DELETE: u16 = 0x1B;
/// The numeric keypad's.
pub const VK_ENTER: u16 = 0x1E;
pub const VK_F6: u16 = 0x25;
pub const VK_F10: u16 = 0x29;

/// The keys that take the candidates of a page.
const SELECT: &str = "123456789";
const PAGE: usize = SELECT.len();
/// The most characters composed: each may become a phrase, and Warpine takes
/// so many. Letters that wait for others may add a few.
const MAX_TYPED: usize = MAX_SEGMENTS - 8;
const MAX_WITH_WAITING: usize = MAX_SEGMENTS - 4;
const MODE: &str = "あ";
const MODE_KATAKANA: &str = "ア";

/// Where what was learned is kept: as bytes, whole.
pub trait Keeper {
    fn keep(&mut self, what: &[u8]);
}

/// A phrase that was converted.
struct Phrase {
    letters: Range<usize>,
    texts: Vec<String>,
    /// The text shown, and whether the user chose it.
    shown: usize,
    chosen: bool,
    /// It is shown in another script (F6 to F10).
    script: bool,
}

pub struct Composer<K> {
    dictionary: Dictionary,
    romaji: Romaji,
    learned: Learned,
    keeper: K,
    reading: Reading,
    /// None: it is not converted.
    phrases: Vec<Phrase>,
    /// The one the keys are for.
    turn: usize,
    /// Its candidates are shown.
    listing: bool,
    /// The user said where the phrases end up to here.
    cuts: Vec<usize>,
    /// Latin letters are typed as they are, from a capital on.
    latin: bool,
    /// Katakana in place of Hiragana.
    katakana: bool,
}

impl<K: Keeper> Composer<K> {
    /// The dictionary, and the file kept last, if there is one.
    pub fn new(dictionary: Dictionary, kept: Option<&[u8]>, keeper: K) -> Composer<K> {
        let romaji = Romaji::parse(dictionary.romaji());
        Composer { dictionary, romaji, learned: kept.and_then(Learned::unpack).unwrap_or_default(), keeper, reading: Reading::default(), phrases: Vec::new(),
                   turn: 0, listing: false, cuts: Vec::new(), latin: false, katakana: false }
    }

    fn clear(&mut self) {
        self.reading.clear();
        self.back_to_kana();
        self.latin = false;
    }

    fn back_to_kana(&mut self) {
        self.phrases.clear();
        self.cuts.clear();
        (self.turn, self.listing) = (0, false);
    }

    /// The reading as it is shown.
    fn as_kana(&self, s: &str) -> String { if self.katakana { katakana(s) } else { s.into() } }

    fn answer(&self, taken: bool, commit: String) -> Answer {
        let mode = String::from(if self.katakana { MODE_KATAKANA } else { MODE });
        let mut a = Answer { taken, commit, composition: String::new(), cursor: 0, segments: Vec::new(), candidates: Vec::new(), selected: 0, mode, keys: SELECT.into() };
        if self.phrases.is_empty() {
            let (text, cursor) = self.reading.text();
            a.composition = self.as_kana(&text);
            a.cursor = cursor;
            let n = a.composition.chars().count();
            if n > 0 { a.segments.push((n, Kind::Raw)); }
            return a;
        }
        for (i, p) in self.phrases.iter().enumerate() {
            let text = p.text();
            if i == self.turn { a.cursor = a.composition.chars().count(); }
            a.segments.push((text.chars().count(), if i == self.turn { Kind::Selected } else { Kind::Converted }));
            a.composition.push_str(text);
        }
        if let (true, Some(p)) = (self.listing, self.phrases.get(self.turn)) {
            // The list shows the beginning of a long one.
            a.candidates = p.texts.iter().map(|t| t.chars().take(MAX_CANDIDATE).collect()).collect();
            a.selected = p.shown;
        }
        a
    }

    fn state(&self, taken: bool) -> Answer { self.answer(taken, String::new()) }

    /// What the reading becomes, with the phrases the user made.
    fn convert(&mut self) {
        self.reading.settle(&self.romaji, true);
        let letters = self.reading.chars();
        self.phrases = convert(&self.dictionary, &letters, &self.cuts, MAX_CANDIDATES).into_iter().map(|p| {
            let reading: String = letters[p.letters.clone()].iter().collect();
            let mut texts: Vec<String> = self.learned.of(&reading).map(String::from).collect();
            let more: Vec<String> = p.offers.into_iter().map(|o| o.text).filter(|t| !texts.contains(t)).collect();
            texts.extend(more);
            texts.truncate(MAX_CANDIDATES);
            Phrase { letters: p.letters, texts, shown: 0, chosen: false, script: false }
        }).collect();
        // Whatever is chosen has to fit.
        if self.longest() > MAX_COMPOSITION { for p in &mut self.phrases { p.texts.truncate(1); } }
        if self.longest() > MAX_COMPOSITION { for p in &mut self.phrases { p.texts = alloc::vec![letters[p.letters.clone()].iter().collect()]; } }
        self.turn = self.turn.min(self.phrases.len().saturating_sub(1));
        self.listing = false;
    }

    /// How long it all is with the longest text of each phrase.
    fn longest(&self) -> usize { self.phrases.iter().map(Phrase::longest).sum() }

    /// All that is composed, as it is shown; what was chosen is learned.
    fn finish(&mut self) -> String {
        let commit = if self.phrases.is_empty() {
            self.reading.settle(&self.romaji, true);
            self.as_kana(&self.reading.text().0)
        } else {
            let letters = self.reading.chars();
            let mut taught = false;
            for p in self.phrases.iter().filter(|p| p.chosen) {
                self.learned.chosen(&letters[p.letters.clone()].iter().collect::<String>(), p.text());
                taught = true;
            }
            if taught { self.keeper.keep(&self.learned.pack()); }
            self.phrases.iter().map(Phrase::text).collect()
        };
        self.clear();
        commit
    }

    fn commit(&mut self) -> Answer {
        let commit = self.finish();
        self.answer(true, commit)
    }

    fn character(&mut self, c: char) -> Answer {
        let composing = !self.reading.is_empty();
        if !composing && c == ' ' { return self.answer(true, wide(c).into()); }
        // With the list open, a digit takes a candidate.
        if self.listing && let Some(i) = SELECT.find(c) {
            let from = self.phrases.get(self.turn).map_or(0, |p| p.shown / PAGE * PAGE);
            return self.take(from + i);
        }
        // Typing goes on: what was converted is typed. So is what no more
        // fits behind, as Space would convert it.
        let latin = self.latin && self.phrases.is_empty();
        let full = self.reading.kana.len() >= if self.reading.waiting.is_empty() { MAX_TYPED } else { MAX_WITH_WAITING };
        if full && self.phrases.is_empty() {
            if self.reading.cursor < self.reading.kana.len() { return self.state(true); }
            if !latin && !self.katakana { self.convert(); }
        }
        let commit = if full || !self.phrases.is_empty() { self.finish() } else { String::new() };
        self.latin = latin || c.is_ascii_uppercase();
        if self.latin { self.reading.plain(&self.romaji, c); } else { self.reading.letter(&self.romaji, c); }
        self.answer(true, commit)
    }

    /// Phrase `turn` is to be its text `index`.
    fn take(&mut self, index: usize) -> Answer {
        if let Some(p) = self.phrases.get_mut(self.turn).filter(|p| index < p.texts.len()) {
            (p.shown, p.chosen, p.script) = (index, true, false);
            self.listing = false;
        }
        self.state(true)
    }

    /// The candidate `by` on, round the list.
    fn next(&mut self, by: isize) -> Answer {
        self.listing = true;
        if let Some(p) = self.phrases.get_mut(self.turn) {
            let n = p.texts.len();
            // From another script to the first offer, which teaches nothing.
            (p.shown, p.chosen) = if p.script { (0, false) } else { ((p.shown + n).saturating_add_signed(by) % n.max(1), true) };
            p.script = false;
        }
        self.state(true)
    }

    fn page(&mut self, by: isize) -> Answer {
        let Some(p) = self.phrases.get_mut(self.turn).filter(|_| self.listing) else { return self.state(true) };
        let to = (p.shown / PAGE).checked_add_signed(by).map(|page| page * PAGE).filter(|&i| i < p.texts.len());
        if let Some(to) = to { (p.shown, p.chosen) = (to, true); }
        self.state(true)
    }

    /// Phrase `turn` ends `by` letters further on; those behind it are found
    /// anew.
    fn resize(&mut self, by: isize) -> Answer {
        let Some(p) = self.phrases.get(self.turn) else { return self.state(true) };
        let end = p.letters.end.saturating_add_signed(by);
        if end <= p.letters.start || end > self.reading.kana.len() { return self.state(true); }
        let before: Vec<(String, bool)> = self.phrases[..self.turn].iter().map(|p| (p.text().into(), p.chosen)).collect();
        self.cuts = self.phrases[..self.turn].iter().map(|p| p.letters.end).chain([end]).collect();
        self.convert();
        // The phrases before it stay as they were.
        for (p, (text, chosen)) in self.phrases.iter_mut().zip(before) { p.show(text, chosen); }
        self.state(true)
    }

    /// The whole reading, or the phrase in turn, in another script (F6 to
    /// F10): Hiragana, Katakana, that in half width, and the letters typed,
    /// in full and in half width.
    fn script(&mut self, key: u16) -> Answer {
        if self.phrases.is_empty() {
            // One phrase of it all, which Space goes on from.
            self.reading.settle(&self.romaji, true);
            self.cuts = alloc::vec![self.reading.kana.len()];
            self.convert();
        }
        let longest = self.longest();
        let Some(p) = self.phrases.get_mut(self.turn) else { return self.state(true) };
        let kana: String = self.reading.kana[p.letters.clone()].iter().map(|k| k.kana).collect();
        let typed = self.reading.letters(p.letters.clone());
        let text = match key - VK_F6 {
            0 => kana,
            1 => katakana(&kana),
            2 => half(&kana),
            3 => typed.chars().map(wide).collect(),
            _ => typed,
        };
        if longest - p.longest() + text.chars().count() > MAX_COMPOSITION { return self.state(true); }
        p.show(text, false);
        p.script = true;
        self.listing = false;
        self.state(true)
    }

    fn go(&mut self, by: isize) -> Answer {
        self.listing = false;
        let n = self.phrases.len();
        self.turn = (self.turn + n).saturating_add_signed(by) % n.max(1);
        self.state(true)
    }

    fn move_cursor(&mut self, by: isize) -> Answer {
        self.reading.go(&self.romaji, by);
        self.state(true)
    }
}

impl Phrase {
    fn text(&self) -> &str { self.texts.get(self.shown).map_or("", String::as_str) }
    fn longest(&self) -> usize { self.texts.iter().map(|t| t.chars().count()).max().unwrap_or(0) }

    /// Be `text`, which is one of its texts from now on.
    fn show(&mut self, text: String, chosen: bool) {
        self.shown = self.texts.iter().position(|t| *t == text).unwrap_or_else(|| {
            // Within what the list can hold.
            self.texts.truncate(MAX_CANDIDATES - 1);
            self.texts.push(text);
            self.texts.len() - 1
        });
        self.chosen = chosen;
    }
}

impl<K: Keeper> Engine for Composer<K> {
    fn focus(&mut self, _text: bool) -> Answer {
        self.clear();
        self.state(false)
    }

    fn key(&mut self, key: Key) -> Answer {
        if key.released() || matches!(key.vk, VK_SHIFT..=VK_CAPSLOCK) { return self.state(false); }
        // A shortcut is the program's; what is composed waits on.
        if key.shortcut() { return self.state(false); }
        let (composing, converted) = (!self.reading.is_empty(), !self.phrases.is_empty());
        match key.vk {
            VK_SPACE if key.shift() && !composing => {
                self.katakana = !self.katakana;
                self.state(true)
            }
            VK_SPACE if self.latin && !converted => self.character(' '),
            VK_SPACE if converted => self.next(if key.shift() { -1 } else { 1 }),
            VK_SPACE if composing => {
                self.convert();
                self.state(true)
            }
            VK_SPACE => self.character(' '),
            _ if !composing => match key.ch {
                Some(c) if !c.is_control() => self.character(c),
                _ => self.state(false),
            },
            VK_NEWLINE | VK_ENTER => self.commit(),
            VK_ESC if converted => {
                self.back_to_kana();
                self.state(true)
            }
            VK_ESC => {
                self.clear();
                self.state(true)
            }
            VK_BACKSPACE if converted => {
                self.back_to_kana();
                self.state(true)
            }
            VK_BACKSPACE => {
                self.reading.back();
                if self.reading.is_empty() { self.latin = false; }
                self.state(true)
            }
            VK_DELETE if !converted => {
                self.reading.delete(&self.romaji);
                self.state(true)
            }
            VK_LEFT | VK_RIGHT => {
                let by = if key.vk == VK_LEFT { -1 } else { 1 };
                match (converted, key.shift()) {
                    (true, true) => self.resize(by),
                    (true, false) => self.go(by),
                    _ => self.move_cursor(by),
                }
            }
            VK_HOME if !converted => self.move_cursor(isize::MIN),
            VK_END if !converted => self.move_cursor(isize::MAX),
            VK_DOWN if converted => self.next(1),
            VK_UP if converted => self.next(-1),
            VK_PAGEDOWN => self.page(1),
            VK_PAGEUP => self.page(-1),
            VK_F6..=VK_F10 => self.script(key.vk),
            _ => match key.ch {
                Some(c) if !c.is_control() => self.character(c),
                _ => self.state(true),
            },
        }
    }

    fn choose(&mut self, index: usize) -> Answer { self.take(index) }
}
