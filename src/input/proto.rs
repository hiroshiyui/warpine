// SPDX-License-Identifier: GPL-3.0-or-later

//! The messages of the input methods (ADR-0215), Warpine's own.
//!
//! Three links carry them:
//! - the desktop and the service: [`Request`] and [`ServiceMsg`], a packet
//!   each;
//! - the service and an engine: [`Request`] and [`EngineMsg`], over the
//!   engine's handles 0 and 1, each message behind its length
//!   ([`frame`], [`Frames`]);
//! - the service and its launcher: [`LaunchMsg`], a packet each.
//!
//! Every request has one answer, and an engine says nothing unasked. An
//! answer tells the whole state after it, not a change of it. Numbers are
//! little-endian; text is UTF-8 behind its length in bytes.
//!
//! An engine is not trusted: what it sends is decoded strictly, within the
//! bounds here, and fuzzed (`fuzz/fuzz_targets/input_engine.rs`). This file
//! names no other module of Warpine, for that target's sake.

/// The version of these messages, and the oldest engine's that is understood:
/// one that has no labels for its keys.
pub const VERSION: u32 = 4;
pub const OLDEST: u32 = 3;
/// The largest message, its length not counted.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// The longest composition, in characters (as `gui::preedit`'s).
pub const MAX_COMPOSITION: usize = 256;
/// The longest text one answer commits, in characters.
pub const MAX_COMMIT: usize = 1024;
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
/// The selection keys of an engine that names none.
pub const USUAL_KEYS: &str = "123456789";
/// The most bytes of a character in UTF-8.
const MAX_UTF8: usize = 4;
/// The most input methods the user has in use, and the longest ID and name.
pub const MAX_ENTRIES: usize = 16;
pub const MAX_ID: usize = 64;
pub const MAX_NAME: usize = 80;

/// What the field with the focus takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Field {
    Text = 1,
    /// Its keys never reach an engine.
    Password = 2,
}

/// A key, as `WM_CHAR` tells it, with its character in Unicode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Key {
    /// `KC_*`.
    pub flags: u16,
    /// `VK_*`, 0 for none.
    pub vk: u16,
    pub scan: u8,
    /// The character the key types in the keyboard's layout, 0 for none.
    pub ch: u32,
}

/// What the desktop asks the service, and the service an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The first message. An engine answers with its own.
    Hello { version: u32 },
    /// The focus is in a new field, or in none: whatever was being composed
    /// is over.
    Focus { seq: u32, field: Option<Field> },
    Key { seq: u32, key: Key },
    /// The user pointed at a candidate of the last answer. What that does
    /// is the engine's choice, as with a key.
    Choose { seq: u32, index: u16 },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// Its length in characters, never 0.
    pub chars: u16,
    pub kind: Kind,
}

/// The text being composed. Its segments, if it has any, cover it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Composition {
    pub text: String,
    /// The cursor, in characters from the start.
    pub cursor: u16,
    pub segments: Vec<Segment>,
}

/// The state after a request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    /// The key was for the input method: the program does not get it.
    pub taken: bool,
    /// Text for the program, before a key that was not taken.
    pub commit: String,
    /// An empty text is no composition.
    pub composition: Composition,
    pub candidates: Vec<String>,
    /// The chosen one's index; 0 when there are none.
    pub selected: u16,
    /// What the mode indicator shows, such as `あ`.
    pub mode: String,
    /// The keys that take the candidates of a page, in their order: they
    /// label them, and there are as many to a page. None are [`USUAL_KEYS`].
    pub keys: String,
}

/// What an engine sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineMsg {
    /// `labels`: what the keys of a keyboard on the screen are labelled with,
    /// words apart by spaces, each a key's character and its label (`1ㄅ`).
    Hello { version: u32, labels: String },
    Answer { seq: u32, answer: Answer },
}

/// What the service tells the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceMsg {
    /// Whether an engine is there, and what it calls the keys
    /// ([`EngineMsg::Hello`]). Without one every key is the program's, and
    /// what was being composed is over.
    Engine { ready: bool, labels: String },
    Answer { seq: u32, answer: Answer },
}

