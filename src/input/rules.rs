// SPDX-License-Identifier: GPL-3.0-or-later

//! The input service's rules (ADR-0215), without processes or sockets.
//!
//! - **Keys keep their order:** an engine is asked one thing at a time, and
//!   what comes meanwhile waits behind it.
//! - **No engine takes the keyboard away:** one that is late, ends or talks
//!   nonsense is given up at once, and every key that waits goes to the
//!   program as typed.
//! - **An engine is asked about text fields only:** never about a key typed
//!   into a password or with no field focused.
//!
//! This file names only [`proto`](super::proto), for the fuzz target
//! `input_engine`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::proto::{Answer, EngineMsg, Field, Request, ServiceMsg, OLDEST, VERSION};

/// How long an engine may take to say hello: it starts a program and may
/// read a dictionary.
pub const START_LIMIT: Duration = Duration::from_secs(20);
/// How long a key may wait for its answer, from when it came: an engine that
/// is slow each time is as late as one that hangs.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(1);
/// The most requests that wait for an engine.
pub const MAX_WAITING: usize = 256;

/// What the service is to do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Desktop(ServiceMsg),
    Engine(Request),
    /// Close the engine's stream and have it ended, and another started.
    EngineLost(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    None,
    /// Not greeted back yet.
    Starting { until: Instant },
    Ready,
}

/// What the engine was asked and has not answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    seq: u32,
    until: Instant,
    what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// A key, or a candidate pointed at.
    Key,
    /// The desktop's change of the focus.
    Focus,
    /// The focus told to an engine that came after it.
    Catchup,
}

#[derive(Debug)]
pub struct Core {
    engine: Engine,
    asked: Option<Asked>,
    /// What waits, with when it has to be answered.
    waiting: VecDeque<(Instant, Request)>,
    /// The field the next key is for.
    field: Option<Field>,
    /// Whether the engine was told of a text field.
    told: bool,
    /// The number of the last request to the engine.
    seq: u32,
    /// The desktop's number of the request that is asked.
    theirs: u32,
}

impl Default for Core {
    fn default() -> Core {
        Core { engine: Engine::None, asked: None, waiting: VecDeque::new(), field: None, told: false, seq: 0, theirs: 0 }
    }
}

impl Core {
    /// A new engine's stream is open.
    pub fn engine_started(&mut self, now: Instant) -> Vec<Do> {
        let mut out = Vec::new();
        if self.engine != Engine::None { self.lose("another came", &mut out); }
        self.engine = Engine::Starting { until: now + START_LIMIT };
        out.push(Do::Engine(Request::Hello { version: VERSION }));
        out
    }

    /// The engine's stream ended, or what came on it is no message.
    pub fn engine_failed(&mut self, why: &'static str) -> Vec<Do> {
        let mut out = Vec::new();
        self.lose(why, &mut out);
        out
    }

    /// The desktop's request.
    pub fn request(&mut self, request: Request, now: Instant) -> Vec<Do> {
        let mut out = Vec::new();
        if self.waiting.len() >= MAX_WAITING { self.lose("too many keys wait for it", &mut out); }
        self.waiting.push_back((now + ANSWER_LIMIT, request));
        self.go_on(&mut out);
        out
    }

    /// The engine's message.
    pub fn answered(&mut self, message: EngineMsg, now: Instant) -> Vec<Do> {
        let mut out = Vec::new();
        match (message, self.engine, self.asked) {
            (EngineMsg::Hello { version: OLDEST..=VERSION, labels }, Engine::Starting { .. }, _) => {
                self.engine = Engine::Ready;
                out.push(Do::Desktop(ServiceMsg::Engine { ready: true, labels }));
                if self.field == Some(Field::Text) { self.tell(What::Catchup, now + ANSWER_LIMIT, &mut out); }
            }
            (EngineMsg::Hello { .. }, Engine::Starting { .. }, _) => self.lose("it speaks another version", &mut out),
            (EngineMsg::Answer { seq, answer }, Engine::Ready, Some(asked)) if asked.seq == seq => {
                self.asked = None;
                match asked.what {
                    What::Key => self.answer(answer, &mut out),
                    // Nothing is composed in a field just entered, and what
                    // was in the one before is over.
                    What::Focus => self.answer(Answer { mode: answer.mode, ..Answer::default() }, &mut out),
                    What::Catchup => {}
                }
                self.go_on(&mut out);
            }
            (_, Engine::None, _) => {}
            _ => self.lose("it answers what was not asked", &mut out),
        }
        out
    }

