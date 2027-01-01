// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user chose for a phrase (ADR-0241), and its file, without a
//! system call: `src/input/sdk_tests.rs` includes this file and runs it on
//! the host.
//!
//! The file is text: `WJA1`, a line for each choice (the reading, a tab, the
//! text), the last made at the end, and `end` with the number of them, by
//! which one cut short is known.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const HEAD: &str = "WJA1";
const END: &str = "end ";
/// The most choices kept: past it the oldest is forgotten.
const MAX_LEARNED: usize = 8192;
/// How many texts of one reading are kept, the last first.
const EACH: usize = 3;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Learned(Vec<(String, String)>);

impl Learned {
    /// The texts chosen for `reading`, the last one first.
    pub fn of<'a>(&'a self, reading: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().rev().filter(move |c| c.0 == reading).map(|c| c.1.as_str())
    }

    pub fn chosen(&mut self, reading: &str, text: &str) {
        self.0.retain(|c| c.0 != reading || c.1 != text);
        if self.of(reading).count() == EACH && let Some(old) = self.0.iter().position(|c| c.0 == reading) { self.0.remove(old); }
        self.0.push((reading.into(), text.into()));
        if self.0.len() > MAX_LEARNED { self.0.remove(0); }
    }

    pub fn pack(&self) -> Vec<u8> {
        let mut file = format!("{HEAD}\n");
        for (reading, text) in &self.0 { file.push_str(&format!("{reading}\t{text}\n")); }
        file.push_str(&format!("{END}{}\n", self.0.len()));
        file.into_bytes()
    }

    /// What a whole file holds.
    pub fn unpack(file: &[u8]) -> Option<Learned> {
        let choice = |l: &str| l.split_once('\t').filter(|(r, t)| !r.is_empty() && !t.is_empty() && !t.contains(char::is_control)).map(|(r, t)| (r.into(), t.into()));
        Some(Learned(lines(file)?.lines().filter_map(choice).collect()))
    }
}

/// The lines of the choices, if `file` is whole.
fn lines(file: &[u8]) -> Option<&str> {
    let text = core::str::from_utf8(file).ok()?.strip_prefix(HEAD)?.strip_prefix('\n')?.strip_suffix('\n')?;
    let (choices, end) = text.rsplit_once('\n').unwrap_or(("", text));
    let count: usize = end.strip_prefix(END)?.parse().ok()?;
    (choices.lines().count() == count && count <= MAX_LEARNED).then_some(choices)
}

/// Whether `file` was written to its end.
pub fn is_whole(file: &[u8]) -> bool { lines(file).is_some() }