/// Between the service and its launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMsg {
    /// To the service, with a descriptor: the desktop's link.
    Desktop,
    /// To the service, with a descriptor: a new engine's stream.
    Engine,
    /// To the service: let the engine go, another follows.
    Drop,
    /// To the launcher: the engine ended, hangs or talks nonsense, or was
    /// let go.
    EngineLost,
}

/// An input method as the user is told of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Named {
    pub id: String,
    pub name: String,
}

impl Named {
    /// Within the bounds of a message.
    pub fn fit(self) -> Named {
        let cut = |s: String, most: usize| s.chars().filter(|c| !c.is_control()).take(most).collect();
        Named { id: cut(self.id, MAX_ID), name: cut(self.name, MAX_NAME) }
    }
}

/// The keys that go to the next input method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum NextKey {
    /// Pressed together and let go, with no other key between.
    #[default]
    CtrlShift = 0,
    CtrlShiftSpace = 1,
    None = 2,
}

impl NextKey {
    /// By its name in the user profile; one that is no name is the usual.
    pub fn named(name: &str) -> NextKey {
        match name.trim() {
            "CTRL+SHIFT+SPACE" => NextKey::CtrlShiftSpace,
            "NONE" => NextKey::None,
            _ => NextKey::default(),
        }
    }
}

/// Where the input bar is, which shows the mode (ADR-0215 addendum, round
/// sixty-one b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Bar {
    /// Over the windows, beside what is typed into.
    #[default]
    Floating = 0,
    /// In the Task Bar, or in the desktop's corner without one.
    Docked = 1,
    Hidden = 2,
}

impl Bar {
    const NAMES: [(Bar, &str); 3] = [(Bar::Floating, "FLOATING"), (Bar::Docked, "DOCKED"), (Bar::Hidden, "HIDDEN")];

    /// Its name in the user profile.
    pub fn name(self) -> &'static str { Bar::NAMES[self as usize].1 }

    /// By that name; one that is no name is the usual.
    pub fn named(name: &str) -> Bar { Bar::NAMES.iter().find(|(_, n)| *n == name.trim()).map_or(Bar::default(), |b| b.0) }
}

/// The input methods of the session, in their order, and which is used.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Methods {
    pub list: Vec<Named>,
    pub current: usize,
    /// The one used is an engine of Warpine's, not the host's.
    pub engine: bool,
    pub next: NextKey,
    pub bar: Bar,
    /// Its engine starts now, again or for the first time.
    pub starts: bool,
}

/// Between the desktop and the launcher, beside [`LaunchMsg::Desktop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceMsg {
    /// To the desktop: at first, and when any of it has changed.
    Methods(Methods),
    /// To the desktop: `Apply` or `Clear` number `call` is done, or failed.
    Done { call: u32, ok: bool },
    /// To the launcher: use the one after this.
    Next,
    /// Use this one, if it is among them.
    Use { id: String },
    /// The user put the input bar there: it is kept.
    Bar(Bar),
    /// Read the user's choice again, and use the first.
    Apply { call: u32 },
    /// Delete what engine `id` learned; one that runs is started again.
    Clear { call: u32, id: String },
}

/// Why a message is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    Short,
    Long,
    Tag,
    Value,
    Text,
}

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Bad::Short => "a message that ends early",
            Bad::Long => "a message with too much",
            Bad::Tag => "an unknown message",
            Bad::Value => "a value out of its bounds",
            Bad::Text => "a text that is none",
        })
    }
}

const HELLO: u8 = 1;
const FOCUS: u8 = 2;
const KEY: u8 = 3;
const ANSWER: u8 = 4;
const ENGINE: u8 = 5;
const LAUNCH_DESKTOP: u8 = 6;
const LAUNCH_ENGINE: u8 = 7;
const LAUNCH_ENGINE_LOST: u8 = 8;
const CHOOSE: u8 = 9;
const METHODS: u8 = 10;
const DONE: u8 = 11;
const NEXT: u8 = 12;
const USE: u8 = 13;
const APPLY: u8 = 14;
const CLEAR: u8 = 15;
const LAUNCH_DROP: u8 = 16;
const BAR: u8 = 17;

