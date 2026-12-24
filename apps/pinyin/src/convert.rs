// SPDX-License-Identifier: GPL-3.0-or-later
//! From letters to words (ADR-0230), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.
//!
//! Letters can be cut into syllables in several ways, and each stretch of
//! syllables into words. Every word costs the logarithm of how rare it is,
//! and the cheapest way through all the letters is what is offered first.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use super::words::{exp2, log2, Lexicon, Reading, Syllables, BIT, MAX_SYLLABLE, MAX_WORD};

/// What the frequencies of the word list come to, about.
const ALL: u32 = 100_000_000;
/// A syllable of its first letters alone costs this much more, so that one
/// that is written out comes first.
const SHORT_COST: u32 = 5 * BIT;
/// The last syllable, not written to its end yet.
const UNFINISHED_COST: u32 = BIT;
/// Letters that are no syllable: more than any word.
const LETTER_COST: u32 = 64 * BIT;
/// How many readings are looked at from one place: letters such as `zhzhzh`
/// stand for very many.
const MAX_LOOKS: usize = 4096;
/// The most words offered.
const MAX_OFFERED: usize = 2048;

/// The mark between two syllables that would be read as one: `xi'an`.
pub const MARK: u8 = b'\'';

/// A word that some of the letters stand for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    /// The letters it takes, marks behind it included.
    pub letters: usize,
    /// `None` for letters that are no syllable, which stand for themselves.
    pub reading: Option<Reading>,
    /// How often it is met.
    pub frequency: u32,
    cost: u32,
    /// What of that is for syllables that are not written out.
    extra: u32,
    /// The letters of its syllables, for showing them apart.
    pub cuts: Vec<usize>,
}

/// One thing to choose: a word, or the whole of the letters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer { pub pieces: Vec<Piece> }

impl Offer {
    pub fn text(&self) -> String { self.pieces.iter().map(|p| p.text.as_str()).collect() }
    pub fn letters(&self) -> usize { self.pieces.iter().map(|p| p.letters).sum() }
    fn cost(&self) -> u32 { self.pieces.iter().fold(0, |sum, p| sum.saturating_add(p.cost)) }
    fn extra(&self) -> u32 { self.pieces.iter().fold(0, |sum, p| sum.saturating_add(p.extra)) }

    /// How often word `other` for the same letters would have to be met to
    /// come before this. One that is offered for letters which spell this
    /// and only shorten it is not lifted all the way.
    pub fn overtaken_at(&self, other: &Offer) -> u32 {
        let cost = self.cost().saturating_sub(other.extra().min(self.extra() + UNFINISHED_COST));
        let as_often = exp2(log2(ALL).saturating_sub(cost));
        as_often.saturating_add(as_often / 8).saturating_add(1)
    }
}

/// What letters stand for from one place on: some of the syllables that
/// begin with them.
struct Step { syllables: Range<u16>, letters: usize, cost: u32 }

pub struct Words<'a> {
    pub syllables: &'a Syllables,
    /// The list's, and the user's own.
    pub lexicons: [&'a Lexicon; 2],
}