    /// The time is `now`.
    pub fn tick(&mut self, now: Instant) -> Vec<Do> {
        let mut out = Vec::new();
        if self.due().is_some_and(|t| t <= now) { self.lose("it does not answer", &mut out); }
        out
    }

    /// When [`Self::tick`] is wanted next.
    pub fn due(&self) -> Option<Instant> {
        match self.engine {
            Engine::Starting { until } => Some(until),
            _ => self.asked.map(|a| a.until),
        }
    }

    /// Take what waits, until the engine has to be asked.
    fn go_on(&mut self, out: &mut Vec<Do>) {
        while self.asked.is_none() && let Some((until, request)) = self.waiting.pop_front() {
            let ready = self.engine == Engine::Ready;
            match request {
                Request::Hello { .. } => {}
                Request::Focus { seq, field } => {
                    self.theirs = seq;
                    self.field = field;
                    if ready && (self.told || field == Some(Field::Text)) {
                        self.tell(What::Focus, until, out);
                    } else {
                        self.answer(Answer::default(), out);
                    }
                }
                Request::Key { .. } | Request::Choose { .. } => {
                    self.theirs = request.seq();
                    if ready && self.field == Some(Field::Text) {
                        self.seq = self.seq.wrapping_add(1);
                        self.asked = Some(Asked { seq: self.seq, until, what: What::Key });
                        out.push(Do::Engine(request.numbered(self.seq)));
                    } else {
                        self.answer(Answer::default(), out);
                    }
                }
            }
        }
    }

    /// Tell the engine where the focus is: in a text field, or in none it
    /// is to know of.
    fn tell(&mut self, what: What, until: Instant, out: &mut Vec<Do>) {
        self.told = self.field == Some(Field::Text);
        self.seq = self.seq.wrapping_add(1);
        self.asked = Some(Asked { seq: self.seq, until, what });
        out.push(Do::Engine(Request::Focus { seq: self.seq, field: self.told.then_some(Field::Text) }));
    }

    fn answer(&self, answer: Answer, out: &mut Vec<Do>) {
        out.push(Do::Desktop(ServiceMsg::Answer { seq: self.theirs, answer }));
    }