impl Request {
    /// Its number; 0 for the greeting, which has none.
    pub fn seq(&self) -> u32 {
        match *self {
            Request::Hello { .. } => 0,
            Request::Focus { seq, .. } | Request::Key { seq, .. } | Request::Choose { seq, .. } => seq,
        }
    }

    /// The same with the number `seq`.
    pub fn numbered(self, seq: u32) -> Request {
        match self {
            Request::Hello { .. } => self,
            Request::Focus { field, .. } => Request::Focus { seq, field },
            Request::Key { key, .. } => Request::Key { seq, key },
            Request::Choose { index, .. } => Request::Choose { seq, index },
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        match self {
            Request::Hello { version } => hello(*version),
            Request::Focus { seq, field } => {
                let mut m = vec![FOCUS];
                m.extend(seq.to_le_bytes());
                m.push(field.map_or(0, |f| f as u8));
                m
            }
            Request::Key { seq, key } => {
                let mut m = vec![KEY];
                m.extend(seq.to_le_bytes());
                m.extend(key.flags.to_le_bytes());
                m.extend(key.vk.to_le_bytes());
                m.push(key.scan);
                m.extend(key.ch.to_le_bytes());
                m
            }
            Request::Choose { seq, index } => {
                let mut m = vec![CHOOSE];
                m.extend(seq.to_le_bytes());
                m.extend(index.to_le_bytes());
                m
            }
        }
    }

    pub fn decode(packet: &[u8]) -> Result<Request, Bad> {
        let mut r = Reader(packet);
        let m = match r.u8()? {
            HELLO => Request::Hello { version: r.u32()? },
            FOCUS => Request::Focus { seq: r.u32()?, field: match r.u8()? {
                0 => None,
                1 => Some(Field::Text),
                2 => Some(Field::Password),
                _ => return Err(Bad::Value),
            } },
            KEY => Request::Key { seq: r.u32()?, key: Key { flags: r.u16()?, vk: r.u16()?, scan: r.u8()?, ch: r.u32()? } },
            CHOOSE => Request::Choose { seq: r.u32()?, index: r.u16()? },
            _ => return Err(Bad::Tag),
        };
        r.end(m)
    }
}

impl EngineMsg {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            EngineMsg::Hello { version, labels } => {
                let mut m = hello(*version);
                if *version > OLDEST { text(&mut m, labels); }
                m
            }
            EngineMsg::Answer { seq, answer } => answered(*seq, answer),
        }
    }

    pub fn decode(message: &[u8]) -> Result<EngineMsg, Bad> {
        let mut r = Reader(message);
        let m = match r.u8()? {
            HELLO => {
                let version = r.u32()?;
                // (Of a later version, nothing else is known.)
                let labels = if version == VERSION { r.text(MAX_LABELS)? } else { String::new() };
                if version > VERSION { return Ok(EngineMsg::Hello { version, labels }); }
                EngineMsg::Hello { version, labels }
            }
            ANSWER => EngineMsg::Answer { seq: r.u32()?, answer: r.answer()? },
            _ => return Err(Bad::Tag),
        };
        r.end(m)
    }
}

impl ServiceMsg {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            ServiceMsg::Engine { ready, labels } => { let mut m = vec![ENGINE, u8::from(*ready)]; text(&mut m, labels); m }
            ServiceMsg::Answer { seq, answer } => answered(*seq, answer),
        }
    }

    pub fn decode(packet: &[u8]) -> Result<ServiceMsg, Bad> {
        let mut r = Reader(packet);
        let m = match r.u8()? {
            ENGINE => ServiceMsg::Engine { ready: r.bool()?, labels: r.text(MAX_LABELS)? },
            ANSWER => ServiceMsg::Answer { seq: r.u32()?, answer: r.answer()? },
            _ => return Err(Bad::Tag),
        };
        r.end(m)
    }
}

impl LaunchMsg {
    pub fn encode(self) -> [u8; 1] {
        [match self {
            LaunchMsg::Desktop => LAUNCH_DESKTOP,
            LaunchMsg::Engine => LAUNCH_ENGINE,
            LaunchMsg::Drop => LAUNCH_DROP,
            LaunchMsg::EngineLost => LAUNCH_ENGINE_LOST,
        }]
    }

