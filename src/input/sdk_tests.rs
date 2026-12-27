// SPDX-License-Identifier: GPL-3.0-or-later

//! The engines' side of the messages (ADR-0215), held to Warpine's: the Rust
//! SDK's `crates/warpine-os2/src/ime_wire.rs`, the code lookup engine's
//! `apps/codeinput/src/lookup.rs` and the table engine's
//! `apps/tableinput/src/` (`table.rs`, `compose.rs`), and the file of the Bopomofo engine's learned
//! words, `apps/bopomofo/src/saved.rs`, and the Pinyin engine's `apps/pinyin/src/`. All are pure code, tested here as the
//! guest crates have no test runner.

#[path = "../../crates/warpine-os2/src/ime_wire.rs"]
#[allow(dead_code)]
mod ime;
#[path = "../../apps/codeinput/src/lookup.rs"]
#[allow(dead_code)]
mod lookup;
#[path = "../../apps/tableinput/src/table.rs"]
#[allow(dead_code)]
mod table;
#[path = "../../apps/tableinput/src/compose.rs"]
#[allow(dead_code)]
mod compose;
#[path = "../../apps/bopomofo/src/saved.rs"]
mod saved;
/// The Pinyin engine's.
#[allow(dead_code)]
#[path = "../../apps/pinyin/src"]
mod pinyin {
    use super::ime;
    pub mod words;
    pub mod convert;
    pub mod learned;
    pub mod compose;
}

use ime::{serve, Answer, Engine, Key, Kind, Stop, MAX_CANDIDATES, MAX_CANDIDATE, MAX_COMMIT, MAX_COMPOSITION, MAX_KEYS, MAX_LABELS, MAX_MODE, MAX_SEGMENTS};
use lookup::{character, Code, Lookup, VK_BACKSPACE, VK_ENTER, VK_ESC, VK_NEWLINE, VK_SPACE};
use super::proto::{self, EngineMsg, Field, Frames, Request};

/// Both sides' numbers are the same.
#[test]
fn an_engine_s_bounds_are_warpines() {
    assert_eq!(ime::VERSION, proto::VERSION);
    assert_eq!([MAX_COMMIT, MAX_COMPOSITION, MAX_SEGMENTS, MAX_CANDIDATES, MAX_CANDIDATE, MAX_MODE, MAX_KEYS, MAX_LABELS],
        [proto::MAX_COMMIT, proto::MAX_COMPOSITION, proto::MAX_SEGMENTS, proto::MAX_CANDIDATES, proto::MAX_CANDIDATE, proto::MAX_MODE, proto::MAX_KEYS, proto::MAX_LABELS]);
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
    assert_eq!(["MAX_COMMIT", "MAX_COMPOSITION", "MAX_SEGMENTS", "MAX_CANDIDATES", "MAX_CANDIDATE", "MAX_MODE", "MAX_KEYS", "MAX_LABELS"].map(defined),
        [proto::MAX_COMMIT, proto::MAX_COMPOSITION, proto::MAX_SEGMENTS, proto::MAX_CANDIDATES, proto::MAX_CANDIDATE, proto::MAX_MODE, proto::MAX_KEYS, proto::MAX_LABELS]);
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
    fn labels(&self) -> String { "1ㄅ".into() }
    fn focus(&mut self, text: bool) -> Answer { self.0.push(format!("focus {text}")); self.1.clone() }
    fn key(&mut self, key: Key) -> Answer { self.0.push(format!("{key:?}")); self.1.clone() }
    fn choose(&mut self, index: usize) -> Answer { self.0.push(format!("choose {index}")); self.1.clone() }
}

fn full() -> Answer {
    Answer { taken: true, commit: "です".into(), composition: "日本ka".into(), cursor: 3, segments: vec![(2, Kind::Selected), (2, Kind::Raw)],
             candidates: vec!["日本".into(), "二本".into()], selected: 1, mode: "あ".into(), keys: "asdf".into() }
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
        assert_eq!(said[0], EngineMsg::Hello { version: proto::VERSION, labels: "1ㄅ".into() });
        let seqs: Vec<u32> = said[1..].iter().map(|m| match m { EngineMsg::Answer { seq, .. } => *seq, m => panic!("{m:?}") }).collect();
        assert_eq!(seqs, [1, 0x0102_0304, 3, 4, 5]);
        let EngineMsg::Answer { answer, .. } = &said[1] else { panic!() };
        assert_eq!((answer.taken, &*answer.commit, &*answer.composition.text, answer.composition.cursor), (true, "です", "日本ka", 3));
        let parts: Vec<(u16, u8)> = answer.composition.segments.iter().map(|s| (s.chars, s.kind as u8)).collect();
        assert_eq!((parts, &*answer.candidates.concat(), answer.selected, &*answer.mode, &*answer.keys), (vec![(2, 2), (2, 0)], "日本二本", 1, "あ", "asdf"));
    }
}