    /// Give the engine up: what it was asked and what waits is answered as
    /// if it had taken nothing.
    fn lose(&mut self, why: &'static str, out: &mut Vec<Do>) {
        if self.engine == Engine::None { return; }
        let ready = self.engine == Engine::Ready;
        (self.engine, self.told) = (Engine::None, false);
        out.push(Do::EngineLost(why));
        if ready { out.push(Do::Desktop(ServiceMsg::Engine { ready: false, labels: String::new() })); }
        if let Some(asked) = self.asked.take() && asked.what != What::Catchup { self.answer(Answer::default(), out); }
        // Without an engine nothing is asked, so all of it goes.
        while let Some((_, request)) = self.waiting.pop_front() {
            if matches!(request, Request::Hello { .. }) { continue; }
            if let Request::Focus { field, .. } = request { self.field = field; }
            self.theirs = request.seq();
            self.answer(Answer::default(), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::proto::{Composition, Key};
    use super::*;

    fn key(seq: u32) -> Request { Request::Key { seq, key: Key { ch: seq, ..Key::default() } } }
    fn focus(seq: u32, field: Option<Field>) -> Request { Request::Focus { seq, field } }
    fn passed(seq: u32) -> Do { Do::Desktop(ServiceMsg::Answer { seq, answer: Answer::default() }) }
    fn there(ready: bool) -> ServiceMsg { ServiceMsg::Engine { ready, labels: String::new() } }
    fn hello() -> EngineMsg { EngineMsg::Hello { version: VERSION, labels: String::new() } }

    /// A core whose engine is ready and in a text field; its requests are
    /// numbered from 2.
    fn typing(now: Instant) -> Core {
        let mut c = Core::default();
        assert_eq!(c.engine_started(now), [Do::Engine(Request::Hello { version: VERSION })]);
        assert_eq!(c.answered(hello(), now), [Do::Desktop(there(true))]);
        assert_eq!(c.request(focus(10, Some(Field::Text)), now), [Do::Engine(focus(1, Some(Field::Text)))]);
        assert_eq!(c.answered(EngineMsg::Answer { seq: 1, answer: Answer::default() }, now), [passed(10)]);
        c
    }

    #[test]
    fn keys_wait_behind_the_one_that_is_asked_about() {
        let now = Instant::now();
        let mut c = typing(now);
        assert!(matches!(c.request(key(11), now)[..], [Do::Engine(Request::Key { seq: 2, .. })]));
        assert_eq!(c.request(key(12), now), []);
        assert_eq!(c.request(focus(13, None), now), []);
        assert_eq!(c.request(key(14), now), []);
        let answer = Answer { taken: true, composition: Composition { text: "a".into(), ..Composition::default() }, ..Answer::default() };
        let out = c.answered(EngineMsg::Answer { seq: 2, answer: answer.clone() }, now);
        assert_eq!(out[0], Do::Desktop(ServiceMsg::Answer { seq: 11, answer: answer.clone() }));
        assert!(matches!(out[1..], [Do::Engine(Request::Key { seq: 3, .. })]));
        let out = c.answered(EngineMsg::Answer { seq: 3, answer: Answer::default() }, now);
        assert_eq!(out, [passed(12), Do::Engine(focus(4, None))]);
        // What an engine says to a change of the focus is its mode alone.
        let out = c.answered(EngineMsg::Answer { seq: 4, answer: Answer { mode: "あ".into(), commit: "x".into(), ..answer } }, now);
        assert_eq!(out, [Do::Desktop(ServiceMsg::Answer { seq: 13, answer: Answer { mode: "あ".into(), ..Answer::default() } }), passed(14)]);
        assert_eq!(c.due(), None);
    }

    #[test]
    fn an_engine_learns_of_text_fields_only() {
        let now = Instant::now();
        let mut c = typing(now);
        // It hears that the text field is left, and nothing of the password.
        assert_eq!(c.request(focus(11, Some(Field::Password)), now), [Do::Engine(focus(2, None))]);
        assert_eq!(c.answered(EngineMsg::Answer { seq: 2, answer: Answer::default() }, now), [passed(11)]);
        assert_eq!(c.request(key(12), now), [passed(12)]);
        assert_eq!(c.request(focus(13, None), now), [passed(13)]);
        assert_eq!(c.request(key(14), now), [passed(14)]);
        // One that comes while a password is typed is not told either.
        c.engine_failed("");
        c.request(focus(15, Some(Field::Password)), now);
        c.engine_started(now);
        assert_eq!(c.answered(hello(), now), [Do::Desktop(there(true))]);
        assert_eq!(c.request(key(16), now), [passed(16)]);
    }

    /// A candidate pointed at waits its turn as a key does.
    #[test]
    fn a_choice_keeps_its_place_among_the_keys() {
        let now = Instant::now();
        let mut c = typing(now);
        c.request(key(11), now);
        assert_eq!(c.request(Request::Choose { seq: 12, index: 5 }, now), []);
        let out = c.answered(EngineMsg::Answer { seq: 2, answer: Answer::default() }, now);
        assert_eq!(out, [passed(11), Do::Engine(Request::Choose { seq: 3, index: 5 })]);
        assert_eq!(c.answered(EngineMsg::Answer { seq: 3, answer: Answer::default() }, now), [passed(12)]);
        // With no text field there is nothing to choose.
        c.request(focus(13, None), now);
        c.answered(EngineMsg::Answer { seq: 4, answer: Answer::default() }, now);
        assert_eq!(c.request(Request::Choose { seq: 14, index: 0 }, now), [passed(14)]);
    }

    #[test]
    fn a_late_engine_is_given_up_and_the_keys_go_on() {
        let now = Instant::now();
        let mut c = typing(now);
        c.request(key(11), now);
        c.request(key(12), now + ANSWER_LIMIT / 2);
        c.request(focus(13, None), now);
        assert_eq!(c.due(), Some(now + ANSWER_LIMIT), "of the key asked about");
        assert_eq!(c.tick(now + ANSWER_LIMIT / 2), []);
        assert_eq!(c.tick(now + ANSWER_LIMIT), [Do::EngineLost("it does not answer"), Do::Desktop(there(false)),
                                                 passed(11), passed(12), passed(13)]);
        assert_eq!(c.request(key(14), now), [passed(14)]);
        // Its late answer is nobody's, and its stream's end is no second loss.
        assert_eq!(c.answered(EngineMsg::Answer { seq: 2, answer: Answer::default() }, now), []);
        assert_eq!(c.engine_failed("it ended"), []);
    }

    /// Never late with one key, and still no key waits longer than the limit.
    #[test]
    fn an_engine_that_is_slow_each_time_is_given_up_too() {
        let now = Instant::now();
        let mut c = typing(now);
        for n in 11..15 { c.request(key(n), now); }
        let slow = now + ANSWER_LIMIT * 9 / 10;
        assert_eq!(c.tick(slow), []);
        assert_eq!(c.answered(EngineMsg::Answer { seq: 2, answer: Answer::default() }, slow).len(), 2);
        assert_eq!(c.due(), Some(now + ANSWER_LIMIT));
        assert_eq!(c.tick(now + ANSWER_LIMIT)[2..], [passed(12), passed(13), passed(14)]);
    }

    #[test]
    fn a_new_engine_hears_of_the_field_before_a_key() {
        let now = Instant::now();
        let mut c = Core::default();
        assert_eq!(c.request(focus(1, Some(Field::Text)), now), [passed(1)]);
        c.engine_started(now);
        assert_eq!(c.request(key(2), now), [passed(2)], "until it is there the keys are the program's");
        assert_eq!(c.answered(hello(), now), [Do::Desktop(there(true)), Do::Engine(focus(1, Some(Field::Text)))]);
        assert_eq!(c.request(key(3), now), []);
        assert!(matches!(c.answered(EngineMsg::Answer { seq: 1, answer: Answer::default() }, now)[..], [Do::Engine(Request::Key { seq: 2, .. })]));
        // Lost while it is told of the field: no answer the desktop did not ask for.
        let mut c = Core::default();
        c.request(focus(1, Some(Field::Text)), now);
        c.engine_started(now);
        c.answered(hello(), now);
        assert_eq!(c.engine_failed("it ended"), [Do::EngineLost("it ended"), Do::Desktop(there(false))]);
    }

    /// It cannot label the keys, and is ready all the same.
    #[test]
    fn an_engine_of_the_version_before_is_understood() {
        let now = Instant::now();
        let mut c = Core::default();
        c.engine_started(now);
        let ready = c.answered(EngineMsg::Hello { version: OLDEST, labels: String::new() }, now);
        assert!(ready.contains(&Do::Desktop(ServiceMsg::Engine { ready: true, labels: String::new() })), "{ready:?}");
        c.engine_started(now);
        assert!(matches!(c.answered(EngineMsg::Hello { version: OLDEST - 1, labels: String::new() }, now)[..], [Do::EngineLost(_), ..]));
    }

    #[test]
    fn nonsense_ends_an_engine() {
        let now = Instant::now();
        for message in [hello(), EngineMsg::Answer { seq: 9, answer: Answer::default() }] {
            let mut c = typing(now);
            assert!(matches!(c.answered(message, now)[..], [Do::EngineLost(_), Do::Desktop(ServiceMsg::Engine { ready: false, .. })]));
        }
        for message in [EngineMsg::Hello { version: VERSION + 1, labels: String::new() }, EngineMsg::Answer { seq: 0, answer: Answer::default() }] {
            let mut c = Core::default();
            c.engine_started(now);
            assert!(matches!(c.answered(message, now)[..], [Do::EngineLost(_)]), "never ready: nothing to tell the desktop");
        }
        let mut c = Core::default();
        c.engine_started(now);
        assert_eq!(c.tick(now + START_LIMIT), [Do::EngineLost("it does not answer")]);
    }

    #[test]
    fn no_more_waits_than_there_is_room_for() {
        let now = Instant::now();
        let mut c = typing(now);
        for n in 0..=MAX_WAITING as u32 { assert!(!c.request(key(n), now).iter().any(|d| matches!(d, Do::EngineLost(_)))); }
        let out = c.request(key(1000), now);
        assert_eq!(out.iter().filter(|d| matches!(d, Do::Desktop(ServiceMsg::Answer { .. }))).count(), MAX_WAITING + 2);
        assert_eq!(out.last(), Some(&passed(1000)));
    }
}