    pub fn decode(packet: &[u8]) -> Result<LaunchMsg, Bad> {
        match packet {
            [LAUNCH_DESKTOP] => Ok(LaunchMsg::Desktop),
            [LAUNCH_ENGINE] => Ok(LaunchMsg::Engine),
            [LAUNCH_DROP] => Ok(LaunchMsg::Drop),
            [LAUNCH_ENGINE_LOST] => Ok(LaunchMsg::EngineLost),
            _ => Err(Bad::Tag),
        }
    }
}

impl ChoiceMsg {
    pub fn encode(&self) -> Vec<u8> {
        let numbered = |tag: u8, call: u32| { let mut m = vec![tag]; m.extend(call.to_le_bytes()); m };
        match self {
            ChoiceMsg::Methods(all) => {
                let mut m = vec![METHODS, all.current as u8, u8::from(all.engine), all.next as u8, all.bar as u8, u8::from(all.starts)];
                count(&mut m, all.list.len());
                for n in &all.list { text(&mut m, &n.id); text(&mut m, &n.name); }
                m
            }
            ChoiceMsg::Done { call, ok } => { let mut m = numbered(DONE, *call); m.push(u8::from(*ok)); m }
            ChoiceMsg::Next => vec![NEXT],
            ChoiceMsg::Use { id } => { let mut m = vec![USE]; text(&mut m, id); m }
            ChoiceMsg::Bar(bar) => vec![BAR, *bar as u8],
            ChoiceMsg::Apply { call } => numbered(APPLY, *call),
            ChoiceMsg::Clear { call, id } => { let mut m = numbered(CLEAR, *call); text(&mut m, id); m }
        }
    }

    pub fn decode(packet: &[u8]) -> Result<ChoiceMsg, Bad> {
        let mut r = Reader(packet);
        let m = match r.u8()? {
            METHODS => {
                let (current, engine) = (usize::from(r.u8()?), r.bool()?);
                let next = match r.u8()? {
                    0 => NextKey::CtrlShift,
                    1 => NextKey::CtrlShiftSpace,
                    2 => NextKey::None,
                    _ => return Err(Bad::Value),
                };
                let (bar, starts) = (r.bar()?, r.bool()?);
                let n = r.count(MAX_ENTRIES)?;
                if current >= n { return Err(Bad::Value); }
                let list = (0..n).map(|_| Ok(Named { id: r.text(MAX_ID)?, name: r.text(MAX_NAME)? })).collect::<Result<_, Bad>>()?;
                ChoiceMsg::Methods(Methods { list, current, engine, next, bar, starts })
            }
            DONE => ChoiceMsg::Done { call: r.u32()?, ok: r.bool()? },
            NEXT => ChoiceMsg::Next,
            USE => ChoiceMsg::Use { id: r.text(MAX_ID)? },
            BAR => ChoiceMsg::Bar(r.bar()?),
            APPLY => ChoiceMsg::Apply { call: r.u32()? },
            CLEAR => ChoiceMsg::Clear { call: r.u32()?, id: r.text(MAX_ID)? },
            _ => return Err(Bad::Tag),
        };
        r.end(m)
    }
}

fn hello(version: u32) -> Vec<u8> {
    let mut m = vec![HELLO];
    m.extend(version.to_le_bytes());
    m
}

fn answered(seq: u32, a: &Answer) -> Vec<u8> {
    let mut m = vec![ANSWER];
    m.extend(seq.to_le_bytes());
    m.push(u8::from(a.taken));
    text(&mut m, &a.commit);
    text(&mut m, &a.composition.text);
    m.extend(a.composition.cursor.to_le_bytes());
    count(&mut m, a.composition.segments.len());
    for s in &a.composition.segments {
        m.extend(s.chars.to_le_bytes());
        m.push(s.kind as u8);
    }
    count(&mut m, a.candidates.len());
    for c in &a.candidates { text(&mut m, c); }
    m.extend(a.selected.to_le_bytes());
    text(&mut m, &a.mode);
    text(&mut m, &a.keys);
    m
}

