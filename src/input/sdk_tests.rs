// SPDX-License-Identifier: GPL-3.0-or-later

//! The engines' side of the messages (ADR-0215), held to Warpine's: the Rust
//! SDK's `crates/warpine-os2/src/ime_wire.rs` and the code lookup engine's
//! `apps/codeinput/src/lookup.rs`. Both are pure code, tested here as the
//! guest crates have no test runner.

#[path = "../../crates/warpine-os2/src/ime_wire.rs"]
#[allow(dead_code)]
mod ime;
#[path = "../../apps/codeinput/src/lookup.rs"]
#[allow(dead_code)]
mod lookup;

use ime::{serve, Answer, Engine, Key, Kind, Stop, MAX_CANDIDATES, MAX_CANDIDATE, MAX_COMMIT, MAX_COMPOSITION, MAX_MODE, MAX_SEGMENTS};
use lookup::{character, Code, Lookup, VK_BACKSPACE, VK_ENTER, VK_ESC, VK_NEWLINE, VK_SPACE};
use super::proto::{self, EngineMsg, Field, Frames, Request};

/// Both sides' numbers are the same.
#[test]
fn an_engine_s_bounds_are_warpines() {
    assert_eq!(ime::VERSION, proto::VERSION);
    assert_eq!([MAX_COMMIT, MAX_COMPOSITION, MAX_SEGMENTS, MAX_CANDIDATES, MAX_CANDIDATE, MAX_MODE],
        [proto::MAX_COMMIT, proto::MAX_COMPOSITION, proto::MAX_SEGMENTS, proto::MAX_CANDIDATES, proto::MAX_CANDIDATE, proto::MAX_MODE]);
}

/// So are the C interface's, `sdk/include/wrpime.h` and `sdk/libc/wrpime.c`
/// (`samples/we_test_engine` runs them).
#[test]
fn the_c_interfaces_bounds_are_warpines() {
    let header = include_str!("../../sdk/include/wrpime.h");
    let defined = |name: &str| -> usize {
        let line = header.lines().find_map(|l| l.strip_prefix(&format!("#define WRPIME_{name} "))).unwrap_or_else(|| panic!("WRPIME_{name}"));
        line.split_whitespace().next().unwrap().parse().unwrap()
    };
    assert_eq!(["MAX_COMMIT", "MAX_COMPOSITION", "MAX_SEGMENTS", "MAX_CANDIDATES", "MAX_CANDIDATE", "MAX_MODE"].map(defined),
        [proto::MAX_COMMIT, proto::MAX_COMPOSITION, proto::MAX_SEGMENTS, proto::MAX_CANDIDATES, proto::MAX_CANDIDATE, proto::MAX_MODE]);
    assert_eq!(["RAW", "CONVERTED", "SELECTED"].map(defined), [Kind::Raw, Kind::Converted, Kind::Selected].map(|k| k as usize));
    let source = include_str!("../../sdk/libc/wrpime.c");
    assert!(source.contains(&format!("enum {{ VERSION = {} }};", proto::VERSION)));
}

/// Serve `requests` as Warpine frames them, `step` bytes at a time; what
/// was answered as Warpine reads it, and how it ended.
fn asked(engine: &mut impl Engine, requests: &[u8], step: usize) -> (Vec<EngineMsg>, Result<(), Stop>) {
    let (mut rest, mut frames) = (requests, Frames::default());
    let end = serve(engine, |buffer| {
        let n = step.min(buffer.len()).min(rest.len());
        buffer[..n].copy_from_slice(&rest[..n]);
        rest = &rest[n..];
        Ok(n)
    }, |bytes| {
        let n = step.min(bytes.len());
        frames.push(&bytes[..n]);
        Ok(n)
    });
    let mut said = Vec::new();
    while let Some(m) = frames.take().unwrap() { said.push(EngineMsg::decode(&m).expect("a message Warpine takes")); }
    (said, end)
}

