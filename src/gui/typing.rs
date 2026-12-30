// SPDX-License-Identifier: GPL-3.0-or-later
//
// One `WM_CHAR` for a key and the character it types (ADR-0249). SDL tells of
// the key first and of its text in an event of its own; PM's message carries
// the scan code, the virtual key and the character together. A key that will
// type something is held back here until its text comes, or for `TEXT_WAIT`
// when it types nothing after all (a dead key, a key an input method keeps).
//
// Also what a release tells: the character of its key (without `KC_CHAR`, so
// that a program looking for characters does not see it typed twice), and
// `KC_LONEKEY` for a key pressed and released with no other in between.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::loader::constants::KC_LONEKEY;
use crate::loader::pm_input::InputEvent;

/// How long a key waits for its text. SDL reports both at once; the desktop
/// server passes them on one after the other.
const TEXT_WAIT: Duration = Duration::from_millis(20);

/// Most keys whose characters are remembered: more than a hand holds.
const MAX_KEYS: usize = 32;

/// A key press on its way to the input queue.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    scan: u8,
    mp1: u32,
    mp2: u32,
    since: Instant,
}

/// The keyboard between SDL's events and the system input queue.
#[derive(Debug, Default)]
pub struct Typing {
    waiting: Option<Waiting>,
    /// The key pressed last, while no other was pressed or released.
    lone: Option<u8>,
    /// What each key held down typed.
    typed: HashMap<u8, char>,
}

impl Typing {
    /// Key `scan` went down: its `WM_CHAR` parameters, and whether its text
    /// `follows`.
    pub fn down(&mut self, scan: u8, (mp1, mp2): (u32, u32), follows: bool, now: Instant) -> Vec<InputEvent> {
        let mut out: Vec<InputEvent> = self.flush().into_iter().collect();
        if follows { self.waiting = Some(Waiting { scan, mp1, mp2, since: now }); }
        else { out.push(InputEvent::Key { mp1, mp2 }); }
        out
    }

    /// Key `scan` came up.
    pub fn up(&mut self, scan: u8, (mp1, mp2): (u32, u32)) -> Vec<InputEvent> {
        let mut out: Vec<InputEvent> = self.flush().into_iter().collect();
        let mp1 = if self.lone.take() == Some(scan) { mp1 | KC_LONEKEY } else { mp1 };
        out.push(match self.typed.remove(&scan) {
            Some(ch) => InputEvent::Typed { mp1, mp2, ch },
            None => InputEvent::Key { mp1, mp2 },
        });
        out
    }

    /// Any key went down, whoever gets it (`KC_LONEKEY`).
    pub fn note_down(&mut self, scan: u8, repeat: bool) { if !repeat { self.lone = Some(scan); } }

    /// Text was typed: its first character is the waiting key's.
    pub fn text(&mut self, text: &str) -> Vec<InputEvent> {
        let mut chars = text.chars().filter(|ch| !ch.is_control());
        let mut out = Vec::new();
        if let Some(Waiting { scan, mp1, mp2, .. }) = self.waiting.take() {
            out.push(match chars.next() {
                Some(ch) => {
                    if self.typed.len() < MAX_KEYS { self.typed.insert(scan, ch); }
                    InputEvent::Typed { mp1, mp2, ch }
                }
                None => InputEvent::Key { mp1, mp2 },
            });
        }
        out.extend(chars.map(InputEvent::Char));
        out
    }

    /// The waiting key as it is, something else having come.
    pub fn flush(&mut self) -> Option<InputEvent> {
        self.waiting.take().map(|w| InputEvent::Key { mp1: w.mp1, mp2: w.mp2 })
    }

    /// The waiting key, if it has waited long enough at `now`.
    pub fn expired(&mut self, now: Instant) -> Option<InputEvent> {
        if self.deadline()? > now { return None; }
        self.flush()
    }

    /// When the waiting key stops waiting.
    pub fn deadline(&self) -> Option<Instant> { self.waiting.map(|w| w.since + TEXT_WAIT) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u8 = 0x1E;
    const B: u8 = 0x30;

    /// A key and its text are one event, more characters come alone; the
    /// release carries the key's character.
    #[test]
    fn a_key_and_its_character_are_one() {
        let (mut t, now) = (Typing::default(), Instant::now());
        assert!(t.down(A, (4, 0), true, now).is_empty(), "waits for its text");
        assert_eq!(t.text("ab"), [InputEvent::Typed { mp1: 4, mp2: 0, ch: 'a' }, InputEvent::Char('b')]);
        assert_eq!(t.up(A, (5, 0)), [InputEvent::Typed { mp1: 5, mp2: 0, ch: 'a' }]);
        assert_eq!(t.up(A, (5, 0)), [InputEvent::Key { mp1: 5, mp2: 0 }], "once");
        // Text from an input method, no key with it.
        assert_eq!(t.text("日"), [InputEvent::Char('日')]);
    }

    /// A key without text goes on alone: when another comes, or in time.
    #[test]
    fn a_key_without_text_does_not_stay() {
        let (mut t, now) = (Typing::default(), Instant::now());
        t.down(A, (4, 0), true, now);
        assert_eq!(t.down(B, (6, 0), false, now), [InputEvent::Key { mp1: 4, mp2: 0 }, InputEvent::Key { mp1: 6, mp2: 0 }]);
        t.down(A, (4, 0), true, now);
        assert_eq!(t.expired(now), None);
        assert_eq!(t.expired(now + TEXT_WAIT), Some(InputEvent::Key { mp1: 4, mp2: 0 }));
        assert_eq!((t.deadline(), t.flush()), (None, None));
        t.down(A, (4, 0), true, now);
        assert_eq!(t.up(A, (5, 0)).len(), 2, "its press first");
        t.down(A, (4, 0), true, now);
        assert_eq!(t.text("\r"), [InputEvent::Key { mp1: 4, mp2: 0 }], "a control character is none");
    }

    /// KC_LONEKEY: only a key with no other key in between.
    #[test]
    fn a_lone_key_is_told_at_its_release() {
        let mut t = Typing::default();
        t.note_down(A, false);
        t.note_down(A, true);
        assert_eq!(t.up(A, (1, 0)), [InputEvent::Key { mp1: 1 | KC_LONEKEY, mp2: 0 }]);
        t.note_down(A, false);
        t.note_down(B, false);
        assert_eq!(t.up(A, (1, 0)), [InputEvent::Key { mp1: 1, mp2: 0 }]);
        assert_eq!(t.up(B, (1, 0)), [InputEvent::Key { mp1: 1, mp2: 0 }], "A came up in between");
    }
}