/// A length. One past the field's range is past every bound here too, so
/// the reader refuses it.
fn count(m: &mut Vec<u8>, n: usize) { m.extend(u16::try_from(n).unwrap_or(u16::MAX).to_le_bytes()); }

fn text(m: &mut Vec<u8>, s: &str) {
    count(m, s.len());
    m.extend(s.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Bad> {
        let (taken, rest) = self.0.split_at_checked(n).ok_or(Bad::Short)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Bad> { self.take(N)?.try_into().map_err(|_| Bad::Short) }
    fn u8(&mut self) -> Result<u8, Bad> { Ok(self.array::<1>()?[0]) }
    fn u16(&mut self) -> Result<u16, Bad> { Ok(u16::from_le_bytes(self.array()?)) }
    fn u32(&mut self) -> Result<u32, Bad> { Ok(u32::from_le_bytes(self.array()?)) }

    fn bar(&mut self) -> Result<Bar, Bad> {
        match self.u8()? {
            0 => Ok(Bar::Floating),
            1 => Ok(Bar::Docked),
            2 => Ok(Bar::Hidden),
            _ => Err(Bad::Value),
        }
    }

    fn bool(&mut self) -> Result<bool, Bad> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Bad::Value),
        }
    }

    fn count(&mut self, most: usize) -> Result<usize, Bad> {
        let n = usize::from(self.u16()?);
        if n > most { Err(Bad::Long) } else { Ok(n) }
    }

    /// A text of at most `most` characters, none of them a control one: an
    /// engine types text, not keys.
    fn text(&mut self, most: usize) -> Result<String, Bad> {
        let n = self.count(most * MAX_UTF8)?;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| Bad::Text)?;
        if s.chars().any(char::is_control) { return Err(Bad::Text); }
        if s.chars().count() > most { return Err(Bad::Long); }
        Ok(s.to_string())
    }

    fn answer(&mut self) -> Result<Answer, Bad> {
        let (taken, commit, text, cursor) = (self.bool()?, self.text(MAX_COMMIT)?, self.text(MAX_COMPOSITION)?, self.u16()?);
        let chars = text.chars().count();
        let mut segments = Vec::new();
        for _ in 0..self.count(MAX_SEGMENTS)? {
            let chars = self.u16()?;
            let kind = match self.u8()? {
                0 => Kind::Raw,
                1 => Kind::Converted,
                2 => Kind::Selected,
                _ => return Err(Bad::Value),
            };
            if chars == 0 { return Err(Bad::Value); }
            segments.push(Segment { chars, kind });
        }
        let covered: usize = segments.iter().map(|s| usize::from(s.chars)).sum();
        if usize::from(cursor) > chars || (!segments.is_empty() && covered != chars) { return Err(Bad::Value); }
        let n = self.count(MAX_CANDIDATES)?;
        let candidates = (0..n).map(|_| self.text(MAX_CANDIDATE)).collect::<Result<Vec<_>, _>>()?;
        let selected = self.u16()?;
        if usize::from(selected) >= n.max(1) { return Err(Bad::Value); }
        let (mode, keys) = (self.text(MAX_MODE)?, self.text(MAX_KEYS)?);
        Ok(Answer { taken, commit, composition: Composition { text, cursor, segments }, candidates, selected, mode, keys })
    }

    fn end<T>(self, message: T) -> Result<T, Bad> { if self.0.is_empty() { Ok(message) } else { Err(Bad::Long) } }
}

/// `message` behind its length, for an engine's stream.
pub fn frame(message: &[u8]) -> Vec<u8> {
    let mut f = u32::try_from(message.len()).unwrap_or(u32::MAX).to_le_bytes().to_vec();
    f.extend(message);
    f
}

/// The messages of a stream, taken out of the bytes as they come.
#[derive(Debug, Default)]
pub struct Frames(Vec<u8>);

impl Frames {
    pub fn push(&mut self, bytes: &[u8]) { self.0.extend(bytes); }

