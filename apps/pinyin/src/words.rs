// SPDX-License-Identifier: GPL-3.0-or-later
//! The words and their readings (ADR-0230), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// The longest word, in syllables: the list's have four, the user's own
/// phrases more.
pub const MAX_WORD: usize = 8;
/// The longest syllable, in letters: `zhuang`.
pub const MAX_SYLLABLE: usize = 6;
/// More of these than Pinyin has make a file damaged.
const MAX_SYLLABLES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// The syllables there are, in the alphabet's order. One is known by its
/// place, so those that begin alike are a range.
#[derive(Debug, Default)]
pub struct Syllables(Vec<String>);

impl Syllables {
    fn index(&self, s: &str) -> Result<usize, usize> { self.0.binary_search_by(|x| x.as_str().cmp(s)) }

    pub fn find(&self, s: &str) -> Option<u16> { u16::try_from(self.index(s).ok()?).ok() }

    pub fn text(&self, id: u16) -> &str { self.0.get(usize::from(id)).map_or("", String::as_str) }

    /// Those that begin with `s`, which may be one itself.
    pub fn beginning(&self, s: &str) -> Range<u16> {
        let from = self.index(s).unwrap_or_else(|at| at);
        let n = self.0[from..].iter().take_while(|x| x.starts_with(s)).count();
        // There are at most MAX_SYLLABLES.
        from as u16..(from + n) as u16
    }
}

/// A reading: up to [`MAX_WORD`] syllables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Reading {
    /// Each one more than its place, and 0 behind the last: a reading comes
    /// before those that go on from it.
    syllables: [u16; MAX_WORD],
}

impl Reading {
    pub fn new(ids: &[u16]) -> Option<Reading> {
        if ids.is_empty() || ids.len() > MAX_WORD { return None; }
        let mut syllables = [0; MAX_WORD];
        for (to, id) in syllables.iter_mut().zip(ids) { *to = id.checked_add(1)?; }
        Some(Reading { syllables })
    }

    pub fn ids(&self) -> impl Iterator<Item = u16> + '_ { self.syllables.iter().take_while(|&&s| s != 0).map(|s| s - 1) }
    pub fn len(&self) -> usize { self.ids().count() }
}

/// A word: where its text is, and how often it is met.
#[derive(Debug, Clone, Copy)]
struct Word { at: u32, len: u8, frequency: u32 }

/// Words by their readings.
#[derive(Debug, Default)]
pub struct Lexicon {
    /// The readings in order, each with where its words begin; they end
    /// where the next one's do.
    readings: Vec<(Reading, u32)>,
    words: Vec<Word>,
    text: String,
}

