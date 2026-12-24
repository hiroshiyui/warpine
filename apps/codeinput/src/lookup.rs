// SPDX-License-Identifier: GPL-3.0-or-later
//! The code lookup itself (ADR-0215, decision 8), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.

use alloc::string::String;
use alloc::vec::Vec;

use super::ime::{Answer, Engine, Key, Kind};

pub const VK_BACKSPACE: u16 = 0x05;
pub const VK_NEWLINE: u16 = 0x08;
pub const VK_SHIFT: u16 = 0x09;
pub const VK_CAPSLOCK: u16 = 0x0E;
pub const VK_ESC: u16 = 0x0F;
pub const VK_SPACE: u16 = 0x10;
/// The numeric keypad's.
pub const VK_ENTER: u16 = 0x1E;

/// How the digits are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Code {
    /// A Unicode code point, `4E2D`.
    #[default]
    Point,
    /// The bytes of the character in UTF-8, `E4B8AD`.
    Utf8,
}

impl Code {
    /// The most digits a code has: `10FFFF`, `F48FBFBF`.
    fn digits(self) -> usize {
        match self { Code::Point => 6, Code::Utf8 => 8 }
    }

    fn name(self) -> &'static str {
        match self { Code::Point => "U+", Code::Utf8 => "UTF-8" }
    }

    fn other(self) -> Code {
        match self { Code::Point => Code::Utf8, Code::Utf8 => Code::Point }
    }
}

/// The character `digits` name, read as `code`. None for a surrogate, a code
/// past `10FFFF`, a control character or one of the code points that never
/// are a character, and for bytes that are not exactly one character's.
pub fn character(digits: &str, code: Code) -> Option<char> {
    if digits.is_empty() || digits.len() > code.digits() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let c = match code {
        Code::Point => char::from_u32(u32::from_str_radix(digits, 16).ok()?)?,
        Code::Utf8 => {
            let nibbles: Vec<u8> = digits.chars().map(|d| d.to_digit(16).and_then(|d| u8::try_from(d).ok())).collect::<Option<_>>()?;
            let (pairs, odd) = nibbles.as_chunks::<2>();
            if !odd.is_empty() { return None; }
            let bytes: Vec<u8> = pairs.iter().map(|[high, low]| high << 4 | low).collect();
            let mut chars = core::str::from_utf8(&bytes).ok()?.chars();
            let c = chars.next()?;
            if chars.next().is_some() { return None; }
            c
        }
    };
    let point = u32::from(c);
    let none = c.is_control() || point & 0xFFFE == 0xFFFE || (0xFDD0..=0xFDEF).contains(&point);
    (!none).then_some(c)
}

/// The engine: what was typed so far, and how it is read.
#[derive(Debug, Default)]
pub struct Lookup {
    /// Upper-case hexadecimal digits.
    digits: String,
    code: Code,
}

impl Lookup {
    fn answer(&self, taken: bool, commit: Option<char>) -> Answer {
        let n = self.digits.len();
        let found = character(&self.digits, self.code);
        Answer {
            taken,
            commit: commit.map(String::from).unwrap_or_default(),
            composition: self.digits.clone(),
            cursor: n,
            segments: if n == 0 { Vec::new() } else { Vec::from([(n, if found.is_some() { Kind::Selected } else { Kind::Raw })]) },
            candidates: found.map(String::from).into_iter().collect(),
            selected: 0,
            mode: self.code.name().into(),
            keys: String::new(),
        }
    }

    /// Commit the character the digits name; digits that name none stay.
    fn commit(&mut self) -> Answer {
        let found = character(&self.digits, self.code);
        if found.is_some() { self.digits.clear(); }
        self.answer(true, found)
    }
}

impl Engine for Lookup {
    fn focus(&mut self, _text: bool) -> Answer {
        self.digits.clear();
        self.answer(false, None)
    }

    fn key(&mut self, key: Key) -> Answer {
        let composing = !self.digits.is_empty();
        if key.released() || matches!(key.vk, VK_SHIFT..=VK_CAPSLOCK) { return self.answer(false, None); }
        // A shortcut is the program's; half a code is not for it.
        if key.shortcut() {
            self.digits.clear();
            return self.answer(false, None);
        }
        match (key.vk, key.ch) {
            // The digits stay and are read the other way.
            (VK_SPACE, _) if key.shift() => {
                self.code = self.code.other();
                self.answer(true, None)
            }
            (VK_SPACE | VK_NEWLINE | VK_ENTER, _) if composing => self.commit(),
            (VK_BACKSPACE, _) if composing => {
                self.digits.pop();
                self.answer(true, None)
            }
            (VK_ESC, _) if composing => {
                self.digits.clear();
                self.answer(true, None)
            }
            (_, Some(c)) if c.is_ascii_hexdigit() => {
                if self.digits.len() < self.code.digits() { self.digits.push(c.to_ascii_uppercase()); }
                self.answer(true, None)
            }
            // No digit: a slip while composing.
            (_, Some(c)) if composing && !c.is_control() => self.answer(true, None),
            // Any other key ends the composition and is the program's.
            _ => {
                self.digits.clear();
                self.answer(false, None)
            }
        }
    }

    fn choose(&mut self, index: usize) -> Answer {
        if index == 0 { self.commit() } else { self.answer(true, None) }
    }
}