    /// The next whole message; `None` until more bytes come. A length past
    /// [`MAX_MESSAGE`] is refused before its bytes are waited for.
    pub fn take(&mut self) -> Result<Option<Vec<u8>>, Bad> {
        let Some((length, rest)) = self.0.split_first_chunk::<4>() else { return Ok(None) };
        let n = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| Bad::Long)?;
        if n > MAX_MESSAGE { return Err(Bad::Long); }
        let Some(message) = rest.get(..n).map(<[u8]>::to_vec) else { return Ok(None) };
        self.0.drain(..length.len() + n);
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Answer {
        Answer {
            taken: true,
            commit: "です".into(),
            composition: Composition { text: "日本kyou".into(), cursor: 6, segments: vec![
                Segment { chars: 2, kind: Kind::Selected }, Segment { chars: 4, kind: Kind::Raw }] },
            candidates: vec!["日本".into(), "二本".into()],
            selected: 1,
            mode: "あ".into(),
            keys: "1234567890".into(),
        }
    }

    #[test]
    fn the_choice_comes_back_as_it_was() {
        let named = |id: &str| Named { id: id.into(), name: "注音".into() };
        for bar in [Bar::Floating, Bar::Docked, Bar::Hidden] {
            let methods = Methods { list: vec![named("host"), named("org.example.a")], current: 1, engine: true, next: NextKey::None, bar, starts: bar == Bar::Docked };
            for m in [ChoiceMsg::Bar(bar), ChoiceMsg::Methods(methods)] {
                let packet = m.encode();
                assert_eq!(ChoiceMsg::decode(&packet).as_ref(), Ok(&m));
                for n in 0..packet.len() { assert!(ChoiceMsg::decode(&packet[..n]).is_err(), "{n}"); }
            }
        }
        assert!(ChoiceMsg::decode(&[BAR, 3]).is_err());
    }

    #[test]
    fn messages_come_back_as_they_were() {
        let key = Key { flags: 0x47, vk: 0x10, scan: 0x39, ch: 0x20 };
        for m in [Request::Hello { version: 7 }, Request::Focus { seq: 1, field: None }, Request::Focus { seq: 2, field: Some(Field::Text) },
                  Request::Focus { seq: 3, field: Some(Field::Password) }, Request::Key { seq: u32::MAX, key }, Request::Choose { seq: 4, index: 300 }] {
            assert_eq!(Request::decode(&m.encode()), Ok(m));
        }
        for answer in [Answer::default(), full()] {
            let m = EngineMsg::Answer { seq: 5, answer: answer.clone() };
            assert_eq!(EngineMsg::decode(&m.encode()), Ok(m));
            let m = ServiceMsg::Answer { seq: 5, answer };
            assert_eq!(ServiceMsg::decode(&m.encode()), Ok(m));
        }
        for (version, labels) in [(OLDEST, ""), (VERSION, ""), (VERSION, "1ㄅ a1-")] {
            let m = EngineMsg::Hello { version, labels: labels.into() };
            assert_eq!(EngineMsg::decode(&m.encode()), Ok(m));
        }
        assert_eq!(EngineMsg::decode(&hello(VERSION)), Err(Bad::Short), "without its labels");
        assert_eq!(EngineMsg::decode(&EngineMsg::Hello { version: VERSION, labels: "a".repeat(MAX_LABELS + 1) }.encode()), Err(Bad::Long));
        assert_eq!(EngineMsg::decode(&[&hello(VERSION + 1)[..], &[9; 9]].concat()), Ok(EngineMsg::Hello { version: VERSION + 1, labels: String::new() }));
        let m = ServiceMsg::Engine { ready: true, labels: "1ㄅ".into() };
        assert_eq!(ServiceMsg::decode(&m.encode()), Ok(m));
        for m in [LaunchMsg::Desktop, LaunchMsg::Engine, LaunchMsg::EngineLost] { assert_eq!(LaunchMsg::decode(&m.encode()), Ok(m)); }
    }

