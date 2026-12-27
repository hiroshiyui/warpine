// SPDX-License-Identifier: GPL-3.0-or-later
//! Typing by a [`Table`] (ADR-0228), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host. It
//! does as the specification of Array's inventor says, which also suits
//! Cangjie.

use alloc::string::String;
use alloc::vec::Vec;

use super::ime::{Answer, Engine, Key, Kind, MAX_CANDIDATES};
use super::table::{Table, VACANT};

pub const VK_BACKSPACE: u16 = 0x05;
pub const VK_NEWLINE: u16 = 0x08;
pub const VK_SHIFT: u16 = 0x09;
pub const VK_CAPSLOCK: u16 = 0x0E;
pub const VK_ESC: u16 = 0x0F;
pub const VK_SPACE: u16 = 0x10;
pub const VK_PAGEUP: u16 = 0x11;
pub const VK_PAGEDOWN: u16 = 0x12;
pub const VK_LEFT: u16 = 0x15;
pub const VK_UP: u16 = 0x16;
pub const VK_RIGHT: u16 = 0x17;
pub const VK_DOWN: u16 = 0x18;
/// The numeric keypad's.
pub const VK_ENTER: u16 = 0x1E;

/// The most texts found for a code or a question. Warpine is told of
/// [`MAX_CANDIDATES`] at once, those around the chosen one.
const MOST: usize = 4096;
/// The mode of full-width characters shows before the table's name.
const WIDE: char = '全';

#[derive(Debug)]
pub struct Composer {
    table: Table,
    /// The keys typed so far, `?` and `*` among them.
    typed: String,
    found: Vec<String>,
    selected: usize,
    /// The code is ended, and one of several is to be taken.
    choosing: bool,
    /// It was Space that ended it, so it goes on after a Backspace.
    by_space: bool,
    /// Other characters are typed in full width.
    wide: bool,
}

impl Composer {
    pub fn new(table: Table) -> Composer {
        Composer { table, typed: String::new(), found: Vec::new(), selected: 0, choosing: false, by_space: false, wide: false }
    }

    fn page(&self) -> usize { self.table.select.chars().count().max(1) }
    fn asks(&self) -> bool { self.typed.contains(|c| self.table.asks(c)) }

    /// The first of the texts Warpine is told of: whole pages, so that its
    /// pages are the engine's.
    fn window(&self) -> usize {
        let whole = (MAX_CANDIDATES / self.page()).max(1) * self.page();
        self.selected / whole * whole
    }

    fn answer(&self, taken: bool, commit: String) -> Answer {
        let composition: String = self.typed.chars().map(|c| match c {
            '?' | '*' => String::from(c),
            c => self.table.name(c).map_or_else(|| String::from(c), String::from),
        }).collect();
        let n = composition.chars().count();
        let from = self.window();
        let mut mode = String::new();
        if self.wide { mode.push(WIDE); }
        mode.extend(self.table.mode.chars().take(super::ime::MAX_MODE - usize::from(self.wide)));
        Answer {
            taken, commit, composition, cursor: n,
            segments: if n == 0 { Vec::new() } else { Vec::from([(n, if self.choosing { Kind::Selected } else { Kind::Raw })]) },
            candidates: self.found.iter().skip(from).take(MAX_CANDIDATES / self.page() * self.page()).cloned().collect(),
            selected: self.selected - from,
            mode,
            keys: self.table.select.clone(),
        }
    }

    fn state(&self, taken: bool) -> Answer { self.answer(taken, String::new()) }

    fn clear(&mut self) {
        self.typed.clear();
        self.typing();
    }

    /// What is offered while the code is typed.
    fn typing(&mut self) {
        self.choosing = false;
        self.by_space = false;
        self.found = if self.typed.is_empty() { Vec::new() }
            else if self.asks() { self.table.search(&self.typed, MOST) }
            else { self.table.quick(&self.typed, MOST) };
        self.selected = self.first_from(0);
    }

    /// The first place from `at` on that holds a text, or else `at`.
    fn first_from(&self, at: usize) -> usize {
        self.found.iter().skip(at).position(|t| t != VACANT).map_or(at, |i| at + i)
    }

    /// What the ended code stands for takes the list's place. The choice made
    /// while typing holds for the same list.
    fn list_ended(&mut self) {
        let found = if self.asks() { self.table.search(&self.typed, MOST) } else { self.table.exact(&self.typed, MOST) };
        if found != self.found { self.selected = 0; }
        self.found = found;
    }

    /// The code is ended: its one text is typed, several are to choose from,
    /// and a code that stands for nothing is given up.
    fn end(&mut self) -> Answer {
        self.list_ended();
        self.choosing = self.found.len() > 1;
        if self.choosing { return self.state(true); }
        let commit = self.found.pop().unwrap_or_default();
        self.clear();
        self.answer(true, commit)
    }

    /// Type candidate `index`; where there is none, or its place is empty,
    /// nothing changes.
    fn take(&mut self, index: usize) -> Answer {
        match self.found.get(index) {
            Some(text) if text != VACANT => {
                let commit = text.clone();
                self.clear();
                self.answer(true, commit)
            }
            _ => self.state(true),
        }
    }

    /// Move the choice by `by`, round the list.
    fn turn(&mut self, by: isize) -> Answer {
        let n = self.found.len();
        if let (Ok(at), Ok(count)) = (isize::try_from(self.selected), isize::try_from(n)) && n > 0 {
            // Over the empty places, which are at most all of them.
            let place = |i: isize| usize::try_from((at + by * i).rem_euclid(count)).unwrap_or(0);
            self.selected = (1..=count).map(place).find(|&i| self.found[i] != VACANT).unwrap_or(self.selected);
        }
        self.state(true)
    }