impl Lexicon {
    /// The file `words.txt`: a line has the syllables of a reading, a tab,
    /// and each word with its frequency, the most frequent first. The lines
    /// are in the order of the readings.
    pub fn parse(file: &[u8]) -> Result<(Syllables, Lexicon), Damaged> {
        let text = core::str::from_utf8(file).map_err(|_| Damaged)?;
        let lines = || text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split_once('\t').ok_or(Damaged));
        let mut syllables: Vec<String> = Vec::new();
        for line in lines() {
            for s in line?.0.split(' ') {
                if let Err(at) = syllables.binary_search_by(|x| x.as_str().cmp(s)) {
                    if s.is_empty() || s.len() > MAX_SYLLABLE || !s.bytes().all(|b| b.is_ascii_lowercase()) || syllables.len() == MAX_SYLLABLES { return Err(Damaged); }
                    syllables.insert(at, s.into());
                }
            }
        }
        let syllables = Syllables(syllables);
        let mut lexicon = Lexicon::default();
        for line in lines() {
            let (reading, words) = line?;
            let ids: Vec<u16> = reading.split(' ').filter_map(|s| syllables.find(s)).collect();
            let reading = Reading::new(&ids).ok_or(Damaged)?;
            let mut parts = words.split(' ');
            while let Some(word) = parts.next() {
                let frequency = parts.next().and_then(|f| f.parse().ok()).ok_or(Damaged)?;
                lexicon.push(reading, word, frequency).ok_or(Damaged)?;
            }
        }
        if lexicon.words.is_empty() { return Err(Damaged); }
        Ok((syllables, lexicon))
    }

    /// Add a word behind the others; a reading that is not behind the last
    /// one is refused.
    pub fn push(&mut self, reading: Reading, word: &str, frequency: u32) -> Option<()> {
        if word.chars().count() != reading.len() { return None; }
        let w = Word { at: u32::try_from(self.text.len()).ok()?, len: u8::try_from(word.len()).ok()?, frequency };
        match self.readings.last() {
            Some((last, _)) if *last == reading => {}
            Some((last, _)) if *last > reading => return None,
            _ => self.readings.push((reading, u32::try_from(self.words.len()).ok()?)),
        }
        self.text.push_str(word);
        self.words.push(w);
        Some(())
    }

    pub fn whole(&self) -> Range<usize> { 0..self.readings.len() }

    /// Of the readings `among`, which are alike before syllable `n`, those
    /// whose syllable `n` is `id`.
    pub fn with(&self, among: &Range<usize>, n: usize, id: u16) -> Range<usize> {
        let Some(part) = self.readings.get(among.clone()) else { return 0..0 };
        let syllable = |r: &(Reading, u32)| r.0.syllables.get(n).copied().unwrap_or(0);
        let from = part.partition_point(|r| syllable(r) <= id);
        let n = part[from..].partition_point(|r| syllable(r) == id + 1);
        among.start + from..among.start + from + n
    }

    /// The first syllable from `id` on that readings `among` have at `n`.
    pub fn next(&self, among: &Range<usize>, n: usize, id: u16) -> Option<u16> {
        let part = self.readings.get(among.clone())?;
        let from = part.partition_point(|r| r.0.syllables.get(n).copied().unwrap_or(0) <= id);
        part.get(from)?.0.syllables.get(n)?.checked_sub(1)
    }

    /// The words of the reading of `n` syllables that begins `among`, which
    /// are alike in as many: the word, how often it is met.
    pub fn words(&self, among: &Range<usize>, n: usize) -> impl Iterator<Item = (&str, u32)> {
        let here = self.readings.get(among.start).filter(|(r, _)| !among.is_empty() && r.len() == n);
        let range = here.map_or(0..0, |&(_, from)| {
            from as usize..self.readings.get(among.start + 1).map_or(self.words.len(), |r| r.1 as usize)
        });
        self.words.get(range).unwrap_or_default().iter()
            .map(|w| (self.text.get(w.at as usize..w.at as usize + usize::from(w.len)).unwrap_or(""), w.frequency))
    }
}

/// One of `log2`'s wholes.
pub const BIT: u32 = 256;

/// About the number whose [`log2`] is `n`: never less, and less than a tenth
/// more.
pub fn exp2(n: u32) -> u32 {
    let (whole, rest) = (n / BIT, u64::from(n % BIT));
    let number = (u64::from(BIT) + rest).checked_shl(whole).unwrap_or(u64::MAX) / u64::from(BIT);
    u32::try_from(number).unwrap_or(u32::MAX)
}

/// The logarithm of `n` to the base 2, in 256ths; 0 for 0.
pub fn log2(n: u32) -> u32 {
    if n == 0 { return 0; }
    let whole = n.ilog2();
    // The rest is between 1 and 2, with 31 bits behind the point: each time
    // it is squared, the bit it overflows by is the next one of the answer.
    let mut rest = u64::from(n) << (31 - whole);
    let mut answer = whole;
    for _ in 0..BIT.ilog2() {
        rest = (rest * rest) >> 31;
        let over = rest >> 32 != 0;
        if over { rest >>= 1; }
        answer = answer << 1 | u32::from(over);
    }
    answer
}
