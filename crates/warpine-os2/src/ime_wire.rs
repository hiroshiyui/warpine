// SPDX-License-Identifier: GPL-3.0-or-later
//! What an input method engine says and hears (ADR-0215), over any stream:
//! [`crate::ime`] without its handles. Pure code, no system call: the host's
//! tests include this file by `#[path]` (`src/input/sdk_tests.rs`) and hold it
//! to Warpine's side of the messages, `src/input/proto.rs`.

use alloc::string::String;
use alloc::vec::Vec;

/// The version of the messages.
pub const VERSION: u32 = 4;
/// The longest text one answer commits, in characters.
pub const MAX_COMMIT: usize = 1024;
/// The longest composition, in characters.
pub const MAX_COMPOSITION: usize = 256;
/// The most segments of a composition.
pub const MAX_SEGMENTS: usize = 64;
/// The most candidates of an answer.
pub const MAX_CANDIDATES: usize = 256;
/// The longest candidate, in characters.
pub const MAX_CANDIDATE: usize = 32;
/// The longest name of a mode, in characters.
pub const MAX_MODE: usize = 8;
/// The most selection keys, which is the most candidates a page has.
pub const MAX_KEYS: usize = 10;
/// The longest text of labels, in characters.
pub const MAX_LABELS: usize = 512;
/// The longest message, which Warpine refuses past it.
const MAX_MESSAGE: usize = 64 * 1024;
/// Longer than any request there is.
const MAX_REQUEST: usize = 64;

const HELLO: u8 = 1;
const FOCUS: u8 = 2;
const KEY: u8 = 3;
const ANSWER: u8 = 4;
const CHOOSE: u8 = 9;

pub(crate) const SHIFT: u16 = 0x08;
pub(crate) const CTRL: u16 = 0x10;
pub(crate) const ALT: u16 = 0x20;
pub(crate) const KEYUP: u16 = 0x40;

/// A key, as `WM_CHAR` tells it, with its character in Unicode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Key {
    /// `KC_*`.
    pub flags: u16,
    /// `VK_*`, 0 for none.
    pub vk: u16,
    pub scan: u8,
    /// The character the key types in the keyboard's layout.
    pub ch: Option<char>,
}

impl Key {
    /// It is let go, not pressed.
    pub fn released(&self) -> bool { self.flags & KEYUP != 0 }
    pub fn shift(&self) -> bool { self.flags & SHIFT != 0 }
    /// Ctrl or Alt is down: a shortcut, no text.
    pub fn shortcut(&self) -> bool { self.flags & (CTRL | ALT) != 0 }
}

/// How a part of a composition is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// As typed.
    Raw = 0,
    Converted = 1,
    /// The one being converted.
    Selected = 2,
}

/// The whole state after a request: what is left out is not there any more.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    /// The key was for the engine: the program does not get it.
    pub taken: bool,
    /// Text for the program, which gets it before a key that is not taken.
    pub commit: String,
    /// The text being composed; empty for none.
    pub composition: String,
    /// The cursor in it, in characters from its start.
    pub cursor: usize,
    /// Its parts, each with its length in characters: all of it, or none.
    pub segments: Vec<(usize, Kind)>,
    pub candidates: Vec<String>,
    /// The chosen candidate's index; 0 when there are none.
    pub selected: usize,
    /// What the mode indicator shows, such as `あ`.
    pub mode: String,
    /// The keys that take the candidates of a page, in their order: Warpine
    /// labels them so, and lists as many to a page. Empty for `123456789`.
    pub keys: String,
}

impl Answer {
    /// What Warpine would refuse, and give the engine up for.
    pub fn check(&self) -> Result<(), &'static str> {
        let text = |s: &str, most: usize| s.chars().count() <= most && !s.chars().any(char::is_control);
        let composed = self.composition.chars().count();
        // Lengths of nothing are no segments, and none may be too long to add.
        let covered = self.segments.iter().try_fold(0usize, |n, &(chars, _)| if chars == 0 { None } else { n.checked_add(chars) });
        if !text(&self.commit, MAX_COMMIT) { return Err("the committed text is too long or has a control character"); }
        if !text(&self.composition, MAX_COMPOSITION) { return Err("the composition is too long or has a control character"); }
        if self.cursor > composed { return Err("the cursor is past the composition"); }
        if self.segments.len() > MAX_SEGMENTS || !self.segments.is_empty() && covered != Some(composed) {
            return Err("the segments are too many or do not cover the composition");
        }
        if self.candidates.len() > MAX_CANDIDATES || self.candidates.iter().any(|c| !text(c, MAX_CANDIDATE)) {
            return Err("the candidates are too many, or one is too long or has a control character");
        }
        if self.selected >= self.candidates.len().max(1) { return Err("the chosen candidate is none of them"); }
        if !text(&self.mode, MAX_MODE) { return Err("the mode's name is too long or has a control character"); }
        if !text(&self.keys, MAX_KEYS) { return Err("the selection keys are too many or have a control character"); }
        Ok(())
    }

    fn message(&self, seq: u32) -> Result<Vec<u8>, &'static str> {
        self.check()?;
        let mut m = Vec::from([ANSWER]);
        m.extend(seq.to_le_bytes());
        m.push(u8::from(self.taken));
        text(&mut m, &self.commit);
        text(&mut m, &self.composition);
        short(&mut m, self.cursor);
        short(&mut m, self.segments.len());
        for &(chars, kind) in &self.segments {
            short(&mut m, chars);
            m.push(kind as u8);
        }
        short(&mut m, self.candidates.len());
        for c in &self.candidates { text(&mut m, c); }
        short(&mut m, self.selected);
        text(&mut m, &self.mode);
        text(&mut m, &self.keys);
        if m.len() > MAX_MESSAGE { return Err("the answer is too long"); }
        Ok(m)
    }
}