/// An answer at every bound is one Warpine takes, and one past it is told
/// to the engine's writer rather than sent.
#[test]
fn an_answer_warpine_would_refuse_is_not_sent() {
    let long = |n: usize| "𠀀".repeat(n);
    let most = Answer { commit: long(MAX_COMMIT), composition: long(MAX_COMPOSITION), cursor: MAX_COMPOSITION, mode: long(MAX_MODE), keys: long(MAX_KEYS),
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

/// The table of one of the packages in `apps/tableinput/tables`.
fn table_of(name: &str) -> table::Table {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("apps/tableinput/tables").join(name);
    table::Table::parse(&std::fs::read(&file).unwrap()).unwrap_or_else(|bad| panic!("{name}: {bad:?}"))
}

/// What `keys` give, in words: characters, `_` for Space, `<` Backspace,
/// `^` Esc, `|` Enter, `+` and `-` for a page on and back, `↓`
/// Down, `~` Shift+Space.
/// What is committed, then what is left: the composition and the page.
fn spelt(engine: &mut compose::Composer, keys: &str) -> String {
    let mut said = String::new();
    let mut last = engine.focus(true);
    for k in keys.chars() {
        let special = |vk: u16, flags: u16| Key { vk, flags, scan: 0, ch: None };
        let key = match k {
            '_' => special(VK_SPACE, 0),
            '~' => special(VK_SPACE, 0x08),
            '<' => special(VK_BACKSPACE, 0),
            '^' => special(VK_ESC, 0),
            '|' => special(VK_NEWLINE, 0),
            '+' => special(compose::VK_PAGEDOWN, 0),
            '\u{2013}' => special(compose::VK_PAGEUP, 0),
            '↓' => special(compose::VK_DOWN, 0),
            c => Key { ch: Some(c), ..special(0, 0) },
        };
        last = engine.key(key);
        last.check().unwrap();
        said += &last.commit;
        // What the program gets after it.
        if !last.taken { said.push(k); }
    }
    if last.composition.is_empty() { return said; }
    let page = last.keys.chars().count();
    let shown: Vec<&str> = last.candidates.iter().skip(last.selected / page * page).take(page).map(|c| &**c).collect();
    format!("{said}[{}]{}", last.composition, shown.concat())
}

#[test]
fn a_table_is_read_whoever_made_it() {
    use table::{Bad, Table};
    let t = Table::parse("\u{FEFF}%gen_inp\r\n# a remark\r\n%cname 漁村符號輸入法表格\r\n%selkey 12345678901234\r\n%keyname begin\r\nA 日\r\n# ＃\r\n%keyname end\r\n\
        %junk begin\r\nx y\r\n%junk end\r\n%chardef begin\r\nAB  明 天 \r\nab\t冐\r\n# not a code\r\n# ＃\r\nlonely\r\nabcdefghijklmnopq 長\r\n%chardef end".as_bytes()).unwrap();
    assert_eq!((&*t.mode, &*t.select, t.longest), ("漁村符號輸入法表", "1234567890", 2));
    assert_eq!((t.exact("ab", 9), t.exact("#", 9), t.exact("x", 9)), (vec!["明 天".to_string(), "冐".into()], vec!["＃".into()], vec![]));
    assert_eq!((t.name('a'), t.name('b'), t.leads("a"), t.leads("b")), (Some("日"), None, true, false));
    let cased = Table::parse(b"%chardef begin\nA x\na y\n%chardef end\n%keep_key_case").unwrap();
    assert_eq!((cased.exact("A", 9), cased.exact("a", 9)), (vec!["x".to_string()], vec!["y".into()]));
    assert_eq!(Table::parse(b"\xFF").unwrap_err(), Bad::Encoding);
    assert_eq!(Table::parse(b"%chardef begin\n%chardef end").unwrap_err(), Bad::Empty);
    // Cut anywhere, it is a table or none.
    let whole = include_bytes!("../../apps/tableinput/tables/array30.cin");
    for n in 0..2000 {
        for part in [&whole[..n], &whole[n..n + 3000]] { let _ = Table::parse(String::from_utf8_lossy(part).as_bytes()); }
    }
}

#[test]
fn cangjie_is_typed_by_its_table() {
    let mut c = compose::Composer::new(table_of("cangjie3.cin"));
    assert_eq!(spelt(&mut c, "om_"), "[人一]仝仜", "one of several");
    assert_eq!(spelt(&mut c, "om__"), "仝");
    assert_eq!(spelt(&mut c, "om_2"), "仜");
    assert_eq!(spelt(&mut c, "om2"), "仜", "before the code is ended");
    assert_eq!(spelt(&mut c, "om_hqi_"), "仝我", "typing on takes the first");
    assert_eq!(spelt(&mut c, "om_!"), "仝!");
    assert_eq!(spelt(&mut c, "om_<"), "[人一]仝仜", "back to the code");
    assert_eq!(spelt(&mut c, "ab<"), "[日]日曰");
    assert_eq!(spelt(&mut c, "h?_<"), spelt(&mut c, "h?"), "the question stays");
    spelt(&mut c, "om");
    c.key(Key { vk: compose::VK_DOWN, ..Key::default() });
    assert_eq!((c.key(Key { vk: VK_SPACE, ..Key::default() }).selected, &*c.key(Key { vk: VK_SPACE, ..Key::default() }).commit), (1, "仜"), "the choice stays");
    assert_eq!(spelt(&mut c, "zzzzz_"), "", "no such code");
    assert_eq!(spelt(&mut c, "aB!^x "), "[難]˙ˉˊˇˋ", "a slip is no key, and Esc gives up");
    assert_eq!(spelt(&mut c, "A1?_"), "A1? ".replace(' ', "_"), "the program's");
    assert_eq!(spelt(&mut c, "~A1?_~A"), "Ａ１？\u{3000}A");
    // h?i: one key between; h*i: at least one.
    for asked in ["hq*", "h?i", "h*i"] {
        spelt(&mut c, asked);
        assert!(c.key(Key { flags: 0x40, ..Key::default() }).candidates.contains(&"我".into()), "{asked}");
    }
}

/// A composer of a table with these heads, keys and codes.
fn composer(head: &str, names: &str, codes: &str) -> compose::Composer {
    let file = format!("{head}\n%keyname begin\n{names}\n%keyname end\n%chardef begin\n{codes}\n%chardef end\n");
    compose::Composer::new(table::Table::parse(file.as_bytes()).unwrap())
}

/// OpenVanilla's table of the fifth generation, which a user packs: codes in
/// capitals behind spaces, signs that are codes of their own and end one.
#[test]
fn a_table_written_as_openvanillas_cangjie_5_types() {
    let mut c = composer("%gen_inp\n%cname 倉頡五代\n%selkey 1234567890\n%endkey ,./:?*-", "h 竹\nq 手\ni 戈\n, ，\n: ：\n? ？\n* ＊\n- －",
        ",     ，\n:     ：\n:     ；\n?     ？\n*     ＊\nHQI     我\nI     戈\nI     弋");
    assert_eq!((&*spelt(&mut c, "hqi_"), &*spelt(&mut c, "hqi")), ("我", "[竹手戈]我"));
    assert_eq!(spelt(&mut c, "i,"), "戈，", "a sign takes what is composed");
    assert_eq!(spelt(&mut c, "i↓,"), "弋，", "and the choice made there");
    assert_eq!(spelt(&mut c, "hq,"), "，", "and a code of nothing is given up");
    assert_eq!(spelt(&mut c, "i:"), "戈[：]：；");
    assert_eq!((&*spelt(&mut c, "?"), &*spelt(&mut c, "*"), &*spelt(&mut c, "i?")), ("？", "＊", "戈？"), "they do not ask here");
    assert_eq!((&*spelt(&mut c, "-"), &*spelt(&mut c, "i-")), ("-", "戈-"), "an end key without a code is the program's");
}

#[test]
fn keys_without_a_name_are_keys() {
    let mut c = composer("", "", "a 甲\nab 乙\nabc 丙");
    assert_eq!((&*spelt(&mut c, "a"), &*spelt(&mut c, "a_"), &*spelt(&mut c, "ab_"), &*spelt(&mut c, "abc")), ("[a]甲", "甲", "乙", "丙"));
    assert_eq!(spelt(&mut c, "a?_"), "乙", "and are asked for");
}

/// Every text of a code can be reached, however many it has.
#[test]
fn a_code_of_many_texts_turns_through_them_all() {
    let codes: String = (0..330).map(|i| format!("a {i}\n")).collect();
    let mut c = composer("%selkey 1234567890", "a A", &codes);
    assert_eq!(spelt(&mut c, &format!("a_{}5", "+".repeat(25))), "254");
    assert_eq!(spelt(&mut c, &format!("a_{}9", "+".repeat(32))), "328");
    assert_eq!(spelt(&mut c, &format!("a_{}|", "+".repeat(33))), "0", "round");
    spelt(&mut c, "a_\u{2013}");
    assert_eq!(c.choose(79).commit, "329", "as Warpine counts what it shows");
}

/// Whatever the table and the keys, no answer is one Warpine refuses, which
/// would end the engine (`spelt` checks each).
#[test]
fn no_table_makes_an_answer_that_is_refused() {
    let long = "長".repeat(40);
    for (head, names, codes) in [
        ("%selkey a\n%endkey ab?*", "a \nb B\n? Q", "a ⎔\nb ⎔\nab x\n?? y\n%z w".to_string()),
        ("%selkey ,,,,\n%cname \u{1}\n%quickkey begin\na ⎔\na ⎔\na x\n%quickkey end", "a 一二三四五六七八九十", format!("a {long}\naaaaaaaaaaaaaaaa y\na z")),
        ("%keep_key_case\n%prompt 一二三四五六七八九十\n%endkey a", "A x", "a 1\nA 2\n* 3".to_string()),
    ] {
        let mut c = composer(head, names, &codes);
        let keys: Vec<char> = "ab?*A,_<|+\u{2013}~".chars().collect();
        // Every four keys, one after the other.
        for n in 0..keys.len().pow(4) {
            let four: String = (0..4).map(|i| keys[n / keys.len().pow(i) % keys.len()]).collect();
            spelt(&mut c, &four);
        }
        spelt(&mut c, &"a".repeat(40));
    }
}

#[test]
fn array_is_typed_as_its_inventor_says() {
    let mut a = compose::Composer::new(table_of("array30.cin"));
    // Short codes at one and two keys, taken by a digit, `0` the tenth.
    assert_eq!(spelt(&mut a, "a"), "[1-]一到聽現政弄兩而面要");
    assert_eq!((&*spelt(&mut a, "a2"), &*spelt(&mut a, "a0"), &*spelt(&mut a, "a_")), ("到", "要", "一"));
    // 針羊并 (his example): one page, Space or 1 takes the first.
    assert_eq!(spelt(&mut a, "if_"), "[8⇡4-]針羊并");
    assert_eq!((&*spelt(&mut a, "if__"), &*spelt(&mut a, "if_1"), &*spelt(&mut a, "if_3")), ("針", "針", "并"));
    assert_eq!(spelt(&mut a, "if_4"), "[8⇡4-]針羊并", "no fourth, and no digit typed");
    // Special codes.
    assert_eq!((&*spelt(&mut a, "ak_"), &*spelt(&mut a, "hg_"), &*spelt(&mut a, "hgd_")), ("大", "哈", "疗"));
    // The symbol pages: ten to a page, Space turns it, round.
    assert_eq!(spelt(&mut a, "w1"), "[2⇡1]，、。．‧；：？！︰");
    assert_eq!(spelt(&mut a, "w19"), "！");
    assert_eq!(spelt(&mut a, "w1_"), "[2⇡1]…‥﹐﹑﹒·﹔﹕﹖﹗");
    assert_eq!(spelt(&mut a, "w1___"), spelt(&mut a, "w1"));
    assert_eq!(spelt(&mut a, "w1\u{2013}"), spelt(&mut a, "w1++"));
    assert_eq!(spelt(&mut a, "w1<"), "[2⇡]女⎔⎔⎔⎔⎔⎔⎔⎔⎔");
    assert_eq!(spelt(&mut a, "hg3"), "[6-5-]哈", "an empty page");
    // An empty place is not chosen, and not typed.
    assert_eq!(spelt(&mut a, ",a|").chars().count(), 1);
    assert_eq!(spelt(&mut a, ",,2"), "[8⇣8⇣]炎⎔⎔⎔⎔⎔榮⎔⎔⎔");
    // Asking: 勁 by a?q?, 坑望境壅諜 by *rys, 坑 (rys) not by r*s.
    let all = |a: &mut compose::Composer, keys: &str| { spelt(a, keys); a.key(Key { flags: 0x40, ..Key::default() }).candidates };
    let found = |c: &[String], s: &str| s.chars().filter(|x| c.iter().any(|c| *c == x.to_string())).collect::<String>();
    assert_eq!(found(&all(&mut a, "a?q?"), "勁"), "勁");
    assert_eq!(found(&all(&mut a, "*rys"), "坑望境壅諜"), "坑望境壅諜");
    assert_eq!(found(&all(&mut a, "ry*s"), "坑境"), "境");
    assert_eq!(spelt(&mut a, "r?*"), spelt(&mut a, "r?"), "not both in one");
}

/// The older Array, whose digits are keys: signs choose (its table).
#[test]
fn array_with_40_keys_chooses_by_signs() {
    let mut a = compose::Composer::new(table_of("array40.cin"));
    // 一, 中文 and 你我, by their codes.
    assert_eq!(["a_", ";d_", "yx_", "2jc_", "sf9_"].map(|k| spelt(&mut a, k)), ["一", "中", "文", "你", "我"]);
    // Two of one code: the signs in their order.
    assert_eq!((&*spelt(&mut a, "aadd'"), &*spelt(&mut a, "aadd[")), ("亓", "刓"));
    // The pages of signs: a sign ends the code, the next takes one.
    assert_eq!((&*spelt(&mut a, "h''"), &*spelt(&mut a, "h']"), &*spelt(&mut a, "8=[")), ("，", "。", "ㄆ"));
    // A sign alone is the program's.
    assert!(!a.key(typed('[')).taken && !a.key(typed('-')).taken);
}

/// A table whose digits are keys: signs choose and end a code.
#[test]
fn signs_choose_where_digits_are_keys() {
    let file = "%cname 數\n%selkey '[]\n%endkey '[]\n%keyname begin\na 1-\n9 9_\n%keyname end\n%chardef begin\na 正\na 耳\na9 貳\na' ，\na' 、\na' 。\n%chardef end\n";
    let mut a = compose::Composer::new(table::Table::parse(file.as_bytes()).unwrap());
    assert_eq!(spelt(&mut a, "a"), "[1-]正耳");
    assert_eq!((&*spelt(&mut a, "a["), &*spelt(&mut a, "a_["), &*spelt(&mut a, "a9_")), ("耳", "耳", "貳"));
    assert_eq!(spelt(&mut a, "a'"), "[1-']，、。");
    assert_eq!(spelt(&mut a, "a']"), "。");
}

/// What the Bopomofo engine learned comes back whole or not at all: its
/// readers would believe a damaged count.
#[test]
fn learned_words_are_read_whole_or_not_at_all() {
    let learned = saved::Learned { history: (0..200).collect(), phrases: b"phrases".to_vec() };
    let file = saved::pack(&learned).unwrap();
    assert_eq!(saved::unpack(&file), Some(learned));
    assert_eq!(saved::unpack(&saved::pack(&saved::Learned::default()).unwrap()), Some(saved::Learned::default()));
    for n in 0..file.len() { assert_eq!(saved::unpack(&file[..n]), None, "cut at {n}"); }
    for at in 0..file.len() * 8 {
        let mut other = file.clone();
        other[at / 8] ^= 1 << (at % 8);
        assert_eq!(saved::unpack(&other), None, "bit {at}");
    }
    assert_eq!(saved::unpack(&[&file[..], b"x"].concat()), None, "longer");
}

use pinyin::{compose::{Composer as Pinyin, Keeper}, convert::Words, learned::Learned, words::{exp2, log2, Lexicon, Reading, BIT}};

const PINYIN: &[u8] = include_bytes!("../../apps/pinyin/words/words.txt");

/// What the engine kept last.
#[derive(Clone, Default)]
struct Kept(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
impl Keeper for Kept {
    fn keep(&mut self, what: &[u8]) { *self.0.borrow_mut() = what.to_vec(); }
}

/// Type `keys`, `\n` for Enter, `<` for Backspace, `\x1b` for Esc and `>`
/// for PgDn; what was typed by it, and the last answer.
fn pinyin_types(p: &mut Pinyin<Kept>, keys: &str) -> (String, Answer) {
    let (mut typed, mut last) = (String::new(), Answer::default());
    for c in keys.chars() {
        let vk = match c { '\n' => VK_NEWLINE, '<' => VK_BACKSPACE, '\x1b' => VK_ESC, ' ' => VK_SPACE, '>' => pinyin::compose::VK_PAGEDOWN, _ => 0 };
        last = p.key(Key { vk, ch: (vk == 0 || vk == VK_SPACE).then_some(c), ..Key::default() });
        typed += &last.commit;
        if !last.taken && vk == 0 { typed.push(c); }
    }
    (typed, last)
}

#[test]
fn pinyin_logarithms_are_right() {
    assert_eq!([0, 1, 2, 3, 1024, u32::MAX].map(log2), [0, 0, BIT, 405, 10 * BIT, 32 * BIT - 1]);
    for n in [1, 2, 3, 100, 344_000, 95_000_000, u32::MAX] {
        let again = f64::from(exp2(log2(n))) / f64::from(n);
        assert!((0.98..1.1).contains(&again), "{n}: {again}");
    }
    assert_eq!([exp2(0), exp2(u32::MAX)], [1, u32::MAX]);
}

#[test]
fn pinyin_finds_words_and_sentences() {
    let (syllables, list) = Lexicon::parse(PINYIN).unwrap();
    let none = Lexicon::default();
    let words = Words { syllables: &syllables, lexicons: [&list, &none] };
    let first = |s: &str| words.offers(s.as_bytes()).iter().take(9).map(|o| o.text()).collect::<Vec<_>>();
    for (letters, text) in [("nihao", "你好"), ("zhongguo", "中国"), ("zg", "这个"), ("zhongg", "中国"), ("zhonggu", "中国"), ("women", "我们"),
        ("xian", "先"), ("xi'an", "西安"), ("lv", "率"), ("fangan", "方案"), ("srf", "输入法"), ("xiexienindebangzhu", "谢谢您的帮助"), ("qingwenxishoujianzainali", "请问洗手间在哪里"), ("lve", "略"), ("woshizhongguoren", "我是中国人"), ("shenme", "什么")] {
        assert_eq!(first(letters)[0], text, "{letters}: {:?}", first(letters));
    }
    assert!(words.offers(b"nve").iter().any(|o| o.text() == "虐"));
    // The other way to read `xian`, and shorter words behind the longer ones.
    assert!(words.offers(b"xian").iter().any(|o| o.text() == "西安"));
    let texts: Vec<_> = words.offers(b"nihao").iter().map(|o| (o.letters(), o.text())).collect();
    assert!(texts.windows(2).all(|w| w[0].0 >= w[1].0) && texts.contains(&(2, "你".into())), "{texts:?}");
    // Letters that are nothing stand for themselves, and none is lost.
    for letters in ["i", "vvv", "uan", "'", "hmmm'", "q''i"] {
        let all = words.offers(letters.as_bytes());
        assert_eq!(all[0].letters(), letters.len(), "{letters}");
    }
    assert!(words.offers(b"").is_empty());
}

/// Letters that stand for very many readings are answered soon.
#[test]
fn pinyin_is_quick_with_short_forms() {
    let (syllables, list) = Lexicon::parse(PINYIN).unwrap();
    let words = Words { syllables: &syllables, lexicons: [&list, &list] };
    let begun = std::time::Instant::now();
    assert_eq!(words.offers(&"zhshzhchsjy".repeat(6).as_bytes()[..60])[0].letters(), 60);
    assert!(begun.elapsed() < std::time::Duration::from_secs(1), "an engine has no longer: {:?}", begun.elapsed());
}

#[test]
fn pinyin_types_and_goes_back() {
    let mut p = Pinyin::new(PINYIN, None, Kept::default()).unwrap();
    assert_eq!(pinyin_types(&mut p, "nihao ").0, "你好");
    let (typed, a) = pinyin_types(&mut p, "woaizhongguo");
    assert_eq!((&*typed, &*a.composition, a.cursor, a.selected), ("", "wo ai zhong guo", 15, 0));
    assert_eq!(a.segments, [(15, Kind::Raw)]);
    // A shorter one is taken, and the rest waits; Backspace takes that back.
    let at = a.candidates.iter().position(|c| c == "我").unwrap();
    let a = p.choose(at);
    assert_eq!((&*a.composition, &a.segments[..]), ("我ai zhong guo", &[(1, Kind::Converted), (12, Kind::Raw)][..]));
    let (_, a) = pinyin_types(&mut p, "<");
    assert_eq!(a.composition, "wo ai zhong guo");
    let (_, a) = pinyin_types(&mut p, "<<<");
    assert_eq!(a.composition, "wo ai zhong");
    assert_eq!(pinyin_types(&mut p, "\n").0, "woaizhong");
    let (typed, a) = pinyin_types(&mut p, "ni\x1b");
    assert_eq!((&*typed, a.taken, &*a.composition), ("", true, ""));
    // A page on, and a digit counts on that page.
    let (_, a) = pinyin_types(&mut p, "shi>");
    assert_eq!(a.selected, 9);
    assert_eq!(pinyin_types(&mut p, "2").0, a.candidates[10]);
    let at = |p: &mut Pinyin<Kept>, keys| pinyin_types(p, keys).1.selected;
    assert_eq!([at(&mut p, "yi"), at(&mut p, "="), at(&mut p, "="), at(&mut p, "-"), at(&mut p, "--")], [0, 9, 18, 9, 0]);
    let down = |p: &mut Pinyin<Kept>, vk| p.key(Key { vk, ..Key::default() });
    assert_eq!((down(&mut p, pinyin::compose::VK_DOWN).selected, down(&mut p, pinyin::compose::VK_UP).selected), (1, 0));
    // Past those Warpine is told of at once, and round the list.
    let first = pinyin_types(&mut p, "").1.candidates;
    let _ = first;
    let far = pinyin_types(&mut p, &"=".repeat(28)).1;
    assert_eq!((far.selected, far.candidates.is_empty()), (0, false), "the next ones");
    assert!(down(&mut p, pinyin::compose::VK_UP).selected > 200);
    assert_eq!(pinyin_types(&mut p, "\x1b").1.composition, "");
    // With nothing composed these are the program's.
    for keys in ["\n", "<", "\x1b", "A", "7"] { assert!(!pinyin_types(&mut p, keys).1.taken, "{keys:?}"); }
    // No more letters than fit, and still an answer Warpine takes.
    let long = Pinyin::new(PINYIN, None, Kept::default()).unwrap();
    let requests: Vec<Request> = (0..200u32).map(|seq| Request::Key { seq, key: proto::Key { flags: 1, vk: 0, scan: 0, ch: if seq % 7 == 0 { '\'' } else { 'a' }.into() } }).collect();
    let (said, end) = asked(&mut { long }, &framed(&requests), 4096);
    assert_eq!((said.len(), end), (200, Ok(())));
}

#[test]
fn pinyin_signs_are_chinese() {
    let mut p = Pinyin::new(PINYIN, None, Kept::default()).unwrap();
    assert_eq!(pinyin_types(&mut p, "nihao,\"shijie\"!").0, "你好，“世界”！");
    assert_eq!(pinyin_types(&mut p, "3.14").0, "3.14");
    assert_eq!(pinyin_types(&mut p, "a.").0, "啊。");
    assert_eq!(pinyin_types(&mut p, "nihao/A").0, "你好/A");
    // Behind a choice made, which stays through a shortcut; a capital is a slip.
    let (_, a) = pinyin_types(&mut p, "nihaoA0");
    assert_eq!(a.composition, "ni hao");
    let at = a.candidates.iter().position(|c| c == "你").unwrap();
    p.choose(at);
    let a = p.key(Key { ch: Some('s'), flags: 0x11, ..Key::default() });
    assert_eq!((a.taken, &*a.composition), (false, "你hao"));
    assert_eq!(pinyin_types(&mut p, "?").0, "你好？");
    pinyin_types(&mut p, "ni");
    assert_eq!(p.focus(true).composition, "");
    let wide = p.key(Key { vk: VK_SPACE, flags: 0x08, ..Key::default() });
    if wide.mode == "全拼" { assert_eq!(pinyin_types(&mut p, "A1").0, "Ａ１"); } else { panic!("Shift+Space: {wide:?}"); }
}

/// A word taken twice although another came first is first, and a phrase
/// put together is one from then on, after a restart too.
#[test]
fn pinyin_learns() {
    let kept = Kept::default();
    let mut p = Pinyin::new(PINYIN, None, kept.clone()).unwrap();
    let take = |p: &mut Pinyin<Kept>, keys: &str, text: &str| {
        let a = pinyin_types(p, keys).1;
        let at = a.candidates.iter().position(|c| c == text).unwrap_or_else(|| panic!("{text}: {:?}", a.candidates));
        (at, p.choose(at).commit)
    };
    assert_eq!(pinyin_types(&mut p, "nihao ").0, "你好");
    assert!(kept.0.borrow().is_empty(), "what comes first teaches nothing");
    let (at, _) = take(&mut p, "shijie", "视界");
    assert!(at > 0);
    assert_eq!(take(&mut p, "shijie", "视界"), (1, "视界".into()));
    assert_eq!(take(&mut p, "shijie", "视界"), (0, "视界".into()));
    // Taken letter by letter: a name.
    let _ = take(&mut p, "youhuihong", "游");
    let a = p.choose(0);
    let rest = if a.commit.is_empty() { p.choose(0).commit } else { a.commit };
    let name = rest;
    assert!(name.starts_with('游'), "{name}");
    let file = kept.0.borrow().clone();
    let mut again = Pinyin::new(PINYIN, Some(&file), Kept::default()).unwrap();
    assert_eq!(pinyin_types(&mut again, "youhuihong ").0, name);
    assert_eq!(pinyin_types(&mut again, "shijie ").0, "视界");
    // One that several shorter words came before, and one written short.
    for (keys, text) in [("daode", "道德"), ("shiyou", "石油"), ("srf", "杀人犯")] {
        for n in 0..2 { assert_ne!(take(&mut p, keys, text).0, 0, "{keys} {n}"); }
        assert_eq!(take(&mut p, keys, text), (0, text.into()), "{keys}");
    }
    // Letters that spell a word keep it before one they only shorten.
    for _ in 0..5 { assert_ne!(take(&mut p, "hen", "和你").0, 0); }
    assert_eq!(pinyin_types(&mut p, "hen ").0, "很");
    assert_eq!(pinyin_types(&mut p, "woheni ").0, "我和你");
    // Two taken in turns: the last one taken twice is first, however often,
    // and they do not take sentences apart.
    for text in ["她", "他"].repeat(100) { take(&mut p, "ta", text); }
    take(&mut p, "ta", "他");
    assert_eq!(pinyin_types(&mut p, "ta ").0, "他");
    take(&mut p, "ta", "她");
    assert_eq!(pinyin_types(&mut p, "ta ").0, "她");
    assert_eq!(pinyin_types(&mut p, "tamenzaixuexiao ").0.chars().skip(1).collect::<String>(), "们在学校");
    // A file cut short is none.
    let mut cut = Pinyin::new(PINYIN, Some(&file[..file.len() - 3]), Kept::default()).unwrap();
    assert_eq!(pinyin_types(&mut cut, "shijie ").0, "世界");
}

#[test]
fn pinyin_files_that_are_damaged_are_refused() {
    let (syllables, list) = Lexicon::parse(b"# x\na\t\xE5\x95\x8A 5\na ba\t\xE9\x98\xBF\xE7\x88\xB8 3\n").unwrap();
    assert_eq!(list.whole(), 0..2);
    for bad in ["", "a", "a\t啊", "a\t啊 x", "a\t啊啊 5", "A\t啊 5", "b\t不 5\na\t啊 5", " \t啊 5", "a a a a a a a a a\t啊啊啊啊啊啊啊啊啊 1"] {
        assert!(Lexicon::parse(bad.as_bytes()).is_err(), "{bad:?}");
    }
    assert!(Lexicon::parse(&[0xFF]).is_err());
    let reading = |s: &[&str]| Reading::new(&s.iter().map(|s| syllables.find(s).unwrap()).collect::<Vec<_>>()).unwrap();
    let mut learned = Learned::default();
    assert_eq!(Learned::unpack(&learned.pack(&syllables), &syllables), Some(Learned::default()));
    learned.taken(reading(&["ba"]), "爸", 3, 10);
    learned.phrase(reading(&["a", "ba"]), "阿爸", 5);
    let file = learned.pack(&syllables);
    assert_eq!(Learned::unpack(&file, &syllables).as_ref(), Some(&learned));
    for n in 0..file.len() { assert_eq!(Learned::unpack(&file[..n], &syllables), None, "{n}"); }
    // A word that is not as long as its reading would stop the list.
    let odd = "WPY1\nba\t爸爸\t5\nxx\t爸\t5\nba\t爸\t5\nend 3\n";
    let one = Learned::unpack(odd.as_bytes(), &syllables).unwrap();
    assert_eq!(one.lexicon().whole(), 0..1);
    // Only so many are kept.
    for i in 0..5000u32 { learned.taken(reading(&["a"]), &char::from_u32(0x4E00 + i).unwrap().to_string(), 1, 1); }
    assert_eq!(learned.pack(&syllables).iter().filter(|&&b| b == b'\n').count(), 4096 + 2);
}
