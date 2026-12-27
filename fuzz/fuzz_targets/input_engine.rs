// SPDX-License-Identifier: GPL-3.0-or-later
//! An input method engine that says whatever it likes (ADR-0215): its bytes
//! are cut into messages and decoded without a panic and within the bounds,
//! and the service's rules hold whatever comes in whatever order: every
//! request of the desktop is answered once and in order, and no key is told
//! to an engine but one typed into a text field.
#![no_main]

use libfuzzer_sys::fuzz_target;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../src/input/proto.rs"]
mod proto;
#[allow(dead_code)]
#[path = "../../src/input/rules.rs"]
mod rules;

use proto::{Answer, ChoiceMsg, EngineMsg, Field, Frames, Key, Request, ServiceMsg};
use rules::{Core, Do};

fuzz_target!(|data: &[u8]| {
    // What the launcher and the desktop say of the input methods.
    if let Ok(m) = ChoiceMsg::decode(data) { assert_eq!(ChoiceMsg::decode(&m.encode()), Ok(m)); }
    let start = Instant::now();
    let mut now = start;
    let mut core = Core::default();
    let mut frames = Frames::default();
    // The desktop's requests not answered yet, a key's with its field.
    let (mut open, mut field, mut seq, mut last) = (std::collections::VecDeque::new(), None, 0u32, 0u32);
    let mut data = data;
    while let Some((&op, rest)) = data.split_first() {
        data = rest;
        let todo = match op % 10 {
            0 => {
                seq += 1;
                field = [None, Some(Field::Text), Some(Field::Password)][usize::from(op / 10) % 3];
                open.push_back((seq, now, None));
                core.request(Request::Focus { seq, field }, now)
            }
            1 | 2 => {
                seq += 1;
                open.push_back((seq, now, Some(field)));
                // Its number, so that the engine's request can be told.
                core.request(Request::Key { seq, key: Key { ch: seq, ..Key::default() } }, now)
            }
            3 => {
                frames = Frames::default();
                core.engine_started(now)
            }
            9 => {
                seq += 1;
                open.push_back((seq, now, Some(field)));
                core.request(Request::Choose { seq, index: seq as u16 }, now)
            }
            4 => core.engine_failed("it ended"),
            5 => {
                now += Duration::from_millis(u64::from(op) * 10);
                core.tick(now)
            }
            6 => core.answered(EngineMsg::Answer { seq: last, answer: Answer { taken: true, ..Answer::default() } }, now),
            7 => core.answered(EngineMsg::Hello { version: proto::VERSION, labels: "1x".into() }, now),
            _ => {
                let n = data.len().min(usize::from(op));
                let (bytes, rest) = data.split_at(n);
                data = rest;
                frames.push(bytes);
                let mut todo = Vec::new();
                loop {
                    match frames.take().and_then(|f| f.map(|f| EngineMsg::decode(&f)).transpose()) {
                        Ok(Some(message)) => {
                            if let EngineMsg::Answer { answer, .. } = &message {
                                assert!(answer.composition.text.chars().count() <= proto::MAX_COMPOSITION);
                                assert!(answer.candidates.is_empty() || usize::from(answer.selected) < answer.candidates.len());
                            }
                            // What it says comes back the same.
                            assert_eq!(EngineMsg::decode(&message.encode()).as_ref(), Ok(&message));
                            todo.extend(core.answered(message, now));
                        }
                        Ok(None) => break,
                        Err(_) => {
                            frames = Frames::default();
                            todo.extend(core.engine_failed("nonsense"));
                            break;
                        }
                    }
                }
                todo
            }
        };
        for what in todo {
            match what {
                Do::Desktop(ServiceMsg::Answer { seq, .. }) => assert_eq!(open.pop_front().map(|(n, ..)| n), Some(seq)),
                Do::Engine(Request::Key { seq, key }) => {
                    last = seq;
                    // The first that is not answered, typed into a text field.
                    assert!(matches!(open.front(), Some(&(n, _, Some(Some(Field::Text)))) if n == key.ch));
                }
                Do::Engine(Request::Choose { seq, index }) => {
                    last = seq;
                    assert!(matches!(open.front(), Some(&(n, _, Some(Some(Field::Text)))) if n as u16 == index));
                }
                Do::Engine(Request::Focus { seq, field }) => {
                    last = seq;
                    assert_ne!(field, Some(Field::Password));
                }
                _ => {}
            }
        }
        // What waits is answered or given up within the limit of when it came.
        if let Some(&(_, came, _)) = open.front() {
            assert!(core.due().is_some_and(|due| due > now && due <= came + rules::ANSWER_LIMIT));
        }
    }
});
