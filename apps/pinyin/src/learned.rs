// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user's choices taught (ADR-0230), and its file, without a system
//! call: `src/input/sdk_tests.rs` includes this file and runs it on the
//! host.
//!
//! The file is text: `WPY1`, a line for each word (its syllables, a tab,
//! the word, a tab, its frequency), the last learned at the end, and `end`
//! with the number of words, by which one cut short is known.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::words::{Lexicon, Reading, Syllables};

pub const HEAD: &str = "WPY1";
const END: &str = "end ";
/// The most words kept: past it the one learned longest ago is forgotten.
const MAX_LEARNED: usize = 4096;
/// A phrase put together of words begins as one met this often.
const NEW_PHRASE: u32 = 1000;
/// No word is met more often.
const MOST: u32 = 50_000_000;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Learned(Vec<(Reading, String, u32)>);

impl Learned {
    /// Word `text` was taken, met `frequency` times so far, which would be
    /// offered first if it were met `enough` times. The first time it comes
    /// near that, the second time there. `enough` follows from the word list
    /// alone, so words taken in turns do not drive each other up.
    pub fn taken(&mut self, reading: Reading, text: &str, frequency: u32, enough: u32) {
        let known = self.0.iter().position(|w| w.0 == reading && w.1 == text).map(|i| self.0.remove(i).2);
        let new = match known {
            Some(f) => f.max(enough),
            None => frequency.max(enough / 2),
        };
        self.0.push((reading, text.into(), new.min(MOST)));
        if self.0.len() > MAX_LEARNED { self.0.remove(0); }
    }

    /// The user put phrase `text` together, which is meant to come first
    /// from now on.
    pub fn phrase(&mut self, reading: Reading, text: &str, enough: u32) { self.taken(reading, text, NEW_PHRASE.max(enough), 0); }

    /// The words, to look up: of those met as often, the last learned first.
    pub fn lexicon(&self) -> Lexicon {
        let mut words: Vec<_> = self.0.iter().rev().collect();
        words.sort_by_key(|w| w.0);
        let mut lexicon = Lexicon::default();
        // In order, and as long as their readings: none is refused.
        for (reading, text, frequency) in words { let _ = lexicon.push(*reading, text, *frequency); }
        lexicon
    }

    pub fn pack(&self, syllables: &Syllables) -> Vec<u8> {
        let mut file = format!("{HEAD}\n");
        for (reading, text, frequency) in &self.0 {
            let reading: Vec<&str> = reading.ids().map(|id| syllables.text(id)).collect();
            file.push_str(&format!("{}\t{text}\t{frequency}\n", reading.join(" ")));
        }
        file.push_str(&format!("{END}{}\n", self.0.len()));
        file.into_bytes()
    }

    /// What a whole file holds. A word this list of syllables cannot read is
    /// left out.
    pub fn unpack(file: &[u8], syllables: &Syllables) -> Option<Learned> {
        let words = lines(file)?;
        let word = |line: &str| {
            let mut parts = line.split('\t');
            let (reading, text, frequency) = (parts.next()?, parts.next()?, parts.next()?.parse::<u32>().ok()?);
            let ids: Option<Vec<u16>> = reading.split(' ').map(|s| syllables.find(s)).collect();
            let reading = Reading::new(&ids?).filter(|r| r.len() == text.chars().count() && !text.contains(char::is_control))?;
            Some((reading, String::from(text), frequency.min(MOST)))
        };
        Some(Learned(words.lines().filter_map(word).collect()))
    }
}

/// The lines of the words, if `file` is whole.
fn lines(file: &[u8]) -> Option<&str> {
    let text = core::str::from_utf8(file).ok()?.strip_prefix(HEAD)?.strip_prefix('\n')?.strip_suffix('\n')?;
    let (words, end) = text.rsplit_once('\n').unwrap_or(("", text));
    let count: usize = end.strip_prefix(END)?.parse().ok()?;
    (words.lines().count() == count && count <= MAX_LEARNED).then_some(words)
}

/// Whether `file` was written to its end.
pub fn is_whole(file: &[u8]) -> bool { lines(file).is_some() }