    /// Show the page `by` pages on, round the list, its first one chosen.
    fn turn_page(&mut self, by: isize) -> Answer {
        let page = self.page();
        let pages = self.found.len().div_ceil(page);
        if let (Ok(at), Ok(count)) = (isize::try_from(self.selected / page), isize::try_from(pages)) && pages > 0 {
            self.selected = usize::try_from((at + by).rem_euclid(count)).unwrap_or(0) * page;
            self.selected = self.first_from(self.selected);
        }
        self.state(true)
    }

    fn space(&mut self) -> Answer {
        if !self.choosing {
            let answer = self.end();
            self.by_space = self.choosing;
            answer
        }
        else if self.found.len() > self.page() { self.turn_page(1) }
        else { self.take(self.selected) }
    }

    /// The place `c` takes on the page that shows, as the list counts.
    fn chosen_by(&self, c: char) -> Option<usize> {
        let at = self.table.select.chars().position(|k| k == c)?;
        Some(self.selected / self.page() * self.page() + at)
    }

    /// `c` begins a code or goes on with one: some code has it next, or it is
    /// an asking `?` or `*`; a slip in the middle of a code is a key too.
    fn joins(&self, c: char) -> bool {
        if self.table.asks(c) && (!self.typed.is_empty() || self.table.name(c).is_some()) {
            let other = if c == '?' { '*' } else { '?' };
            return !self.typed.contains(other) && !(c == '*' && self.typed.contains('*'));
        }
        self.leads(c) || (!self.typed.is_empty() && self.table.name(c).is_some())
    }

    fn leads(&self, c: char) -> bool {
        let mut next = self.typed.clone();
        next.push(c);
        self.table.leads(&next)
    }

    /// A character key.
    fn character(&mut self, typed: char) -> Answer {
        let c = self.table.key(typed);
        // A capital letter is the program's, unless the table tells them apart.
        let known = c == typed && self.joins(c);
        if self.typed.is_empty() {
            if !known { return self.other(typed); }
            return self.add(c);
        }
        let place = self.chosen_by(typed);
        if self.choosing {
            if let Some(i) = place { return self.take(i); }
            // Whoever types on wants the one that is chosen.
            let commit = self.found.get(self.selected).cloned().unwrap_or_default();
            self.clear();
            let known = c == typed && self.joins(c);
            let mut a = if known { self.add(c) } else { self.other(typed) };
            a.commit.insert_str(0, &commit);
            return a;
        }
        // A selection key that a code has next is that code's: `w1`.
        if let Some(i) = place && !self.leads(c) { return self.take(i); }
        // A key that ends codes but not this one, such as a comma, takes the
        // chosen one of what it stands for, and is then typed itself.
        if self.table.ends.contains(c) && !self.leads(c) && !self.table.asks(c) {
            self.list_ended();
            let commit = self.found.get(self.selected).cloned().unwrap_or_default();
            self.clear();
            let mut a = self.character(typed);
            a.commit.insert_str(0, &commit);
            return a;
        }
        if known { self.add(c) } else { self.state(true) }
    }

    fn add(&mut self, c: char) -> Answer {
        let longest = self.typed.chars().count() >= self.table.longest;
        if longest { return self.state(true); }
        self.typed.push(c);
        // The digit of a symbol page ends its code, as an end key does.
        if !self.table.asks(c) && (self.table.ends.contains(c) || (self.table.name(c).is_none() && !self.table.goes_on(&self.typed))) { return self.end(); }
        self.typing();
        self.state(true)
    }

    /// A character the table does not use, while nothing is composed.
    fn other(&self, c: char) -> Answer {
        match wide(c).filter(|_| self.wide) {
            Some(w) => self.answer(true, w.into()),
            None => self.state(false),
        }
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

impl Engine for Composer {
    fn labels(&self) -> String { self.table.labels() }

    fn focus(&mut self, _text: bool) -> Answer {
        self.clear();
        self.state(false)
    }

    fn key(&mut self, key: Key) -> Answer {
        if key.released() || matches!(key.vk, VK_SHIFT..=VK_CAPSLOCK) { return self.state(false); }
        // A shortcut is the program's; half a code is not for it.
        if key.shortcut() {
            self.clear();
            return self.state(false);
        }
        let composing = !self.typed.is_empty();
        match key.vk {
            VK_SPACE if key.shift() => {
                self.wide = !self.wide;
                self.state(true)
            }
            VK_SPACE if composing => self.space(),
            VK_SPACE => self.other(' '),
            _ if !composing => match key.ch {
                Some(c) if !c.is_control() => self.character(c),
                _ => self.state(false),
            },
            VK_NEWLINE | VK_ENTER => self.take(self.selected),
            VK_BACKSPACE => {
                // Back to the code before it was ended by Space.
                if !self.by_space { self.typed.pop(); }
                self.typing();
                self.state(true)
            }
            VK_ESC => {
                self.clear();
                self.state(true)
            }
            VK_PAGEDOWN => self.turn_page(1),
            VK_PAGEUP => self.turn_page(-1),
            VK_RIGHT if key.shift() => self.turn_page(1),
            VK_LEFT if key.shift() => self.turn_page(-1),
            VK_DOWN => self.turn(1),
            VK_UP => self.turn(-1),
            _ => match key.ch {
                Some(c) if !c.is_control() => self.character(c),
                // Any other key ends the composition and is the program's.
                _ => {
                    self.clear();
                    self.state(false)
                }
            },
        }
    }

    fn choose(&mut self, index: usize) -> Answer { self.take(self.window().saturating_add(index)) }
}
