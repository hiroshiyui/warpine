// SPDX-License-Identifier: GPL-3.0-or-later

//! `warpine --try-engine ENGINE.DLL` (ADR-0215): an engine tried from a
//! script on standard input, through the launcher and the service as the
//! desktop would, for those who write one and for the tests. A line is one
//! step, and what came of it is printed:
//!
//! - `engine`: wait until an engine is ready;
//! - `focus text`, `focus password`, `focus none`;
//! - `key NAME`: a key pressed, a character or a name of [`NAMED`], behind
//!   `shift+`, `ctrl+` or `alt+`, or `pad+` for one of the numeric keypad;
//! - `text CHARACTERS`: a key for each;
//! - `# …`: nothing.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use super::client::{Launched, Link};
use super::proto::{Answer, Field, Key, Kind, Request, ServiceMsg};
use crate::loader::constants::*;

/// `warpine --try-engine ENGINE.DLL`.
pub const TRY_SWITCH: &str = "--try-engine";
/// How long a step waits.
const STEP_LIMIT: Duration = Duration::from_secs(60);

/// The keys with a name, their virtual key, and the character they type.
const NAMED: &[(&str, u32, char)] = &[
    ("enter", VK_NEWLINE, '\r'), ("space", VK_SPACE, ' '), ("backspace", VK_BACKSPACE, '\x08'), ("tab", VK_TAB, '\t'), ("esc", VK_ESC, '\x1b'),
    ("up", VK_UP, '\0'), ("down", VK_DOWN, '\0'), ("left", VK_LEFT, '\0'), ("right", VK_RIGHT, '\0'), ("home", VK_HOME, '\0'),
    ("end", VK_END, '\0'), ("pageup", VK_PAGEUP, '\0'), ("pagedown", VK_PAGEDOWN, '\0'), ("delete", VK_DELETE, '\0'),
    ("f1", VK_F1, '\0'), ("f2", VK_F2, '\0'), ("f3", VK_F3, '\0'), ("f4", VK_F4, '\0'), ("f5", VK_F5, '\0'), ("f6", VK_F6, '\0'),
    ("f7", VK_F7, '\0'), ("f8", VK_F8, '\0'), ("f9", VK_F9, '\0'), ("f10", VK_F10, '\0'), ("f11", VK_F11, '\0'), ("f12", VK_F12, '\0'),
];

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    Engine,
    Focus(Option<Field>),
    Key(Key),
    Choose(u16),
    Text(String),
}

fn step(line: &str) -> Option<Step> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') { return Some(Step::Nothing); }
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    Some(match (word, rest) {
        ("engine", "") => Step::Engine,
        ("focus", "text") => Step::Focus(Some(Field::Text)),
        ("focus", "password") => Step::Focus(Some(Field::Password)),
        ("focus", "none") => Step::Focus(None),
        ("key", name) => Step::Key(key(name)?),
        ("choose", n) => Step::Choose(n.parse().ok()?),
        ("text", text) if !text.is_empty() => Step::Text(text.into()),
        _ => return None,
    })
}

/// The characters of the numeric keypad from scan code 47h on.
const KEYPAD: &str = "789-456+1230.";
const KEYPAD_SCAN: u8 = 0x47;

fn key(name: &str) -> Option<Key> {
    if let Some(c) = name.strip_prefix("pad+") {
        return Some(Key { scan: KEYPAD_SCAN + KEYPAD.find(c).filter(|_| c.len() == 1)? as u8, ..key(c)? });
    }
    let (mut name, mut flags) = (name, 0);
    loop {
        let (rest, held) = if let Some(rest) = name.strip_prefix("shift+") { (rest, KC_SHIFT) }
            else if let Some(rest) = name.strip_prefix("ctrl+") { (rest, KC_CTRL) }
            else if let Some(rest) = name.strip_prefix("alt+") { (rest, KC_ALT) }
            else { break };
        (name, flags) = (rest, flags | held);
    }
    let (vk, ch) = match NAMED.iter().find(|(n, ..)| *n == name) {
        Some(&(_, vk, ch)) => (vk, ch),
        None => {
            let mut chars = name.chars();
            (0, chars.next().filter(|_| chars.next().is_none())?)
        }
    };
    if vk != 0 { flags |= KC_VIRTUALKEY; }
    if ch != '\0' { flags |= KC_CHAR; }
    Some(Key { flags: flags as u16, vk: vk as u16, scan: 0, ch: ch.into() })
}