fn framed(requests: &[Request]) -> Vec<u8> { requests.iter().flat_map(|r| proto::frame(&r.encode())).collect() }

/// Says back what it was asked.
struct Echo(Vec<String>, Answer);
impl Engine for Echo {
    fn focus(&mut self, text: bool) -> Answer { self.0.push(format!("focus {text}")); self.1.clone() }
    fn key(&mut self, key: Key) -> Answer { self.0.push(format!("{key:?}")); self.1.clone() }
    fn choose(&mut self, index: usize) -> Answer { self.0.push(format!("choose {index}")); self.1.clone() }
}

fn full() -> Answer {
    Answer { taken: true, commit: "です".into(), composition: "日本ka".into(), cursor: 3, segments: vec![(2, Kind::Selected), (2, Kind::Raw)],
             candidates: vec!["日本".into(), "二本".into()], selected: 1, mode: "あ".into() }
}

#[test]
fn an_engine_hears_and_says_what_warpine_does() {
    let key = proto::Key { flags: 0x1B, vk: 7, scan: 30, ch: 'ß'.into() };
    let requests = framed(&[Request::Hello { version: proto::VERSION }, Request::Focus { seq: 1, field: Some(Field::Text) },
        Request::Key { seq: 0x0102_0304, key }, Request::Key { seq: 3, key: proto::Key::default() },
        Request::Choose { seq: 4, index: 258 }, Request::Focus { seq: 5, field: None }]);
    for step in [1, 3, 4096] {
        let mut echo = Echo(Vec::new(), full());
        let (said, end) = asked(&mut echo, &requests, step);
        assert_eq!(end, Ok(()));
        assert_eq!(echo.0, ["focus true".into(), format!("{:?}", Key { flags: 0x1B, vk: 7, scan: 30, ch: Some('ß') }),
            format!("{:?}", Key::default()), "choose 258".into(), "focus false".into()]);
        assert_eq!(said[0], EngineMsg::Hello { version: proto::VERSION });
        let seqs: Vec<u32> = said[1..].iter().map(|m| match m { EngineMsg::Answer { seq, .. } => *seq, m => panic!("{m:?}") }).collect();
        assert_eq!(seqs, [1, 0x0102_0304, 3, 4, 5]);
        let EngineMsg::Answer { answer, .. } = &said[1] else { panic!() };
        assert_eq!((answer.taken, &*answer.commit, &*answer.composition.text, answer.composition.cursor), (true, "です", "日本ka", 3));
        let parts: Vec<(u16, u8)> = answer.composition.segments.iter().map(|s| (s.chars, s.kind as u8)).collect();
        assert_eq!((parts, &*answer.candidates.concat(), answer.selected, &*answer.mode), (vec![(2, 2), (2, 0)], "日本二本", 1, "あ"));
    }
}

/// An answer at every bound is one Warpine takes, and one past it is told
/// to the engine's writer rather than sent.
#[test]
fn an_answer_warpine_would_refuse_is_not_sent() {
    let long = |n: usize| "𠀀".repeat(n);
    let most = Answer { commit: long(MAX_COMMIT), composition: long(MAX_COMPOSITION), cursor: MAX_COMPOSITION, mode: long(MAX_MODE),
        segments: vec![(MAX_COMPOSITION / MAX_SEGMENTS, Kind::Raw); MAX_SEGMENTS], candidates: vec![long(MAX_CANDIDATE); MAX_CANDIDATES],
        selected: MAX_CANDIDATES - 1, taken: true };
    let request = framed(&[Request::Choose { seq: 1, index: 0 }]);
    let (said, end) = asked(&mut Echo(Vec::new(), most.clone()), &request, 4096);
    assert_eq!((said.len(), end), (1, Ok(())));
    type Change = fn(&mut Answer);
    let past: [Change; 11] = [|a| a.commit.push('a'), |a| a.commit = "\n".into(), |a| a.composition.push('a'), |a| a.cursor += 1,
        |a| a.segments[0].0 += 1, |a| a.segments[0].0 = 0, |a| a.segments[0].0 = usize::MAX, |a| a.candidates.push("a".into()),
        |a| a.candidates[7].push('a'), |a| a.selected += 1, |a| a.mode.push('a')];
    for (i, change) in past.iter().enumerate() {
        let mut a = most.clone();
        change(&mut a);
        let (said, end) = asked(&mut Echo(Vec::new(), a), &request, 4096);
        assert!(said.is_empty() && matches!(end, Err(Stop::Answer(_))), "{i}: {end:?}");
    }
}