impl Words<'_> {
    /// The syllables `letters` can begin with.
    fn steps(&self, letters: &[u8]) -> Vec<Step> {
        let run = letters.iter().take_while(|&&c| c != MARK).count();
        // No syllable begins with one of these, so none ends before them.
        let ends = |n: usize| !matches!(letters.get(n), Some(b'i' | b'u' | b'v'));
        let marks = |n: usize| letters[n..].iter().take_while(|&&c| c == MARK).count();
        let mut steps = Vec::new();
        for n in 1..=run.min(MAX_SYLLABLE) {
            let Ok(s) = core::str::from_utf8(&letters[..n]) else { break };
            let beginning = self.syllables.beginning(s);
            let step = |syllables, cost| Step { syllables, letters: n + marks(n), cost };
            let initial = !matches!(s, "a" | "e" | "o") && (n == 1 || matches!(s, "zh" | "ch" | "sh"));
            // `n` and `m` are syllables, but more often a word's beginning.
            let written = self.syllables.find(&spelt(s)).filter(|_| !initial);
            if let Some(id) = written && ends(n) { steps.push(step(id..id + 1, 0)); }
            if beginning.is_empty() { continue; }
            let vowel = matches!(letters.get(n), Some(b'a' | b'e' | b'i' | b'o' | b'u' | b'v'));
            let h = n == 1 && matches!(s, "z" | "c" | "s") && letters.get(1) == Some(&b'h');
            if initial && !vowel && !h { steps.push(step(beginning, SHORT_COST)); }
            // What is being written: `zhon`, of all the letters the last.
            else if n == run && n == letters.len() && !initial && beginning.len() > usize::from(written.is_some()) {
                steps.push(step(beginning, UNFINISHED_COST));
            }
        }
        // What is written out is looked at first: the looks are counted.
        steps.sort_by_key(|s| s.cost);
        steps
    }

    /// Every word that begins where the first of `steps` do.
    fn beginning(&self, steps: &[Vec<Step>]) -> Vec<Piece> {
        let mut found = Vec::new();
        for lexicon in self.lexicons {
            let mut looks = MAX_LOOKS;
            let mut way = Vec::with_capacity(MAX_WORD);
            follow(lexicon, steps, 0, &lexicon.whole(), 0, &mut way, &mut looks, &mut found);
        }
        found
    }

    /// What `letters` stand for: the whole of them first, then the words
    /// they begin with, those that take more of them before the others.
    pub fn offers(&self, letters: &[u8]) -> Vec<Offer> {
        if letters.is_empty() { return Vec::new(); }
        let steps: Vec<Vec<Step>> = (0..letters.len()).map(|at| self.steps(&letters[at..])).collect();
        let mut first = Vec::new();
        // The cheapest way to each place: its cost, and the last word of it.
        let mut best: Vec<Option<(u32, Option<Piece>)>> = alloc::vec![None; letters.len() + 1];
        best[0] = Some((0, None));
        for at in 0..letters.len() {
            let Some(so_far) = best[at].as_ref().map(|b| b.0) else { continue };
            let mut pieces = self.beginning(&steps[at..]);
            if at == 0 { first.clone_from(&pieces); }
            pieces.push(letter(&letters[at..]));
            for p in pieces {
                let cost = so_far.saturating_add(p.cost);
                let to = &mut best[at + p.letters];
                if to.as_ref().is_none_or(|b| cost < b.0) { *to = Some((cost, Some(p))); }
            }
        }
        let mut whole = Vec::new();
        let mut at = letters.len();
        while at > 0 {
            // Every place reached has a word that ends there.
            let Some(p) = best[at].as_ref().and_then(|b| b.1.clone()) else { break };
            at = at.saturating_sub(p.letters);
            whole.push(p);
        }
        whole.reverse();
        first.sort_by(|a, b| (b.letters, a.cost).cmp(&(a.letters, b.cost)));
        let mut offers = Vec::from([Offer { pieces: whole }]);
        let mut texts = alloc::collections::BTreeSet::from([offers[0].text()]);
        for p in first {
            if offers.len() == MAX_OFFERED { break; }
            if texts.insert(p.text.clone()) { offers.push(Offer { pieces: Vec::from([p]) }); }
        }
        offers
    }
}

/// `s` as the word list spells it: `lve` and `nve` are `lue` and `nue`.
fn spelt(s: &str) -> String {
    match s { "lve" => "lue".into(), "nve" => "nue".into(), s => s.into() }
}

/// The letter that begins `letters`, as itself.
fn letter(letters: &[u8]) -> Piece {
    let marks = letters[1..].iter().take_while(|&&c| c == MARK).count();
    Piece { text: String::from(char::from(letters[0])), letters: 1 + marks, reading: None, frequency: 0, cost: LETTER_COST, extra: 0, cuts: Vec::from([1 + marks]) }
}

/// Go on from `at`, where the readings `among` have the syllables `way`,
/// and add the words met to `found`.
#[expect(clippy::too_many_arguments, reason = "the state of one search")]
fn follow(lexicon: &Lexicon, steps: &[Vec<Step>], at: usize, among: &Range<usize>, cost: u32, way: &mut Vec<(u16, usize)>, looks: &mut usize, found: &mut Vec<Piece>) {
    let n = way.len();
    if n > 0 {
        for (text, frequency) in lexicon.words(among, n) {
            found.push(Piece {
                text: text.into(), letters: at, frequency,
                reading: Reading::new(&way.iter().map(|w| w.0).collect::<Vec<_>>()),
                cost: cost + log2(ALL).saturating_sub(log2(frequency)), extra: cost,
                cuts: way.iter().map(|w| w.1).collect(),
            });
        }
    }
    if n == MAX_WORD { return; }
    for step in steps.get(at).into_iter().flatten() {
        let mut from = step.syllables.start;
        while let Some(id) = lexicon.next(among, n, from).filter(|&id| id < step.syllables.end) {
            if *looks == 0 { return; }
            *looks -= 1;
            way.push((id, step.letters));
            follow(lexicon, steps, at + step.letters, &lexicon.with(among, n, id), cost + step.cost, way, looks, found);
            way.pop();
            from = id + 1;
        }
    }
}