/// An answer in words.
fn words(a: &Answer) -> String {
    let mut s = String::from(if a.taken { "taken" } else { "passed on" });
    if !a.commit.is_empty() { s += &format!(", commits {}", a.commit); }
    let c = &a.composition;
    if !c.text.is_empty() {
        let mut chars = c.text.chars();
        let parts: Vec<String> = c.segments.iter().map(|g| {
            let part: String = chars.by_ref().take(g.chars.into()).collect();
            match g.kind { Kind::Raw => part, Kind::Converted => format!("({part})"), Kind::Selected => format!("[{part}]") }
        }).collect();
        s += &format!(", composes {} with the cursor at {}", if parts.is_empty() { c.text.clone() } else { parts.concat() }, c.cursor);
    }
    if !a.candidates.is_empty() {
        s += &format!(", offers {} and chose {}", a.candidates.join(" "), a.candidates[usize::from(a.selected)]);
    }
    if !a.mode.is_empty() { s += &format!(", mode {}", a.mode); }
    if !a.keys.is_empty() && !a.candidates.is_empty() { s += &format!(", keys {}", a.keys); }
    s
}

/// What happens to the links, from their reader.
enum Heard {
    Link(std::sync::Arc<Link>),
    Said(ServiceMsg),
    ServiceGone,
}

struct Bench<W: Write> {
    heard: Receiver<Heard>,
    link: Option<std::sync::Arc<Link>>,
    ready: bool,
    seq: u32,
    /// How long each key's answer took.
    took: Vec<Duration>,
    out: W,
}

impl<W: Write> Bench<W> {
    /// Take what comes until `done` says it is enough.
    fn wait(&mut self, mut done: impl FnMut(&Self, Option<&ServiceMsg>) -> bool) -> Result<(), String> {
        let until = Instant::now() + STEP_LIMIT;
        loop {
            // What came already counts first.
            let heard = match self.heard.try_recv() {
                Ok(heard) => heard,
                Err(_) if done(self, None) => return Ok(()),
                Err(_) => self.heard.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|e| match e {
                    std::sync::mpsc::RecvTimeoutError::Timeout => "nothing came".to_string(),
                    _ => "the launcher ended".into(),
                })?,
            };
            match heard {
                Heard::Link(link) => self.link = Some(link),
                Heard::ServiceGone => {
                    self.link = None;
                    self.lost("the service ended")?;
                }
                Heard::Said(ServiceMsg::Engine { ready: false, .. }) => self.lost("the engine is gone")?,
                Heard::Said(ServiceMsg::Engine { ready: true, .. }) => self.ready = true,
                Heard::Said(answer) => if done(self, Some(&answer)) { return Ok(()) },
            }
        }
    }

    fn lost(&mut self, what: &str) -> Result<(), String> {
        self.ready = false;
        self.say(what)
    }

    fn say(&mut self, line: &str) -> Result<(), String> { writeln!(self.out, "{line}").map_err(|e| e.to_string()) }

    /// Ask, and print the answer behind `what`.
    fn ask(&mut self, what: &str, request: impl Fn(u32) -> Request) -> Result<(), String> {
        self.wait(|b, _| b.link.is_some())?;
        self.seq += 1;
        let (seq, asked) = (self.seq, Instant::now());
        let link = self.link.clone().ok_or("no service")?;
        // One that just ended is told by its reader.
        let _ = link.send(request(seq));
        let mut answer = None;
        self.wait(|b, said| {
            if let Some(ServiceMsg::Answer { seq: n, answer: a }) = said && *n == seq { answer = Some(a.clone()); }
            answer.is_some() || b.link.is_none()
        })?;
        match answer {
            Some(a) => {
                if matches!(request(seq), Request::Key { .. }) { self.took.push(asked.elapsed()); }
                self.say(&format!("{what}: {}", words(&a)))
            }
            None => self.say(&format!("{what}: no answer")),
        }
    }

    fn run(&mut self, steps: impl BufRead) -> Result<(), String> {
        for line in steps.lines() {
            let line = line.map_err(|e| e.to_string())?;
            match step(&line).ok_or_else(|| format!("no step: {line}"))? {
                Step::Nothing => {}
                Step::Engine => {
                    self.wait(|b, _| b.ready)?;
                    self.say("an engine is ready")?;
                }
                Step::Focus(field) => self.ask(line.trim(), |seq| Request::Focus { seq, field })?,
                Step::Key(key) => self.ask(line.trim(), |seq| Request::Key { seq, key })?,
                Step::Choose(index) => self.ask(line.trim(), |seq| Request::Choose { seq, index })?,
                Step::Text(text) => for c in text.chars() {
                    let key = Key { flags: KC_CHAR as u16, ch: c.into(), ..Key::default() };
                    self.ask(&format!("key {c}"), |seq| Request::Key { seq, key })?;
                },
            }
        }
        self.took.sort();
        if let (Some(middle), Some(last)) = (self.took.get(self.took.len() / 2), self.took.last()) {
            let line = format!("{} keys, answered in {} µs, the slowest in {} µs", self.took.len(), middle.as_micros(), last.as_micros());
            self.say(&line)?;
        }
        Ok(())
    }
}