#[test]
fn an_engine_stops_at_what_it_does_not_know() {
    let end = |bytes: &[u8]| asked(&mut Echo(Vec::new(), Answer::default()), bytes, 4096).1;
    assert_eq!(end(&[]), Ok(()));
    assert_eq!(end(&[1, 0]), Err(Stop::Short));
    assert_eq!(end(&[5, 0, 0, 0, 1, 2]), Err(Stop::Short));
    assert_eq!(end(&[5, 0, 0, 0]), Err(Stop::Short));
    assert_eq!(end(&proto::frame(&[])), Err(Stop::Unknown));
    assert_eq!(end(&proto::frame(&[77, 0, 0, 0, 0])), Err(Stop::Unknown));
    assert_eq!(end(&u32::MAX.to_le_bytes()), Err(Stop::Unknown));
    let one = framed(&[Request::Hello { version: 2 }]);
    let mut left = &one[..];
    let read = |b: &mut [u8]| { let n = b.len().min(left.len()); b[..n].copy_from_slice(&left[..n]); left = &left[n..]; Ok(n) };
    assert_eq!(serve(&mut Lookup::default(), read, |_| Err(109)), Err(Stop::Write(109)));
    assert_eq!(serve(&mut Lookup::default(), |_| Err(6), |b| Ok(b.len())), Err(Stop::Read(6)));
}

#[test]
fn a_code_names_one_character_or_none() {
    for (digits, c) in [("4E2D", '中'), ("4e2d", '中'), ("41", 'A'), ("0041", 'A'), ("10FFFD", '\u{10FFFD}'), ("20000", '𠀀'), ("E9", 'é')] {
        assert_eq!(character(digits, Code::Point), Some(c), "{digits}");
    }
    for digits in ["", "0", "0A", "7F", "9F", "D800", "DFFF", "110000", "FFFFFF", "FFFE", "1FFFF", "FDD0", "FDEF", "0004E2D", "G", "+41"] {
        assert_eq!(character(digits, Code::Point), None, "{digits}");
    }
    for (digits, c) in [("E4B8AD", '中'), ("41", 'A'), ("C3A9", 'é'), ("F0A08080", '𠀀'), ("F48FBFBD", '\u{10FFFD}')] {
        assert_eq!(character(digits, Code::Utf8), Some(c), "{digits}");
    }
    // Cut short, two characters, an overlong one, a surrogate, past the
    // last one, a stray byte, no character.
    for digits in ["", "4", "E4", "E4B8", "E4B8A", "4142", "C080", "E08080", "EDA080", "F4908080", "80", "FF", "0A", "EFBFBF", "4E2D", "E4B8AD4141"] {
        assert_eq!(character(digits, Code::Utf8), None, "{digits}");
    }
    // Every character is found by either code.
    for c in ('\0'..=char::MAX).step_by(97) {
        let bytes: String = c.to_string().bytes().map(|b| format!("{b:02X}")).collect();
        assert_eq!(character(&format!("{:X}", u32::from(c)), Code::Point), character(&bytes, Code::Utf8), "{c:?}");
    }
}

fn typed(ch: char) -> Key { Key { flags: 1, ch: Some(ch), ..Key::default() } }
fn named(vk: u16) -> Key { Key { flags: 2, vk, ..Key::default() } }