    #[test]
    fn a_message_cut_or_with_more_is_refused() {
        let whole = EngineMsg::Answer { seq: 5, answer: full() }.encode();
        for n in 0..whole.len() { assert!(EngineMsg::decode(&whole[..n]).is_err(), "{n} bytes"); }
        assert_eq!(EngineMsg::decode(&[whole.clone(), vec![0]].concat()), Err(Bad::Long));
        assert_eq!(EngineMsg::decode(&[ENGINE, 1]), Err(Bad::Tag), "the service's own message");
        assert_eq!(Request::decode(&whole), Err(Bad::Tag));
        assert_eq!(LaunchMsg::decode(&[]), Err(Bad::Tag));
    }

    /// What an engine must not say, one thing wrong at a time.
    #[test]
    fn an_answer_past_its_bounds_is_refused() {
        let refused = |why: Bad, change: &dyn Fn(&mut Answer)| {
            let mut answer = full();
            change(&mut answer);
            assert_eq!(EngineMsg::decode(&EngineMsg::Answer { seq: 1, answer: answer.clone() }.encode()), Err(why), "{answer:?}");
        };
        refused(Bad::Text, &|a| a.commit = "a\nb".into());
        refused(Bad::Text, &|a| a.mode = "\u{85}".into());
        refused(Bad::Long, &|a| a.commit = "a".repeat(MAX_COMMIT + 1));
        refused(Bad::Long, &|a| a.commit = "a".repeat(100_000));
        refused(Bad::Long, &|a| a.composition.text = "日".repeat(MAX_COMPOSITION + 1));
        refused(Bad::Value, &|a| a.composition.cursor = 7);
        refused(Bad::Value, &|a| a.composition.segments[0].chars = 3);
        refused(Bad::Value, &|a| a.composition.segments.push(Segment { chars: 0, kind: Kind::Raw }));
        refused(Bad::Long, &|a| a.composition.segments = vec![Segment { chars: 1, kind: Kind::Raw }; MAX_SEGMENTS + 1]);
        refused(Bad::Long, &|a| a.candidates = vec![String::new(); MAX_CANDIDATES + 1]);
        refused(Bad::Long, &|a| a.candidates[0] = "a".repeat(MAX_CANDIDATE + 1));
        refused(Bad::Value, &|a| a.selected = 2);
        refused(Bad::Value, &|a| a.candidates.clear());
        refused(Bad::Long, &|a| a.mode = "a".repeat(MAX_MODE + 1));
        refused(Bad::Long, &|a| a.keys = "a".repeat(MAX_KEYS + 1));
        refused(Bad::Text, &|a| a.keys = "\t".into());
    }

    /// The largest answer the bounds allow fits a message and a packet.
    #[test]
    fn the_largest_answer_fits() {
        let wide = |n: usize| "𠀀".repeat(n);
        let answer = Answer {
            commit: wide(MAX_COMMIT),
            composition: Composition { text: wide(MAX_COMPOSITION), cursor: 256, segments: vec![Segment { chars: 4, kind: Kind::Raw }; MAX_SEGMENTS] },
            candidates: vec![wide(MAX_CANDIDATE); MAX_CANDIDATES], mode: wide(MAX_MODE), keys: wide(MAX_KEYS), ..Answer::default()
        };
        let m = EngineMsg::Answer { seq: 1, answer };
        assert!(m.encode().len() <= MAX_MESSAGE && MAX_MESSAGE <= crate::desktop::proto::MAX_MESSAGE);
        assert_eq!(EngineMsg::decode(&m.encode()), Ok(m));
    }

    #[test]
    fn a_stream_is_cut_into_its_messages() {
        let stream = [frame(b"one"), frame(b""), frame(b"three")].concat();
        let mut whole = Frames::default();
        whole.push(&stream);
        let mut slow = Frames::default();
        let mut got = Vec::new();
        for b in &stream {
            slow.push(&[*b]);
            while let Some(m) = slow.take().unwrap() { got.push(m); }
        }
        for want in [&b"one"[..], b"", b"three"] {
            assert_eq!(whole.take(), Ok(Some(want.to_vec())));
            assert_eq!(got.remove(0), want);
        }
        assert_eq!(whole.take(), Ok(None));
        whole.push(&(MAX_MESSAGE as u32 + 1).to_le_bytes());
        assert_eq!(whole.take(), Err(Bad::Long));
    }
}