/// Try the engine `engine` (a file, or `engine::file_of`); the process's exit code.
pub fn run(services: &Path, engine: &Path) -> i32 {
    // Here a file may be named without its folder, as on any command line.
    let named = if engine.is_file() { std::path::absolute(engine).unwrap_or_else(|_| engine.to_path_buf()) } else { engine.to_path_buf() };
    let engine = match super::engine::file_of(named.as_os_str()) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let launched = match Launched::start(services, Some(&engine), true) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("the input service did not start: {e}");
            return 1;
        }
    };
    let (tx, heard) = channel();
    let launched = std::sync::Arc::new(launched);
    let links = launched.clone();
    // Ends with the process, or with the launcher.
    let reader = std::thread::Builder::new().name("input-links".into()).spawn(move || {
        while let Ok(link) = links.link() {
            let link = std::sync::Arc::new(link);
            if tx.send(Heard::Link(link.clone())).is_err() { return; }
            while let Ok(said) = link.receive() { if tx.send(Heard::Said(said)).is_err() { return; } }
            if tx.send(Heard::ServiceGone).is_err() { return; }
        }
    });
    if let Err(e) = reader {
        eprintln!("{e}");
        return 1;
    }
    let mut bench = Bench { heard, link: None, ready: false, seq: 0, took: Vec::new(), out: std::io::stdout() };
    match bench.run(std::io::stdin().lock()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::proto::{Composition, Segment};
    use super::*;

    #[test]
    fn steps_are_read() {
        assert_eq!(step(" # a remark"), Some(Step::Nothing));
        assert_eq!(step("focus password"), Some(Step::Focus(Some(Field::Password))));
        assert_eq!(step("choose 2"), Some(Step::Choose(2)));
        assert_eq!(step("text a b"), Some(Step::Text("a b".into())));
        let flags = |f: u32| f as u16;
        assert_eq!(key("a"), Some(Key { flags: flags(KC_CHAR), vk: 0, scan: 0, ch: 97 }));
        assert_eq!(key("shift+ctrl+f4"), Some(Key { flags: flags(KC_SHIFT | KC_CTRL | KC_VIRTUALKEY), vk: VK_F4 as u16, scan: 0, ch: 0 }));
        assert_eq!(key("enter").map(|k| k.ch), Some(13));
        for bad in ["key", "key ab", "key ctrl+", "focus", "type a", "engine now", "text", "choose", "choose -1"] { assert_eq!(step(bad), None, "{bad}"); }
    }

    #[test]
    fn an_answer_is_told_in_words() {
        assert_eq!(words(&Answer::default()), "passed on");
        let answer = Answer {
            taken: true, commit: "は".into(), candidates: vec!["日本".into(), "二本".into()], selected: 1, mode: "あ".into(), keys: "asd".into(),
            composition: Composition { text: "二本a".into(), cursor: 2, segments: vec![
                Segment { chars: 2, kind: Kind::Selected }, Segment { chars: 1, kind: Kind::Raw }] },
        };
        assert_eq!(words(&answer), "taken, commits は, composes [二本]a with the cursor at 2, offers 日本 二本 and chose 二本, mode あ, keys asd");
    }
}