/// `check` has bounded every number that comes here.
fn short(m: &mut Vec<u8>, n: usize) { m.extend(u16::try_from(n).unwrap_or(u16::MAX).to_le_bytes()); }

fn text(m: &mut Vec<u8>, s: &str) {
    short(m, s.len());
    m.extend(s.as_bytes());
}

/// An input method engine. Each call is answered with the whole state after
/// it, within a second: a later answer is no longer waited for, and the
/// engine is started afresh.
pub trait Engine {
    /// The focus is in a new text field (`text`), or in none: what was being
    /// composed is over, and a commit in the answer goes nowhere.
    fn focus(&mut self, text: bool) -> Answer;
    /// A key was pressed or let go in a text field.
    fn key(&mut self, key: Key) -> Answer;
    /// The user pointed at candidate `index` of the last answer.
    fn choose(&mut self, index: usize) -> Answer;
    /// What the keys of the keyboard on the screen are labelled with, beside
    /// their letters: words apart by spaces, each a key's character and its
    /// label (`1ㄅ qㄆ`). Asked once, first of all.
    fn labels(&self) -> String { String::new() }
}

/// Why an engine stopped serving, but for the end of its requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Reading a request failed with this OS/2 error code.
    Read(u32),
    /// Writing an answer failed with this OS/2 error code.
    Write(u32),
    /// The requests ended within one.
    Short,
    /// A request this version does not know.
    Unknown,
    /// The engine's own answer breaks a rule: which.
    Answer(&'static str),
}

/// Answer the requests of `read` with `engine`'s answers to `write`, until
/// the requests end. Both do as `DosRead` and `DosWrite`: how much of the
/// buffer they filled or took (0 is the end), or an OS/2 error code.
pub fn serve(engine: &mut impl Engine, mut read: impl FnMut(&mut [u8]) -> Result<usize, u32>,
             mut write: impl FnMut(&[u8]) -> Result<usize, u32>) -> Result<(), Stop> {
    let mut buffer = [0u8; MAX_REQUEST];
    loop {
        let mut length = [0u8; 4];
        if !fill(&mut read, &mut length)? { return Ok(()); }
        let request = usize::try_from(u32::from_le_bytes(length)).ok().and_then(|n| buffer.get_mut(..n)).ok_or(Stop::Unknown)?;
        if !fill(&mut read, request)? { return Err(Stop::Short); }
        let message = match *request {
            [HELLO, _, _, _, _] => {
                let mut m = Vec::from([HELLO]);
                m.extend(VERSION.to_le_bytes());
                let labels = engine.labels();
                if labels.chars().any(char::is_control) || labels.chars().count() > MAX_LABELS { return Err(Stop::Answer("the labels are too long, or have a control character")); }
                text(&mut m, &labels);
                m
            }
            [FOCUS, a, b, c, d, field] => said(engine.focus(field != 0), [a, b, c, d])?,
            [KEY, a, b, c, d, f0, f1, v0, v1, scan, c0, c1, c2, c3] => {
                let ch = char::from_u32(u32::from_le_bytes([c0, c1, c2, c3])).filter(|&ch| ch != '\0');
                said(engine.key(Key { flags: u16::from_le_bytes([f0, f1]), vk: u16::from_le_bytes([v0, v1]), scan, ch }), [a, b, c, d])?
            }
            [CHOOSE, a, b, c, d, i0, i1] => said(engine.choose(u16::from_le_bytes([i0, i1]).into()), [a, b, c, d])?,
            _ => return Err(Stop::Unknown),
        };
        let mut whole = Vec::from(u32::try_from(message.len()).unwrap_or(u32::MAX).to_le_bytes());
        whole.extend(message);
        let mut rest = &whole[..];
        while !rest.is_empty() {
            let n = write(rest).map_err(Stop::Write)?;
            // Nobody listens any more.
            if n == 0 { return Ok(()); }
            rest = rest.get(n..).unwrap_or_default();
        }
    }
}

fn said(answer: Answer, seq: [u8; 4]) -> Result<Vec<u8>, Stop> { answer.message(u32::from_le_bytes(seq)).map_err(Stop::Answer) }

/// Fill all of `buffer`; false when the stream ended before it.
fn fill(read: &mut impl FnMut(&mut [u8]) -> Result<usize, u32>, buffer: &mut [u8]) -> Result<bool, Stop> {
    let mut got = 0;
    while got < buffer.len() {
        match read(&mut buffer[got..]).map_err(Stop::Read)? {
            0 if got == 0 => return Ok(false),
            0 => return Err(Stop::Short),
            n => got += n,
        }
    }
    Ok(true)
}