#[test]
fn a_code_is_typed_and_committed() {
    let mut e = Lookup::default();
    let shows = |a: &Answer| (a.taken, a.commit.clone(), a.composition.clone(), a.candidates.concat(), a.mode.clone());
    let is = |taken, commit: &str, composition: &str, candidate: &str, mode: &str| (taken, commit.into(), composition.into(), candidate.into(), mode.into());
    assert_eq!(shows(&e.focus(true)), is(false, "", "", "", "U+"));
    // Nothing typed: what is no digit is the program's.
    for key in [typed('x'), typed(' '), named(VK_SPACE), named(VK_NEWLINE), named(VK_BACKSPACE), named(VK_ESC)] {
        assert_eq!(shows(&e.key(key)), is(false, "", "", "", "U+"), "{key:?}");
    }
    for (c, digits, found) in [('4', "4", ""), ('e', "4E", "N"), ('2', "4E2", "Ӣ"), ('d', "4E2D", "中"), ('x', "4E2D", "中")] {
        assert_eq!(shows(&e.key(typed(c))), is(true, "", digits, found, "U+"));
    }
    // A key let go or a modifier changes nothing.
    assert_eq!(shows(&e.key(Key { flags: 0x41, ch: Some('5'), ..Key::default() })), is(false, "", "4E2D", "中", "U+"));
    assert_eq!(shows(&e.key(named(0x09))), is(false, "", "4E2D", "中", "U+"));
    assert_eq!(shows(&e.key(named(VK_SPACE))), is(true, "中", "", "", "U+"));
    // What names no character is not committed, and can be mended.
    for c in "D800".chars() { e.key(typed(c)); }
    for key in [named(VK_SPACE), named(VK_NEWLINE), named(VK_ENTER)] { assert_eq!(shows(&e.key(key)), is(true, "", "D800", "", "U+")); }
    assert_eq!(shows(&e.key(named(VK_BACKSPACE))), is(true, "", "D80", "\u{D80}", "U+"));
    assert_eq!(shows(&e.key(named(VK_ESC))), is(true, "", "", "", "U+"));
    // The other way to read them, which stays.
    for c in "e4b8ad".chars() { e.key(typed(c)); }
    let shift_space = Key { flags: 0x0A, vk: VK_SPACE, ch: Some(' '), scan: 0 };
    assert_eq!(shows(&e.key(shift_space)), is(true, "", "E4B8AD", "中", "UTF-8"));
    assert_eq!(shows(&e.choose(1)), is(true, "", "E4B8AD", "中", "UTF-8"));
    assert_eq!(shows(&e.choose(0)), is(true, "中", "", "", "UTF-8"));
    assert_eq!(shows(&e.choose(0)), is(true, "", "", "", "UTF-8"));
    // No more digits than a code has.
    for c in "f0a0808099".chars() { e.key(typed(c)); }
    assert_eq!(shows(&e.key(named(VK_ENTER))), is(true, "𠀀", "", "", "UTF-8"));
    // A shortcut and an arrow end it, committing nothing; so does the focus.
    for key in [Key { flags: 0x11, ch: Some('a'), ..Key::default() }, named(0x15)] {
        e.key(typed('4'));
        assert_eq!(shows(&e.key(key)), is(false, "", "", "", "UTF-8"), "{key:?}");
    }
    e.key(typed('4'));
    assert_eq!(shows(&e.focus(false)), is(false, "", "", "", "UTF-8"));
}

/// Whatever is typed, the answer is one Warpine takes.
#[test]
fn every_answer_of_the_lookup_is_within_the_bounds() {
    let (mut e, mut n) = (Lookup::default(), 1u32);
    for _ in 0..20_000 {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let r = n >> 8;
        let key = match r % 8 {
            0 => named(VK_SPACE),
            1 => Key { flags: 0x0A, vk: VK_SPACE, ..Key::default() },
            2 => named((r >> 4) as u16 % 64),
            _ => typed(char::from_digit(r >> 4 & 15, 16).unwrap()),
        };
        assert_eq!(e.key(key).check(), Ok(()));
    }
}
