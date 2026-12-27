// SPDX-License-Identifier: GPL-3.0-or-later

//! Keys through the input service (ADR-0215 stage 1), without processes or
//! sockets: which key is asked about, what waits behind it, and what
//! becomes of an answer.
//!
//! A key press takes two questions. The program that gets it is asked what
//! its focused window takes, which it says once it is done with all input
//! before this key; only for a text field is the engine asked about the key.
//! Meanwhile everything behind it waits, so input keeps its order. What
//! comes of it goes to the head of the queue. The questions cannot hold the
//! keyboard: past a question's limit its key goes to the program as typed,
//! and once keys have waited [`WAIT_LIMIT`] without a pause, so do all that
//! are queued by then.
//!
//! Ctrl+Space (the user's choice, 2026-12-23) switches the engine off and on
//! for all text windows, and on for one that reads single keys; in any other
//! window it is a key like the others.
//!
//! With several input methods in use (stage 5) the user goes to the next by
//! [`NextKey`], Ctrl+Shift if nothing else was chosen, or by the right
//! button on the input bar. The keys of Ctrl+Shift reach the program,
//! which has no use for them alone; any key or button between makes it a
//! shortcut like the others. What is being composed is typed first.
//!
//! A program that makes input method calls has joined (stage 4): it gets
//! the parts and the candidates of what it composes, says when they are
//! listed, may end the composition or choose, and may have set the engine
//! on or off for a window itself, which Ctrl+Space is then told to it for.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use sdl3::keyboard::Scancode;

use super::overlays::{HOST, OFF, UNNAMED};
use crate::desktop::proto::{self as desktop, Area, ComposeDetail, Input, InputType, InputWant};
use crate::gui::damage::Rect;
use crate::input::proto::{Bar, Answer, Composition, Field, Key, Kind, Methods, NextKey, Request, USUAL_KEYS};

// Programs refuse a page of more candidates than an engine has selection keys.
const _: () = assert!(crate::input::proto::MAX_KEYS == desktop::MAX_PAGE as usize);

/// How long a program has to say what its focused window takes: one that is
/// busy gets its keys as typed (Warpine's choice, unverified).
pub const FIELD_LIMIT: Duration = Duration::from_secs(1);
/// How long the service has to answer. It passes a key on itself after a
/// second, so this is for a service that hangs.
pub const ANSWER_LIMIT: Duration = Duration::from_millis(1500);
/// How long input may wait in all behind one question after another: an
/// engine or a program slow with each key adds up to no more.
pub const WAIT_LIMIT: Duration = ANSWER_LIMIT;
/// The most keys held down at once that are told apart.
const MAX_HELD: usize = 64;
/// The most windows that read single keys with the engine switched on.
const MAX_BY_HAND: usize = crate::desktop::state::MAX_INPUT_ON;
/// SDL's numbers of the mouse buttons.
pub const LEFT_BUTTON: u8 = 1;
const RIGHT_BUTTON: u8 = 3;
/// The most requests of programs that wait for a question's answer.
const MAX_WANTS: usize = 32;
/// How many keys' times are kept.
const MAX_TIMES: usize = 256;

/// What the server is to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// To a program: `ServerMsg::FieldAsk`.
    Field { slot: u32, id: u32 },
    /// To the service.
    Service(Request),
    /// To a program: `ServerMsg::InputSwitch`.
    Switch { slot: u32, window: u32, on: bool },
    /// To the launcher: the next input method.
    Next,
    /// To the launcher: the user put the input bar there.
    Bar(Bar),
}

/// A program's `ClientMsg::Field`.
#[derive(Debug, Clone, Copy)]
pub struct FieldAnswer {
    pub id: u32,
    pub window: u32,
    /// `None`: the focused window takes no text.
    pub takes: Option<InputType>,
    /// It still shows the composition.
    pub composing: bool,
    /// The code page it gets text in.
    pub codepage: u32,
    /// The program switched the engine on or off for the window itself.
    pub on: Option<bool>,
}

/// The window typed into, as far as it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Here {
    /// Program, window.
    at: (u32, u32),
    /// It reads single keys.
    raw: bool,
    /// As `FieldAnswer::on`.
    on: Option<bool>,
}

/// The candidates an engine offers for what program `slot` composes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub slot: u32,
    /// Another for each answer.
    pub number: u32,
    pub candidates: Vec<String>,
    pub selected: usize,
    /// The keys that take those of a page, as many as a page has.
    pub keys: String,
    pub codepage: u32,
    /// It is listed: always, unless the program says when; and where, in
    /// place of the program's text cursor.
    pub shown: bool,
    pub near: Option<Area>,
}

impl Offer {
    /// How many candidates a page lists.
    pub fn page(&self) -> usize { self.keys.chars().count().max(1) }
}

/// Where the list of them is on the desktop: all of it, and the rows that
/// can be chosen, each with its candidate's index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub area: Rect,
    pub rows: Vec<(Rect, u16)>,
}

/// The parts of the input bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// It is dragged by this.
    Grip,
    /// The input method's name: to the next.
    Name,
    /// Its mode: off and on.
    Mode,
    /// Into the Task Bar, and out again.
    Dock,
}

/// Where the bar and its parts are on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarPlace {
    pub area: Rect,
    pub cells: Vec<(Rect, Cell)>,
}

/// What the input at the head of the queue does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    /// It goes to the program.
    Goes,
    /// It waits for an answer, and all behind it.
    Waits,
    /// It was taken off the queue: look again.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Field(u32),
    Engine(u32),
}

/// What the engine is to be asked.
#[derive(Debug)]
enum What {
    /// A key, with the text it types.
    Key(Input, Option<String>),
    /// The candidate the user pointed at.
    Choose(u16),
    /// Nothing: the user pointed at the mode on the input bar, which does as
    /// Ctrl+Space does.
    Switch,
}

/// What the pointer is on, over every window.
#[derive(Debug, Clone, Copy)]
enum Over {
    /// The list, and the candidate that can be chosen there.
    List(Option<u16>),
    /// The input bar, whose part it is, and where the bar begins.
    Bar(Option<Cell>, (i32, i32)),
}

/// What a press there does.
enum Chosen { Candidate(u16), Switch, Next, Dock }

/// How far Ctrl+Shift has come: which of the two are down, and whether both
/// were with nothing else pressed since. `used`: a key the server kept was
/// pressed with them, which is not among what the programs get. `both`: they
/// were down together since neither was.
#[derive(Debug, Default)]
struct Chord { ctrl: bool, shift: bool, whole: bool, used: bool, both: bool }

#[derive(Debug)]
struct Asked {
    slot: u32,
    what: What,
    /// The program's (`FieldAnswer`), once it is known.
    codepage: u32,
    stage: Stage,
    /// When this stage began, and when the first did.
    since: Instant,
    began: Instant,
}

#[derive(Debug, Default)]
pub struct Typing {
    engine: bool,
    /// There is another input method to go to, the one in use is the
    /// host's, and the keys that go to the next.
    several: bool,
    host: bool,
    next: NextKey,
    chord: Chord,
    /// The service left a question unanswered: it is asked no more until it
    /// answers.
    silent: bool,
    /// Each window typed into is asked about, without an engine too.
    watched: bool,
    /// The user went to the next: this one is asked no more, what it would
    /// compose now being lost.
    leaving: bool,
    /// The last number given to a question.
    last: u32,
    asked: Option<Asked>,
    /// One for each input at the head of the queue that is past the
    /// question: the program it is for, if it is for no other.
    judged: VecDeque<Option<u32>>,
    /// The text field the engine knows to have the focus: program, window.
    field: Option<(u32, u32)>,
    /// The program that shows a composition, and its text.
    shown: Option<u32>,
    shown_text: String,
    /// The candidates for it, where they are listed, and the mouse button
    /// that went down on the list or the input bar, whose release is
    /// no program's (a bit for each).
    offer: Option<Offer>,
    place: Option<Place>,
    pressed: u32,
    /// How much input was queued since the list is as it is: what is before
    /// it was meant for what the user saw then.
    newer: usize,
    /// The engine's name of its mode, where the input bar is to be and is,
    /// where the user is dragging it by and has dragged it to, and the
    /// window typed into.
    mode: String,
    bar: Bar,
    bar_place: Option<BarPlace>,
    /// Where the bar was before, and how much input was queued since it
    /// is not: what is before that was meant for what the user saw then.
    bar_before: Option<BarPlace>,
    bar_newer: usize,
    drag: Option<(i32, i32)>,
    dragged: Option<(i32, i32)>,
    here: Option<Here>,
    /// The question that asks for no key, but for `here`.
    look: Option<(u32, u32)>,
    /// The user switched the engine off for text windows, and on for these
    /// that read single keys: program, window.
    off: bool,
    by_hand: HashSet<(u32, u32)>,
    /// The keys held down whose press the program got, and those of which
    /// the engine took every press so far: their releases are not the
    /// program's either.
    passed: HashSet<i32>,
    taken: HashSet<i32>,
    /// Programs that left a question unanswered, and its number.
    late: HashMap<u32, u32>,
    /// Since when input has waited without a pause.
    waiting: Option<Instant>,
    /// It waited too long: what is queued goes as typed.
    hurried: bool,
    asks: Vec<Ask>,
    /// The programs that make input method calls, and what they asked for
    /// that waits.
    joined: HashSet<u32>,
    wants: VecDeque<(u32, InputWant)>,
    /// How long the last keys took until the engine's answer.
    took: VecDeque<Duration>,
}

impl Typing {
    pub fn engine(&self) -> bool { self.engine }

    /// The candidates to list.
    pub fn offer(&self) -> Option<&Offer> { self.offer.as_ref().filter(|o| o.shown) }

    /// They are listed at `place`, or nowhere.
    pub fn placed(&mut self, place: Option<Place>) { (self.place, self.newer) = (place, 0); }

    /// Another input is at the end of the queue.
    pub fn queued(&mut self) { (self.newer, self.bar_newer) = (self.newer.saturating_add(1), self.bar_newer.saturating_add(1)); }

    /// What the user switched: whether the engine is off for text windows,
    /// and the windows of single keys it is on for (ADR-0224: the next
    /// server's too).
    pub fn switches(&self) -> (bool, Vec<(u32, u32)>) {
        let mut on: Vec<_> = self.by_hand.iter().copied().collect();
        on.sort_unstable();
        (self.off, on)
    }

    pub fn restore(&mut self, off: bool, on: &[(u32, u32)]) {
        self.off = off;
        self.by_hand = on.iter().take(MAX_BY_HAND).copied().collect();
    }

    /// What the input bar shows as the mode; `None` without an engine. It is where
    /// the engine is off (`OFF`) or has not said (`UNNAMED`).
    pub fn mode(&self) -> Option<&str> {
        // The host's input method shows its mode itself; this says whose
        // turn it is, and is where the pointer goes to the next.
        if !self.engine {
            // One that is starting has not said.
            return self.several.then_some(if self.host { HOST.shown() } else { UNNAMED });
        }
        if self.silent { return None; }
        let on = self.here.map_or(!self.off, |h| self.is_on(h));
        Some(if !on { OFF } else if self.mode.is_empty() { UNNAMED } else { &self.mode })
    }

    fn is_on(&self, h: Here) -> bool { h.on.unwrap_or_else(|| if h.raw { self.by_hand.contains(&h.at) } else { !self.off }) }

    /// Whether an engine is on where text is typed now; `None` while that is
    /// not known.
    pub fn is_on_here(&self) -> Option<bool> { if self.engine { self.here.map(|h| self.is_on(h)) } else { Some(false) } }

    /// What the programs that joined are told: whether there is an engine,
    /// whether it is on for text windows, its name for its mode.
    pub fn state(&self) -> (bool, bool, &str) { (self.engine, !self.off, &self.mode) }

    /// Program `slot` asks for something of what it composes. What the
    /// question under way decides on waits for its answer.
    pub fn want(&mut self, slot: u32, want: InputWant) {
        match want {
            InputWant::Join => { self.joined.insert(slot); }
            InputWant::List { number, show, near } => if let Some(o) = self.offer.as_mut().filter(|o| o.slot == slot && o.number == number) {
                (o.shown, o.near) = (show, near);
            },
            InputWant::Look => {}
            _ if self.wants.len() < MAX_WANTS => self.wants.push_back((slot, want)),
            _ => log::warn!("[desktop] client {slot} asks too much of the input method"),
        }
    }

    /// Do what programs asked for, no question being under way. `target`:
    /// the program typed into.
    pub fn do_wants(&mut self, queue: &mut VecDeque<Input>, target: Option<u32>, now: Instant) {
        while self.asked.is_none() && let Some((slot, want)) = self.wants.pop_front() {
            if self.shown != Some(slot) { continue; }
            match want {
                InputWant::Complete => self.complete(slot, queue),
                InputWant::Cancel => {
                    self.clear(queue);
                    self.leave_field();
                }
                InputWant::Choose { number, index } => if target == Some(slot) && self.engine && !self.silent && !self.hurried
                    && !self.late.contains_key(&slot) && self.offer.as_ref().is_some_and(|o| o.number == number && usize::from(index) < o.candidates.len()) {
                    self.ask(slot, What::Choose(index), now);
                },
                InputWant::Join | InputWant::Look | InputWant::List { .. } => {}
            }
        }
    }

    /// The user's input methods.
    pub fn set_methods(&mut self, methods: &Methods) {
        // The keys held down stay so: Shift again with Ctrl held goes one
        // further.
        (self.several, self.host, self.next) = (methods.list.len() > 1, !methods.engine, methods.next);
        // One put away begins beside the text again.
        if methods.bar != self.bar { (self.bar, self.drag, self.dragged) = (methods.bar, None, None); }
    }

    /// The host took the keyboard away, and lets go of every key before it
    /// says so: that is no choice of the user's.
    pub fn focus_lost(&mut self) { self.chord.whole = false; }

    /// Ctrl+Shift, down now or still on the way to its program, was pressed
    /// for a key of the server's own.
    pub fn chord_used(&mut self) { self.chord.used = true; }

    /// `input` goes to its program: whether it is, or ends, Ctrl+Shift.
    pub fn saw(&mut self, input: &Input, queue: &mut VecDeque<Input>) {
        let c = &mut self.chord;
        match *input {
            Input::Key { down, scancode, mods, .. } => {
                let is = |keys: [Scancode; 2]| keys.iter().any(|&k| k as i32 == scancode);
                let held = if is([Scancode::LCtrl, Scancode::RCtrl]) { &mut c.ctrl } else if is([Scancode::LShift, Scancode::RShift]) { &mut c.shift }
                    // A key let go was pressed before.
                    else { c.whole &= !down; return };
                // Held down it repeats, and that is no other key.
                if down && *held { return; }
                *held = down;
                let ended = !down && std::mem::take(&mut c.whole) && !c.used;
                c.both |= c.ctrl && c.shift;
                // A release from before the two came is not theirs.
                if !c.ctrl && !c.shift && std::mem::take(&mut c.both) { c.used = false; }
                if down { c.whole = c.ctrl && c.shift && !with_others(mods); }
                if ended && self.next == NextKey::CtrlShift { self.go_to_next(queue); }
            }
            Input::Button { .. } | Input::Wheel { .. } => c.whole = false,
            _ => {}
        }
    }

    /// The user goes to the next input method.
    pub fn next_method(&mut self, queue: &mut VecDeque<Input>) { self.go_to_next(queue); }

    /// Whether there is another one to go to.
    pub fn has_several(&self) -> bool { self.several }

    /// The next input method. What is composed is typed.
    fn go_to_next(&mut self, queue: &mut VecDeque<Input>) {
        if !self.several { return; }
        if let Some(slot) = self.shown { self.complete(slot, queue); }
        self.asks.push(Ask::Next);
        self.leaving = self.engine;
    }

    /// The input bar is there, or nowhere.
    pub fn bar_is(&mut self, place: Option<BarPlace>) {
        if place == self.bar_place { return; }
        (self.bar_before, self.bar_newer) = (std::mem::replace(&mut self.bar_place, place), 0);
    }

    /// Where the user dragged the floating bar (ADR-0224: the next server's
    /// too).
    pub fn dragged(&self) -> Option<(i32, i32)> { self.dragged }
    pub fn restore_bar(&mut self, at: Option<(i32, i32)>) { self.dragged = at; }

    /// Whether the floating bar shows while program `active` is: where text
    /// goes, or keys the user switched the engine on for.
    pub fn bar_floats_for(&self, active: u32) -> bool {
        self.here.is_some_and(|h| h.at.0 == active && (!h.raw || (self.engine && self.is_on(h))))
    }

    /// The text cursor of the active program `slot` is somewhere else: it
    /// may take text now where it took none.
    pub fn cursor_moved(&mut self, slot: u32) {
        if self.here.is_none_or(|h| h.raw) && self.look.is_none() { self.look_again(slot); }
    }

    /// Ask the active program `slot` again what it takes; what it took so
    /// far holds until it answers.
    pub fn look_again(&mut self, slot: u32) {
        let here = self.here.filter(|h| h.at.0 == slot);
        self.moved(Some(slot));
        self.here = here;
    }

    /// Whether what the focused window takes is asked for the bar's sake.
    fn asks_for_the_bar(&self) -> bool { if self.engine { !self.silent } else { self.several } }

    /// The on-screen keyboard wants to know it too, or not.
    pub fn watch(&mut self, watched: bool) { self.watched = watched; }

    /// Another window has become active, of program `target`, which is asked
    /// what it takes, for the indicator. Nothing waits for that.
    pub fn moved(&mut self, target: Option<u32>) {
        (self.here, self.look) = (None, None);
        let Some(slot) = target.filter(|_| self.watched || self.asks_for_the_bar()) else { return };
        // A key's question tells it too, and a program answers only the
        // last one it got.
        if self.asked.as_ref().is_some_and(|a| a.slot == slot && matches!(a.stage, Stage::Field(_))) { return; }
        let id = self.number();
        if let Some(late) = self.late.get_mut(&slot) { *late = id; }
        self.look = Some((slot, id));
        self.asks.push(Ask::Field { slot, id });
    }

    /// Whether a key waits for its answer.
    pub fn waits(&self) -> bool { self.asked.is_some() }

    /// What is to be sent now.
    pub fn asks(&mut self) -> Vec<Ask> { std::mem::take(&mut self.asks) }

    /// How long the last keys the engine answered took, both questions
    /// together: how many, the middle one, the slowest.
    pub fn tally(&self) -> Option<(usize, Duration, Duration)> {
        let mut took: Vec<Duration> = self.took.iter().copied().collect();
        took.sort_unstable();
        Some((took.len(), *took.get(took.len() / 2)?, *took.last()?))
    }

    /// When the question under way is given up.
    pub fn deadline(&self) -> Option<Instant> {
        let a = self.asked.as_ref()?;
        let at = a.since + a.limit();
        Some(self.waiting.map_or(at, |w| at.min(w + WAIT_LIMIT)))
    }

    /// No input is queued.
    pub fn idle(&mut self) {
        if self.asked.is_none() { (self.waiting, self.hurried) = (None, false); }
    }

    /// What lies at a point over every window, unless a window has the
    /// pointer wherever it is (`taken`): a button pressed on it is held, or
    /// it has a menu open or a capture.
    /// `queued` counts the input from this one on.
    fn over(&self, (x, y): (i32, i32), queued: usize, taken: bool) -> Option<Over> {
        if taken { return None; }
        let at = Rect::at(x, y, 1, 1);
        if let Some(p) = self.place.as_ref().filter(|p| self.offer().is_some() && p.area.contains(&at)) {
            return Some(Over::List(p.rows.iter().find(|(r, _)| r.contains(&at)).map(|&(_, i)| i)));
        }
        let bar = if queued > self.bar_newer { &self.bar_before } else { &self.bar_place };
        let bar = bar.as_ref().filter(|b| (self.engine || self.several) && b.area.contains(&at))?;
        Some(Over::Bar(bar.cells.iter().find(|(r, _)| r.contains(&at)).map(|c| c.1), (bar.area.x0, bar.area.y0)))
    }

    /// Whether `input`, with `queued` waiting from it on, is a button
    /// pressed on the list or the input bar.
    pub fn presses_overlay(&self, input: &Input, queued: usize, taken: bool) -> bool {
        matches!(*input, Input::Button { down: true, x, y, .. } if self.over((x, y), queued, taken).is_some())
    }

    /// Take the pointer's input at the head of `queue` if it is on the list
    /// of candidates or the input bar, which lie over every window; not
    /// while a window has the pointer (`taken`). The left button chooses,
    /// or does what the bar's part is for: it switches the engine for
    /// `target`, the program typed into, or drags the bar. The right one
    /// there goes to the next input method.
    pub fn on_overlay(&mut self, queue: &mut VecDeque<Input>, target: Option<u32>, taken: bool, now: Instant) -> Option<Input> {
        if self.asked.is_some() || !self.judged.is_empty() { return None; }
        let bit = |button: u8| 1u32.checked_shl(button.into()).unwrap_or(0);
        let mut chosen = None;
        match *queue.front()? {
            Input::Button { down: false, button, .. } if self.pressed & bit(button) != 0 => {
                self.pressed &= !bit(button);
                if button == LEFT_BUTTON { self.drag = None; }
            }
            // Dragged it goes with the pointer, over whatever that is.
            Input::Motion { x, y, .. } if self.drag.is_some() =>
                self.dragged = self.drag.map(|(dx, dy)| (x.saturating_sub(dx), y.saturating_sub(dy))),
            Input::Button { down: true, button, x, y, .. } => {
                if button == LEFT_BUTTON { self.drag = None; }
                let Some(over) = self.over((x, y), queue.len(), taken) else {
                    // Its release is a program's.
                    self.pressed &= !bit(button);
                    return None;
                };
                self.pressed |= bit(button);
                chosen = match (button, over) {
                    (LEFT_BUTTON, Over::List(at)) => at.map(Chosen::Candidate),
                    (LEFT_BUTTON, Over::Bar(Some(Cell::Grip), (x0, y0))) => {
                        self.drag = Some((x.saturating_sub(x0), y.saturating_sub(y0)));
                        None
                    }
                    (LEFT_BUTTON, Over::Bar(Some(Cell::Dock), _)) => Some(Chosen::Dock),
                    (LEFT_BUTTON, Over::Bar(Some(Cell::Mode), _)) if self.engine => Some(Chosen::Switch),
                    (LEFT_BUTTON, Over::Bar(Some(Cell::Mode), _)) if !self.host => None,
                    (LEFT_BUTTON, Over::Bar(Some(Cell::Mode | Cell::Name), _)) | (RIGHT_BUTTON, Over::Bar(..)) => Some(Chosen::Next),
                    _ => None,
                };
            }
            Input::Motion { x, y, .. } | Input::Wheel { x, y, .. } if self.over((x, y), queue.len(), taken).is_some() => {}
            _ => return None,
        }
        // Pressed before the list was as it is now, it chose another.
        let seen = queue.len() <= self.newer;
        let input = queue.pop_front();
        if chosen.is_some() { self.chord.whole = false; }
        match chosen {
            Some(Chosen::Candidate(index)) if seen => if let Some(slot) = self.offer.as_ref().map(|o| o.slot)
                && self.engine && !self.silent && !self.hurried && !self.late.contains_key(&slot) {
                self.ask(slot, What::Choose(index), now);
            },
            Some(Chosen::Next) => self.go_to_next(queue),
            Some(Chosen::Dock) => self.asks.push(Ask::Bar(if self.bar == Bar::Floating { Bar::Docked } else { Bar::Floating })),
            Some(Chosen::Switch) => match target {
                Some(slot) if !self.late.contains_key(&slot) => self.ask(slot, What::Switch, now),
                _ => self.switch_unasked(target, queue),
            },
            _ => {}
        }
        input
    }

    /// Ask the program first.
    fn ask(&mut self, slot: u32, what: What, now: Instant) {
        self.waiting.get_or_insert(now);
        let id = self.number();
        self.asks.push(Ask::Field { slot, id });
        self.asked = Some(Asked { slot, what, codepage: 0, stage: Stage::Field(id), since: now, began: now });
    }

    /// The input at the head of `queue`, which `target` gets.
    pub fn head(&mut self, queue: &mut VecDeque<Input>, target: Option<u32>, now: Instant) -> Head {
        if self.asked.is_some() { return Head::Waits; }
        if let Some(&only) = self.judged.front() {
            if only.is_none() || only == target { return Head::Goes; }
            // The engine's text for a program that is no longer typed into.
            self.judged.pop_front();
            queue.pop_front();
            return Head::Gone;
        }
        match queue.front() {
            Some(Input::Key { down: false, scancode, .. }) => {
                let taken = self.taken.remove(scancode);
                if self.passed.remove(scancode) || !taken { return Head::Goes; }
                queue.pop_front();
                Head::Gone
            }
            // The switch held down switches once.
            Some(key @ Input::Key { repeat: true, scancode, .. }) if is_switch(key) && self.taken.contains(scancode) => {
                queue.pop_front();
                Head::Gone
            }
            // Whatever is typed into; held down it goes one further only.
            Some(key @ Input::Key { repeat, scancode, .. }) if self.several && self.next == NextKey::CtrlShiftSpace && is_next(key) => {
                let (repeat, scancode) = (*repeat, *scancode);
                queue.pop_front();
                hold(&mut self.taken, scancode);
                if !repeat { self.go_to_next(queue); }
                Head::Gone
            }
            Some(key @ Input::Key { down: true, scancode, .. }) => {
                self.chord.whole &= !asked_about(key);
                let on = !self.off || !self.by_hand.is_empty() || is_switch(key);
                let Some(slot) = target.filter(|s| self.engine && !self.leaving && (on || self.joined.contains(s)) && !self.silent && !self.hurried && asked_about(key) && !self.late.contains_key(s)) else {
                    hold(&mut self.passed, *scancode);
                    return Head::Goes;
                };
                let Some(key) = queue.pop_front() else { return Head::Waits };
                let text = match queue.front() {
                    Some(Input::Text(_)) => queue.pop_front().and_then(|i| if let Input::Text(t) = i { Some(t) } else { None }),
                    _ => None,
                };
                self.ask(slot, What::Key(key, text), now);
                Head::Waits
            }
            // Text of no key, such as the host's input method's: the program
            // ends its composition for it, and so does the engine.
            Some(Input::Text(_)) if self.shown.is_some() && self.shown == target => {
                self.shown = None;
                self.leave_field();
                Head::Goes
            }
            _ => Head::Goes,
        }
    }

    /// The input at the head of the queue went to the program.
    pub fn went(&mut self) { self.judged.pop_front(); }

    /// Program `slot` says what its focused window takes.
    pub fn field(&mut self, slot: u32, said: FieldAnswer, queue: &mut VecDeque<Input>, now: Instant) {
        if self.late.get(&slot) == Some(&said.id) { self.late.remove(&slot); }
        let at = (slot, said.window);
        let here = Here { at, raw: matches!(said.takes, Some(InputType::Raw | InputType::Address)), on: said.on };
        if self.look.take_if(|l| *l == (slot, said.id)).is_some() {
            self.here = said.takes.filter(|_| self.asks_for_the_bar()).map(|_| here);
            return;
        }
        let Some(mut asked) = self.asked.take_if(|a| a.slot == slot && a.stage == Stage::Field(said.id)) else { return };
        self.here = said.takes.map(|_| here);
        // Given up there, by a click or a move of the focus and back.
        if self.shown == Some(slot) && !said.composing {
            self.shown = None;
            self.leave_field();
        }
        // One forgotten here that is there still is to go.
        if self.shown.is_none() && said.composing { (self.shown, self.shown_text) = (Some(slot), String::new()); }
        asked.codepage = said.codepage;
        match &asked.what {
            What::Key(key @ Input::Key { scancode, .. }, _) if is_switch(key) && matches!(said.takes, Some(InputType::Text | InputType::Raw | InputType::Address)) => {
                self.switch(here, queue);
                hold(&mut self.taken, *scancode);
                return;
            }
            // The bar is no window's, so it switches whatever has the
            // focus.
            What::Switch => return self.switch(here, queue),
            _ => {}
        }
        let on = match said.takes {
            Some(InputType::Text | InputType::Raw | InputType::Address) => self.is_on(here),
            // The service is told of these as none, and no key.
            Some(InputType::Password | InputType::Digits) | None => false,
        };
        if !on { self.leave_field(); }
        let key = match &asked.what {
            What::Key(key, text) => if on { question(key, text.as_deref()) } else { None },
            What::Choose(index) => {
                // Only for the composition it was offered for.
                if self.field == Some(at) && self.shown == Some(slot) {
                    let seq = self.number();
                    self.asks.push(Ask::Service(Request::Choose { seq, index: *index }));
                    (asked.stage, asked.since) = (Stage::Engine(seq), now);
                    self.asked = Some(asked);
                }
                return;
            }
            What::Switch => return,
        };
        let clear = self.shown.is_some() && (self.field.is_none() || self.field != Some((slot, said.window)));
        let Some(key) = key else {
            self.pass(asked, clear, queue);
            return;
        };
        if self.field != Some((slot, said.window)) {
            self.field = Some((slot, said.window));
            if clear { self.clear(queue); }
            let seq = self.number();
            self.asks.push(Ask::Service(Request::Focus { seq, field: Some(Field::Text) }));
        }
        let seq = self.number();
        self.asks.push(Ask::Service(Request::Key { seq, key }));
        (asked.stage, asked.since) = (Stage::Engine(seq), now);
        self.asked = Some(asked);
    }

    /// The service answered question `seq`.
    pub fn answer(&mut self, seq: u32, answer: Answer, queue: &mut VecDeque<Input>, now: Instant) {
        // It is there again; what it composes was given up here.
        if std::mem::take(&mut self.silent) { self.leave_field(); }
        let Some(asked) = self.asked.take_if(|a| a.stage == Stage::Engine(seq)) else { return };
        if matches!(asked.what, What::Key(..)) {
            if self.took.len() == MAX_TIMES { self.took.pop_front(); }
            self.took.push_back(now.saturating_duration_since(asked.began));
        }
        let slot = asked.slot;
        if !answer.mode.is_empty() { self.mode.clone_from(&answer.mode); }
        let joined = self.joined.contains(&slot);
        // They belong to what is composed.
        self.offer = (!answer.composition.text.is_empty() && !answer.candidates.is_empty()).then_some(Offer {
            slot, number: seq, candidates: answer.candidates, selected: answer.selected.into(), codepage: asked.codepage,
            keys: if answer.keys.is_empty() { USUAL_KEYS.into() } else { answer.keys },
            shown: !joined, near: None });
        let mut out = Vec::new();
        // A text committed ends the program's composition by itself.
        if !answer.commit.is_empty() {
            out.push((Input::Text(answer.commit), Some(slot)));
            self.shown = None;
        }
        if answer.taken {
            if let What::Key(Input::Key { scancode, .. }, _) = asked.what { hold(&mut self.taken, scancode); }
        } else {
            if matches!(asked.what, What::Key(_, Some(_))) { self.shown = None; }
            out.extend(self.as_typed(asked));
        }
        if !answer.composition.text.is_empty() {
            self.shown_text.clone_from(&answer.composition.text);
            let detail = if joined { detail(&answer.composition, self.offer.as_ref()) } else { ComposeDetail::default() };
            out.push((compose(answer.composition, detail), Some(slot)));
            self.shown = Some(slot);
        } else if self.shown.take().is_some() {
            out.push((nothing(), Some(slot)));
        }
        self.put(out, queue);
    }

    /// An engine is there, or none is, or the service itself is gone.
    pub fn set_engine(&mut self, ready: bool, queue: &mut VecDeque<Input>) {
        self.engine = ready;
        (self.silent, self.leaving) = (false, false);
        // A new engine knows of no field, one that is gone needs no word.
        self.field = None;
        self.offer = None;
        self.mode.clear();
        match self.asked.take() {
            // The field's answer is for whichever engine is there then.
            Some(a) if ready && matches!(a.stage, Stage::Field(_)) => {
                self.asked = Some(a);
                if self.shown.is_some() { self.clear(queue); }
            }
            Some(a) => self.pass(a, true, queue),
            None => self.clear(queue),
        }
    }

    /// Give up a question past its limit; the key goes as typed.
    pub fn tick(&mut self, queue: &mut VecDeque<Input>, now: Instant) {
        if self.deadline().is_none_or(|at| now < at) { return; }
        let Some(asked) = self.asked.take() else { return };
        self.hurried = self.waiting.is_some_and(|w| now >= w + WAIT_LIMIT);
        match asked.stage {
            Stage::Field(id) => { self.late.insert(asked.slot, id); }
            // One that is only slow answers yet, and is asked again then.
            Stage::Engine(_) => self.silent = true,
        }
        self.leave_field();
        if matches!(asked.what, What::Switch) {
            self.switch_unasked(Some(asked.slot), queue);
        } else {
            self.pass(asked, true, queue);
        }
    }

    /// Program `slot` ended.
    pub fn gone(&mut self, slot: u32, queue: &mut VecDeque<Input>) {
        self.late.remove(&slot);
        self.by_hand.retain(|(s, _)| *s != slot);
        self.here = self.here.filter(|h| h.at.0 != slot);
        self.joined.remove(&slot);
        self.wants.retain(|(s, _)| *s != slot);
        self.look = self.look.filter(|(s, _)| *s != slot);
        if self.shown == Some(slot) { self.shown = None; }
        if self.field.is_some_and(|(s, _)| s == slot) { self.leave_field(); }
        if let Some(asked) = self.asked.take_if(|a| a.slot == slot) { self.pass(asked, false, queue); }
    }

    /// The user switched the engine where program `target` is typed into,
    /// which cannot be asked: for the window last known there.
    fn switch_unasked(&mut self, target: Option<u32>, queue: &mut VecDeque<Input>) {
        let slot = target.unwrap_or(u32::MAX);
        let here = self.here.filter(|h| h.at.0 == slot).unwrap_or(Here { at: (slot, 0), raw: false, on: None });
        self.switch(here, queue);
    }

    /// The user switched the engine off or on for the window `here`, whose
    /// program is told if it had set that itself. What is being composed
    /// there is typed.
    fn switch(&mut self, here: Here, queue: &mut VecDeque<Input>) {
        let Here { at, raw, on } = here;
        if let Some(on) = on {
            let on = !on;
            self.asks.push(Ask::Switch { slot: at.0, window: at.1, on });
            if let Some(h) = self.here.as_mut().filter(|h| h.at == at) { h.on = Some(on); }
        } else if !raw {
            self.off = !self.off;
        } else if !self.by_hand.remove(&at) {
            if self.by_hand.len() >= MAX_BY_HAND { self.by_hand.clear(); }
            self.by_hand.insert(at);
        }
        self.complete(at.0, queue);
    }

    /// What program `slot` composes, if it does, is typed as it is; what
    /// another does is given up.
    fn complete(&mut self, slot: u32, queue: &mut VecDeque<Input>) {
        let text = std::mem::take(&mut self.shown_text);
        if self.shown == Some(slot) && !text.is_empty() {
            self.shown = None;
            self.put(vec![(Input::Text(text), Some(slot))], queue);
        } else {
            self.clear(queue);
        }
        self.leave_field();
    }

    /// Number the questions from `start` on: a random one, so that an answer
    /// to a server that died is none to the next one's (ADR-0224).
    pub fn number_from(&mut self, start: u32) { self.last = start; }

    fn number(&mut self) -> u32 {
        self.last = self.last.wrapping_add(1);
        self.last
    }

    /// The inputs of a key as it was typed.
    fn as_typed(&mut self, asked: Asked) -> impl Iterator<Item = (Input, Option<u32>)> + use<> {
        let (key, text) = match asked.what { What::Key(key, text) => (Some(key), text), What::Choose(_) | What::Switch => (None, None) };
        if let Some(Input::Key { scancode, .. }) = key { hold(&mut self.passed, scancode); }
        key.map(|k| (k, None)).into_iter().chain(text.map(|t| (Input::Text(t), None)))
    }

    /// Tell the engine that no text field has the focus, if it knows one.
    fn leave_field(&mut self) {
        self.offer = None;
        if self.field.take().is_none() { return; }
        let seq = self.number();
        self.asks.push(Ask::Service(Request::Focus { seq, field: None }));
    }

    /// The key goes on as typed; before it, with `clear`, the end of the
    /// composition.
    fn pass(&mut self, asked: Asked, clear: bool, queue: &mut VecDeque<Input>) {
        let mut out = Vec::new();
        if clear && let Some(slot) = self.shown.take() { out.push((nothing(), Some(slot))); }
        out.extend(self.as_typed(asked));
        self.put(out, queue);
    }

    fn clear(&mut self, queue: &mut VecDeque<Input>) {
        if let Some(slot) = self.shown.take() { self.put(vec![(nothing(), Some(slot))], queue); }
    }

    /// Put `inputs` behind what is judged already, before what is not.
    fn put(&mut self, inputs: Vec<(Input, Option<u32>)>, queue: &mut VecDeque<Input>) {
        for (input, only) in inputs {
            queue.insert(self.judged.len().min(queue.len()), input);
            self.judged.push_back(only);
        }
    }
}

impl Asked {
    fn limit(&self) -> Duration {
        match self.stage {
            Stage::Field(_) => FIELD_LIMIT,
            Stage::Engine(_) => ANSWER_LIMIT,
        }
    }
}

fn hold(keys: &mut HashSet<i32>, scancode: i32) {
    if keys.len() < MAX_HELD { keys.insert(scancode); }
}

fn nothing() -> Input { Input::Compose { text: String::new(), start: 0, length: 0, detail: Box::default() } }

/// A composition as a program shows it: the part being converted selected,
/// or else the cursor.
fn compose(c: Composition, detail: ComposeDetail) -> Input {
    let (mut start, mut length) = (i32::from(c.cursor), 0);
    let mut at = 0;
    for s in &c.segments {
        if s.kind == Kind::Selected { (start, length) = (at, i32::from(s.chars)); }
        at += i32::from(s.chars);
    }
    Input::Compose { text: c.text, start, length, detail: Box::new(detail) }
}

/// The rest of it, for a program that makes input method calls.
fn detail(c: &Composition, offer: Option<&Offer>) -> ComposeDetail {
    let kind = |k| match k { Kind::Raw => desktop::PART_RAW, Kind::Converted => desktop::PART_CONVERTED, Kind::Selected => desktop::PART_SELECTED };
    ComposeDetail {
        parts: c.segments.iter().map(|s| (s.chars, kind(s.kind))).collect(),
        candidates: offer.map(|o| desktop::Candidates { number: o.number, texts: o.candidates.clone(), selected: o.selected as u16, page: o.page() as u8 }),
    }
}

/// Whether an engine may want this key press: not a modifier's alone, nor
/// the desktop's own keys (Ctrl+Esc, Ctrl+Alt+Esc).
fn asked_about(key: &Input) -> bool {
    let Input::Key { down: true, scancode, mods, .. } = key else { return false };
    let alone = [Scancode::LCtrl, Scancode::LShift, Scancode::LAlt, Scancode::LGui, Scancode::RCtrl, Scancode::RShift, Scancode::RAlt,
                 Scancode::RGui, Scancode::CapsLock, Scancode::NumLockClear, Scancode::ScrollLock];
    !alone.iter().any(|&s| s as i32 == *scancode)
        && !super::is_window_list_key(*scancode, *mods) && !super::is_modal_escape(*scancode, *mods)
}

/// Whether Alt or the logo key is held: the keys are then another shortcut's.
fn with_others(mods: u16) -> bool {
    use sdl3::keyboard::Mod;
    Mod::from_bits_truncate(mods).intersects(Mod::LALTMOD | Mod::RALTMOD | Mod::LGUIMOD | Mod::RGUIMOD)
}

/// Whether a key press is Ctrl+Space alone, which switches the input method.
fn is_switch(key: &Input) -> bool {
    use sdl3::keyboard::Mod;
    let Input::Key { down: true, scancode, mods, .. } = key else { return false };
    let mods = Mod::from_bits_truncate(*mods);
    *scancode == Scancode::Space as i32 && mods.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD)
        && !mods.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD | Mod::LALTMOD | Mod::RALTMOD)
}

/// Whether a key press is Ctrl+Shift+Space.
fn is_next(key: &Input) -> bool {
    use sdl3::keyboard::Mod;
    let Input::Key { down: true, scancode, mods, .. } = key else { return false };
    let mods = Mod::from_bits_truncate(*mods);
    *scancode == Scancode::Space as i32 && mods.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) && mods.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD)
        && !mods.intersects(Mod::LALTMOD | Mod::RALTMOD)
}

/// The key as an engine is asked about it; `None` for one that types more
/// than a character, as a failed dead key does.
fn question(key: &Input, text: Option<&str>) -> Option<Key> {
    let Input::Key { scancode, keycode, mods, repeat, .. } = key else { return None };
    let mut chars = text.unwrap_or_default().chars();
    let typed = chars.next();
    if chars.next().is_some() { return None; }
    Some(crate::gui::sdl_renderer::engine_key(*scancode, *keycode, *mods, *repeat, typed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::proto::Segment;
    use crate::loader::constants::{VK_F1, VK_NEWLINE};

    const PROGRAM: u32 = 3;
    const WINDOW: u32 = 0x30_0010;

    /// A desktop with an engine, the input typed so far, and what went to
    /// the program.
    struct Desk {
        t: Typing,
        q: VecDeque<Input>,
        got: Vec<Input>,
        target: Option<u32>,
        now: Instant,
        /// The program shows a composition.
        composing: bool,
    }

    fn press(c: char) -> [Input; 3] {
        let (s, k) = (Scancode::A as i32 + (c as i32 - 'a' as i32), c as u32);
        let key = |down| Input::Key { down, scancode: s, keycode: k, mods: 0, repeat: false };
        [key(true), Input::Text(c.into()), key(false)]
    }
    fn named(scancode: Scancode, keycode: sdl3::keyboard::Keycode) -> [Input; 2] {
        [true, false].map(|down| Input::Key { down, scancode: scancode as i32, keycode: keycode as u32, mods: 0, repeat: false })
    }
    /// `composing` only while the program shows something (`Desk::field`).
    fn takes(takes: Option<InputType>) -> FieldAnswer { FieldAnswer { id: 0, window: WINDOW, takes, composing: true, codepage: 1208, on: None } }
    fn composes(text: &str) -> Answer {
        Answer { taken: true, composition: Composition { text: text.into(), cursor: text.chars().count() as u16, segments: Vec::new() }, ..Default::default() }
    }
    fn shows(text: &str) -> Input { Input::Compose { text: text.into(), start: text.chars().count() as i32, length: 0, detail: Box::default() } }

    impl Desk {
        fn new() -> Desk {
            let mut d = Desk { t: Typing::default(), q: VecDeque::new(), got: Vec::new(), target: Some(PROGRAM), now: Instant::now(), composing: false };
            d.t.set_engine(true, &mut d.q);
            d
        }
        fn run(&mut self) {
            loop {
                if self.q.is_empty() {
                    self.t.idle();
                    return;
                }
                match self.t.head(&mut self.q, self.target, self.now) {
                    Head::Goes => {
                        if let Some(Input::Compose { text, .. }) = self.q.front() { self.composing = !text.is_empty(); }
                        self.got.extend(self.q.pop_front());
                        self.t.went();
                    }
                    Head::Waits => return,
                    Head::Gone => {}
                }
            }
        }
        fn type_in(&mut self, inputs: impl IntoIterator<Item = Input>) { self.q.extend(inputs); self.run(); }
        /// The program's answer; what the service is asked then.
        fn field(&mut self, said: FieldAnswer) -> Vec<Request> {
            let id = match self.t.asks().as_slice() {
                [.., Ask::Field { slot: PROGRAM, id }] => *id,
                other => panic!("the program is not asked: {other:?}"),
            };
            let composing = said.composing && self.composing;
            self.t.field(PROGRAM, FieldAnswer { id, composing, ..said }, &mut self.q, self.now);
            self.run();
            self.service()
        }
        fn service(&mut self) -> Vec<Request> {
            self.t.asks().into_iter().map(|a| match a { Ask::Service(r) => r, other => panic!("the program is asked or told: {other:?}") }).collect()
        }
        fn answer(&mut self, a: Answer) {
            self.t.answer(self.t.last, a, &mut self.q, self.now);
            self.run();
        }
        /// A key the engine composes.
        fn compose(&mut self, c: char, text: &str) {
            self.type_in(press(c));
            self.field(takes(Some(InputType::Text)));
            self.answer(composes(text));
        }
        fn took(&mut self) -> Vec<Input> { std::mem::take(&mut self.got) }
    }

    /// A bar that is its mode.
    fn mode_alone(area: Rect) -> BarPlace { BarPlace { area, cells: vec![(area, Cell::Mode)] } }

    /// The input methods of a user with `n` of them.
    fn methods(n: usize, next: NextKey) -> Methods {
        Methods { list: vec![Default::default(); n], current: 0, engine: true, next, bar: Bar::Docked, starts: true }
    }
    fn held(s: Scancode, down: bool) -> Input { Input::Key { down, scancode: s as i32, keycode: 0, mods: 0, repeat: false } }

    impl Desk {
        /// As the server does: what goes is seen.
        fn sees(&mut self, inputs: impl IntoIterator<Item = Input>) -> usize {
            for i in inputs { self.t.saw(&i, &mut self.q); }
            self.t.asks().into_iter().filter(|a| *a == Ask::Next).count()
        }
    }

    #[test]
    fn ctrl_shift_alone_goes_to_the_next_input_method() {
        use Scancode::{A, LCtrl, LShift, RCtrl, RShift};
        let chord = [held(LCtrl, true), held(LShift, true), held(LShift, false), held(LCtrl, false)];
        let mut d = Desk::new();
        assert_eq!(d.sees(chord.clone()), 0, "there is no other");
        d.t.set_methods(&methods(2, NextKey::CtrlShift));
        assert_eq!(d.sees(chord.clone()), 1);
        assert_eq!(d.sees([held(RShift, true), held(RCtrl, true), held(RCtrl, true), held(RCtrl, false), held(RShift, false)]), 1, "either way round, and held a while");
        assert_eq!(d.sees([held(LCtrl, true), held(LShift, true), held(LShift, false), held(LShift, true), held(LShift, false), held(LCtrl, false)]), 2, "Shift again with Ctrl held");
        // The launcher's word of it comes between the two.
        assert_eq!(d.sees([held(LCtrl, true), held(LShift, true), held(LShift, false)]), 1);
        d.t.set_methods(&methods(2, NextKey::CtrlShift));
        assert_eq!(d.sees([held(LShift, true), held(LShift, false), held(LCtrl, false)]), 1, "and after the next is in use");
        let alt = |s, down| Input::Key { down, scancode: s as i32, keycode: 0, mods: sdl3::keyboard::Mod::LALTMOD.bits(), repeat: false };
        assert_eq!(d.sees([alt(LCtrl, true), alt(LShift, true), alt(LShift, false), alt(LCtrl, false)]), 0, "with Alt");
        assert_eq!(d.sees([held(LCtrl, true), held(LShift, true)]), 0);
        d.t.focus_lost();
        assert_eq!(d.sees([held(LShift, false), held(LCtrl, false)]), 0, "the host let go of them");
        d.t.chord_used();
        assert_eq!(d.sees(chord.clone()), 0, "used for a key of the server's before the program got them");
        assert_eq!(d.sees(chord.clone()), 1, "and the next time not");
        // The end of an earlier shortcut was still on the way too.
        assert_eq!(d.sees([held(LCtrl, true)]), 0);
        d.t.chord_used();
        assert_eq!(d.sees([held(LCtrl, false)]), 0);
        assert_eq!(d.sees(chord.clone()), 0);
        assert_eq!(d.sees(chord.clone()), 1);
        for between in [held(A, true), Input::Button { down: true, button: 1, x: 0, y: 0, clicks: 1, touch: false }] {
            assert_eq!(d.sees([held(LCtrl, true), held(LShift, true), between, held(LShift, false), held(LCtrl, false)]), 0, "a shortcut");
        }
        assert_eq!(d.sees([held(LCtrl, true), held(LCtrl, false), held(LShift, true), held(LShift, false)]), 0, "one after the other");
        d.t.set_methods(&methods(2, NextKey::None));
        assert_eq!(d.sees(chord), 0);
    }

    #[test]
    fn a_composition_is_typed_before_the_next_input_method() {
        let mut d = Desk::new();
        d.t.set_methods(&methods(2, NextKey::CtrlShift));
        d.compose('k', "か");
        d.took();
        for (s, down) in [(Scancode::LCtrl, true), (Scancode::LShift, true), (Scancode::LShift, false)] { d.t.saw(&held(s, down), &mut d.q); }
        assert!(d.t.asks().contains(&Ask::Next));
        d.run();
        assert_eq!(d.took(), [Input::Text("か".into())]);
        // The engine that is left composes nothing any more.
        d.type_in(press('n'));
        assert!(!d.t.asks().iter().any(|a| matches!(a, Ask::Field { .. } | Ask::Service(Request::Key { .. }))));
        assert!(!d.took().is_empty(), "it is typed");
        d.t.set_engine(true, &mut d.q);
        d.type_in(press('n'));
        assert!(matches!(d.t.asks()[..], [Ask::Field { .. }]), "the next one is asked");
    }

    #[test]
    fn ctrl_shift_space_goes_to_the_next_when_chosen() {
        let mods = (sdl3::keyboard::Mod::LCTRLMOD | sdl3::keyboard::Mod::LSHIFTMOD).bits();
        let space = |down, repeat| Input::Key { down, scancode: Scancode::Space as i32, keycode: 32, mods, repeat };
        let mut d = Desk::new();
        d.t.set_methods(&methods(2, NextKey::CtrlShiftSpace));
        d.type_in([space(true, false), space(true, true), space(false, false)]);
        assert_eq!(d.t.asks(), [Ask::Next], "once, without asking the program");
        assert_eq!(d.took(), [], "and it is not the program's");
        d.t.set_engine(true, &mut d.q);
        d.t.set_methods(&methods(2, NextKey::CtrlShift));
        d.type_in([space(true, false)]);
        assert!(matches!(d.t.asks()[..], [Ask::Field { .. }]), "a key like the others");
    }

    /// Dragged by its grip the bar goes with the pointer, over whatever that
    /// is, until the button is let go; none of it is a window's. Put into
    /// the Task Bar and out again it forgets where it was.
    #[test]
    fn the_bar_is_dragged_and_docked() {
        let mut d = Desk::new();
        d.t.set_methods(&Methods { bar: Bar::Floating, ..methods(2, NextKey::None) });
        let (grip, name, dock) = (Rect::at(100, 50, 10, 20), Rect::at(110, 50, 60, 20), Rect::at(170, 50, 16, 20));
        d.t.bar_is(Some(BarPlace { area: Rect::at(100, 50, 86, 20), cells: vec![(grip, Cell::Grip), (name, Cell::Name), (dock, Cell::Dock)] }));
        let mouse = |d: &mut Desk, i| { d.q.push_back(i); d.t.queued(); d.t.on_overlay(&mut d.q, Some(PROGRAM), false, d.now).is_some() };
        let button = |down, x, y| Input::Button { down, button: LEFT_BUTTON, x, y, clicks: 1, touch: false };
        let to = |x, y| Input::Motion { x, y, dx: 0, dy: 0, buttons: 0, touch: false };
        assert!(mouse(&mut d, button(true, 104, 55)));
        assert_eq!(d.t.dragged(), None, "a click moves nothing");
        assert!(mouse(&mut d, to(604, 355)));
        assert_eq!(d.t.dragged(), Some((600, 350)));
        assert!(mouse(&mut d, button(false, 604, 355)));
        assert!(!mouse(&mut d, to(700, 400)), "a window's again");
        d.q.clear();
        assert_eq!((d.t.dragged(), d.t.asks()), (Some((600, 350)), vec![]));
        assert!(mouse(&mut d, button(true, 120, 55)) && mouse(&mut d, button(false, 120, 55)));
        assert_eq!(d.t.asks(), [Ask::Next]);
        assert!(mouse(&mut d, button(true, 175, 55)) && mouse(&mut d, button(false, 175, 55)));
        assert_eq!(d.t.asks(), [Ask::Bar(Bar::Docked)]);
        d.t.set_methods(&methods(2, NextKey::None));
        assert_eq!(d.t.dragged(), None);
        assert!(mouse(&mut d, button(true, 175, 55)));
        assert_eq!(d.t.asks(), [Ask::Bar(Bar::Floating)]);
        // A release that never came ends with the next press.
        d.t.set_methods(&Methods { bar: Bar::Floating, ..methods(2, NextKey::None) });
        assert!(mouse(&mut d, button(true, 104, 55)));
        assert!(!mouse(&mut d, button(true, 700, 400)) && !mouse(&mut d, to(710, 400)));
    }

    /// A press is for what the user saw when it was made, though the bar
    /// has gone elsewhere since.
    #[test]
    fn a_press_waiting_as_the_bar_moves_is_for_where_it_was() {
        let mut d = Desk::new();
        d.t.set_methods(&Methods { bar: Bar::Floating, ..methods(2, NextKey::None) });
        let press = |x| Input::Button { down: true, button: RIGHT_BUTTON, x, y: 12, clicks: 1, touch: false };
        let taken = |d: &mut Desk| d.t.on_overlay(&mut d.q, None, false, d.now).is_some();
        d.t.bar_is(Some(mode_alone(Rect::at(10, 10, 20, 20))));
        for x in [12, 212] { d.q.push_back(press(x)); d.t.queued(); }
        d.t.bar_is(Some(mode_alone(Rect::at(210, 10, 20, 20))));
        d.t.bar_is(Some(mode_alone(Rect::at(210, 10, 20, 20))));
        assert!(d.t.presses_overlay(&d.q[0], d.q.len(), false) && taken(&mut d));
        assert!(!taken(&mut d), "it was a window's");
        d.q.clear();
        d.q.push_back(press(212));
        d.t.queued();
        assert!(taken(&mut d));
    }

    /// With the host's input method the bar floats where text goes too, and
    /// what a program takes holds until it says otherwise.
    #[test]
    fn the_bar_asks_with_the_hosts_input_method_too() {
        let mut d = Desk::new();
        d.t.set_engine(false, &mut d.q);
        d.t.look_again(PROGRAM);
        assert_eq!(d.t.asks(), [], "with it alone there is no bar");
        d.t.set_methods(&Methods { engine: false, ..methods(2, NextKey::None) });
        let says = |d: &mut Desk, t| {
            d.t.look_again(PROGRAM);
            let before = d.t.bar_floats_for(PROGRAM);
            let asks = d.t.asks();
            let [Ask::Field { id, .. }] = asks[..] else { panic!("{asks:?}") };
            d.t.field(PROGRAM, FieldAnswer { id, ..takes(t) }, &mut d.q, d.now);
            (before, d.t.bar_floats_for(PROGRAM))
        };
        assert_eq!(says(&mut d, Some(InputType::Text)), (false, true));
        assert_eq!(says(&mut d, None), (true, false), "the focus is on a button");
        assert_eq!(says(&mut d, Some(InputType::Raw)), (false, false));
    }

    /// It floats where text is typed, not where single keys are read.
    #[test]
    fn the_bar_floats_where_text_goes() {
        let mut d = Desk::new();
        let said = |d: &mut Desk, t| { d.type_in(press('a')); d.field(takes(t)); d.t.set_engine(true, &mut d.q); d.run(); d.t.asks(); d.t.bar_floats_for(PROGRAM) };
        assert!(!d.t.bar_floats_for(PROGRAM), "not known yet");
        assert!(said(&mut d, Some(InputType::Text)) && !d.t.bar_floats_for(PROGRAM + 1));
        assert!(!said(&mut d, Some(InputType::Raw)) && !said(&mut d, None));
        d.t.cursor_moved(PROGRAM);
        assert!(matches!(d.t.asks()[..], [Ask::Field { slot: PROGRAM, .. }]), "asked again");
        d.t.cursor_moved(PROGRAM);
        assert_eq!(d.t.asks(), [], "once");
    }

    #[test]
    fn the_indicator_goes_to_the_next_by_the_right_button() {
        let mut d = Desk::new();
        d.t.bar_is(Some(mode_alone(Rect::at(10, 10, 20, 20))));
        let click = |d: &mut Desk, button| {
            for down in [true, false] { d.q.push_back(Input::Button { down, button, x: 12, y: 12, clicks: 1, touch: false }); d.t.queued(); }
            while d.t.on_overlay(&mut d.q, None, false, d.now).is_some() {}
            assert!(d.q.is_empty());
            d.t.asks().contains(&Ask::Next)
        };
        assert!(!click(&mut d, RIGHT_BUTTON), "there is no other");
        d.t.set_methods(&methods(2, NextKey::None));
        assert!(click(&mut d, RIGHT_BUTTON) && !click(&mut d, LEFT_BUTTON));
        // The host's input method has nothing to switch here.
        d.t.set_engine(false, &mut d.q);
        assert_eq!(d.t.mode(), Some(UNNAMED), "an engine that is starting");
        assert!(!click(&mut d, LEFT_BUTTON) && click(&mut d, RIGHT_BUTTON), "a click does not pass it over");
        d.t.set_methods(&Methods { engine: false, ..methods(2, NextKey::None) });
        assert_eq!(d.t.mode(), Some(HOST.shown()));
        assert!(click(&mut d, LEFT_BUTTON));
        d.t.set_methods(&methods(1, NextKey::None));
        assert_eq!(d.t.mode(), None);
    }

    #[test]
    fn a_taken_key_shows_the_composition_and_no_key() {
        let mut d = Desk::new();
        d.type_in(press('k'));
        assert_eq!(d.took(), [], "all waits");
        let asked = d.field(takes(Some(InputType::Text)));
        assert!(matches!(asked[..], [Request::Focus { field: Some(Field::Text), .. }, Request::Key { key: Key { ch: 0x6B, .. }, .. }]), "{asked:?}");
        d.answer(composes("k"));
        assert_eq!(d.took(), [shows("k")], "neither the key, its text nor its release");
        // The same field is not told again.
        d.type_in(press('a'));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Key { .. }]));
        let parts = vec![Segment { chars: 1, kind: Kind::Converted }, Segment { chars: 2, kind: Kind::Selected }];
        d.answer(Answer { taken: true, composition: Composition { text: "かきく".into(), cursor: 3, segments: parts }, ..Default::default() });
        assert_eq!(d.took(), [Input::Compose { text: "かきく".into(), start: 1, length: 2, detail: Box::default() }]);
        d.type_in(named(Scancode::Return, sdl3::keyboard::Keycode::Return));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Key { key: Key { vk, .. }, .. }] if u32::from(vk) == VK_NEWLINE));
        d.answer(Answer { taken: true, commit: "か".into(), ..Default::default() });
        assert_eq!(d.took(), [Input::Text("か".into())], "a commit ends the composition by itself");
    }

    #[test]
    fn a_key_passed_on_comes_behind_the_commit_and_before_what_waited() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        let click = Input::Button { down: true, button: 1, clicks: 1, x: 5, y: 6, touch: false };
        d.type_in(press('x').into_iter().chain([click.clone()]).chain(press('y')));
        d.field(takes(Some(InputType::Text)));
        d.answer(Answer { commit: "か".into(), ..Default::default() });
        let [down, text, up] = press('x');
        assert_eq!(d.took(), [Input::Text("か".into()), down, text, up, click]);
        assert!(d.t.waits(), "the next key is asked about");
    }

    #[test]
    fn a_password_and_a_window_without_text_ask_no_engine() {
        for kind in [Some(InputType::Password), None] {
            let mut d = Desk::new();
            d.type_in(press('p'));
            assert_eq!(d.field(takes(kind)), [], "{kind:?}");
            assert_eq!(d.took(), press('p'));
        }
        // From a field with a composition: its engine hears only that no
        // text field has the focus.
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.type_in(press('p'));
        let asked = d.field(takes(Some(InputType::Password)));
        assert!(matches!(asked[..], [Request::Focus { field: None, .. }]), "{asked:?}");
        assert_eq!(d.took()[0], shows(""));
    }

    fn ctrl_space(repeat: bool) -> Input {
        Input::Key { down: true, scancode: Scancode::Space as i32, keycode: sdl3::keyboard::Keycode::Space as u32,
                     mods: sdl3::keyboard::Mod::LCTRLMOD.bits(), repeat }
    }
    fn space_up() -> Input {
        Input::Key { down: false, scancode: Scancode::Space as i32, keycode: sdl3::keyboard::Keycode::Space as u32, mods: 0, repeat: false }
    }

    #[test]
    fn ctrl_space_switches_the_engine_off_and_on() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.type_in([ctrl_space(false), ctrl_space(true), space_up()]);
        let asked = d.field(takes(Some(InputType::Text)));
        assert!(matches!(asked[..], [Request::Focus { field: None, .. }]), "{asked:?}");
        assert_eq!(d.took(), [Input::Text("k".into())], "what was composed is typed; the switch reaches no program");
        d.type_in(press('a'));
        assert!(!d.t.waits(), "nobody is asked while it is off");
        assert_eq!(d.took(), press('a'));
        d.type_in([ctrl_space(false), space_up()]);
        d.field(takes(Some(InputType::Text)));
        d.type_in(press('k'));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Focus { field: Some(_), .. }, Request::Key { .. }]));
    }

    #[test]
    fn ctrl_space_is_a_key_like_others_where_no_text_is_taken() {
        for kind in [None, Some(InputType::Password), Some(InputType::Digits)] {
            let mut d = Desk::new();
            d.type_in([ctrl_space(false), space_up()]);
            assert_eq!(d.field(takes(kind)), []);
            assert_eq!(d.took(), [ctrl_space(false), space_up()], "{kind:?}");
            d.type_in(press('k'));
            assert!(d.t.waits(), "still on");
        }
    }

    #[test]
    fn a_window_that_reads_single_keys_is_switched_on_by_hand() {
        let raw = takes(Some(InputType::Raw));
        let mut d = Desk::new();
        d.type_in(press('q'));
        assert_eq!(d.field(raw), []);
        assert_eq!(d.took(), press('q'));
        d.type_in([ctrl_space(false), space_up()]);
        d.field(raw);
        d.type_in(press('k'));
        assert!(matches!(d.field(raw)[..], [Request::Focus { .. }, Request::Key { .. }]));
        d.answer(composes("k"));
        d.took();
        // That window alone, and text windows as before.
        d.type_in(press('q'));
        assert!(matches!(d.field(FieldAnswer { window: WINDOW + 1, ..raw })[..], [Request::Focus { field: None, .. }]));
        d.took();
        d.type_in(press('k'));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Focus { field: Some(_), .. }, Request::Key { .. }]));
    }

    /// A desktop whose engine offers three candidates, listed at (100, 100),
    /// the second of which cannot be chosen.
    fn offering() -> Desk {
        let mut d = Desk::new();
        d.type_in(press('k'));
        d.field(takes(Some(InputType::Text)));
        d.answer(Answer { candidates: ["a", "b", "c"].map(String::from).into(), selected: 1, ..composes("k") });
        let o = d.t.offer().expect("they are listed");
        assert_eq!((o.slot, o.selected, o.codepage, o.candidates.len()), (PROGRAM, 1, 1208, 3));
        let row = |i: i32| (Rect::at(100, 100 + 10 * i, 50, 10), i as u16);
        d.t.placed(Some(Place { area: Rect::at(99, 99, 52, 32), rows: vec![row(0), row(2)] }));
        d.took();
        d
    }
    fn button(down: bool, button: u8, x: i32, y: i32) -> Input { Input::Button { down, button, clicks: 1, x, y, touch: false } }
    /// What the list takes of `inputs`, one at a time.
    fn on_list(d: &mut Desk, held: bool, inputs: &[Input]) -> Vec<bool> {
        inputs.iter().map(|i| {
            d.q.push_back(i.clone());
            d.t.queued();
            let took = d.t.on_overlay(&mut d.q, d.target, held, d.now).is_some();
            d.q.clear();
            took
        }).collect()
    }

    #[test]
    fn a_click_on_a_candidate_chooses_it() {
        let mut d = offering();
        assert_eq!(on_list(&mut d, false, &[button(true, 1, 120, 125)]), [true]);
        assert!(d.t.waits());
        assert_eq!(on_list(&mut d, false, &[button(false, 1, 120, 125)]), [false], "it waits behind the choice");
        let asked = d.field(takes(Some(InputType::Text)));
        assert!(matches!(asked[..], [Request::Choose { index: 2, .. }]), "{asked:?}");
        d.answer(Answer { taken: true, commit: "c".into(), ..Default::default() });
        assert_eq!(d.took(), [Input::Text("c".into())], "no click, no key");
        assert_eq!(d.t.offer(), None);
        assert_eq!(on_list(&mut d, false, &[button(false, 1, 300, 300)]), [true], "the release is the list's");
        assert!(d.t.tally().is_some_and(|(n, ..)| n == 1), "a click is no key");
    }

    #[test]
    fn the_list_takes_the_pointer_over_it_only() {
        let mut d = offering();
        let motion = |x| Input::Motion { x, y: 125, dx: 0, dy: 0, buttons: 0, touch: false };
        let greyed = [button(true, 1, 120, 115), button(false, 1, 120, 115), button(true, 3, 120, 105), button(false, 3, 120, 105)];
        assert_eq!(on_list(&mut d, false, &greyed), [true; 4]);
        assert!(!d.t.waits(), "nothing chosen");
        assert_eq!(on_list(&mut d, false, &[motion(120), motion(300), button(true, 1, 300, 125), button(false, 1, 300, 125)]), [true, false, false, false]);
        assert_eq!(on_list(&mut d, true, &[motion(120), button(false, 1, 120, 125)]), [false, false], "a drag that began elsewhere");
    }

    /// A program that makes input method calls (ADR-0215 stage 4) gets the
    /// parts and the candidates, and the desktop lists them only when it
    /// says so, where it says.
    #[test]
    fn a_program_that_joined_says_whether_the_candidates_are_listed() {
        let mut d = Desk::new();
        d.t.want(PROGRAM, InputWant::Join);
        d.type_in(press('k'));
        d.field(takes(Some(InputType::Text)));
        let parts = vec![Segment { chars: 1, kind: Kind::Selected }];
        let mut a = Answer { candidates: vec!["a".into(), "b".into()], selected: 1, ..composes("k") };
        a.composition.segments = parts;
        d.answer(a);
        let [Input::Compose { detail, .. }] = &d.took()[..] else { panic!("one composition") };
        assert_eq!(detail.parts, [(1, desktop::PART_SELECTED)]);
        let c = detail.candidates.clone().expect("the candidates");
        assert_eq!((c.texts.len(), c.selected, c.page), (2, 1, 9), "nine to a page where the engine says nothing");
        assert_eq!(d.t.offer(), None, "not listed by itself");
        let near = Some(desktop::Area::new(1, 2, 3, 4));
        d.t.want(PROGRAM, InputWant::List { number: c.number.wrapping_add(1), show: true, near });
        d.t.want(PROGRAM + 1, InputWant::List { number: c.number, show: true, near });
        assert_eq!(d.t.offer(), None, "of another list, or another program");
        d.t.want(PROGRAM, InputWant::List { number: c.number, show: true, near });
        assert_eq!(d.t.offer().map(|o| o.near), Some(near));
        d.t.want(PROGRAM, InputWant::List { number: c.number, show: false, near: None });
        assert_eq!(d.t.offer(), None);
    }

    /// What such a program asks for: the composition typed, given up, or a
    /// candidate taken; nothing of what another program composes.
    #[test]
    fn a_program_asks_for_the_end_of_its_composition_or_a_candidate() {
        let ask = |d: &mut Desk, slot, want| {
            d.t.want(slot, want);
            d.t.do_wants(&mut d.q, d.target, d.now);
            d.run();
        };
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        ask(&mut d, PROGRAM + 1, InputWant::Complete);
        assert_eq!(d.took(), [], "another program's");
        ask(&mut d, PROGRAM, InputWant::Complete);
        assert_eq!(d.took(), [Input::Text("k".into())]);
        d.compose('k', "k");
        d.took();
        ask(&mut d, PROGRAM, InputWant::Cancel);
        assert_eq!(d.took(), [shows("")]);
        ask(&mut d, PROGRAM, InputWant::Cancel);
        assert_eq!(d.took(), [], "nothing is composed");

        let mut d = offering();
        let number = d.t.offer.as_ref().expect("the candidates").number;
        ask(&mut d, PROGRAM, InputWant::Choose { number, index: 3 });
        assert!(!d.t.waits(), "there are three");
        ask(&mut d, PROGRAM, InputWant::Choose { number: number.wrapping_sub(1), index: 2 });
        assert!(!d.t.waits(), "of a list that is no more");
        ask(&mut d, PROGRAM, InputWant::Choose { number, index: 2 });
        let asked = d.field(takes(Some(InputType::Text)));
        assert!(matches!(asked[..], [Request::Choose { index: 2, .. }]), "{asked:?}");
    }

    /// A program's own switch for its window counts there alone, and
    /// Ctrl+Space there switches that one, which the program is told.
    #[test]
    fn a_windows_own_switch_counts_there_alone() {
        let own = |on| FieldAnswer { on: Some(on), ..takes(Some(InputType::Text)) };
        let mut d = Desk::new();
        d.type_in(press('k'));
        assert_eq!(d.field(own(false)), []);
        assert_eq!(d.took(), press('k'), "off there");
        d.type_in([ctrl_space(false), space_up()]);
        let id = match d.t.asks().as_slice() { [.., Ask::Field { id, .. }] => *id, other => panic!("{other:?}") };
        d.t.field(PROGRAM, FieldAnswer { id, composing: false, ..own(false) }, &mut d.q, d.now);
        d.run();
        assert!(d.t.asks().contains(&Ask::Switch { slot: PROGRAM, window: WINDOW, on: true }));
        assert_eq!(d.took(), [], "the switch reaches no program as a key");
        assert_eq!(d.t.state(), (true, true, ""), "the session's is as it was");
        d.type_in(press('k'));
        assert!(matches!(d.field(own(true))[..], [Request::Focus { field: Some(_), .. }, Request::Key { .. }]));
    }

    /// The indicator shows the engine's mode, and a click on it switches the
    /// engine as Ctrl+Space does, whatever the program takes or if it hangs.
    #[test]
    fn a_click_on_the_indicator_switches_the_engine() {
        let mut d = Desk::new();
        assert_eq!(d.t.mode(), Some(UNNAMED));
        d.type_in(press('k'));
        d.field(takes(Some(InputType::Text)));
        d.answer(Answer { mode: "あ".into(), ..composes("k") });
        assert_eq!(d.t.mode(), Some("あ"));
        d.t.bar_is(Some(mode_alone(Rect::at(500, 0, 20, 20))));
        d.took();
        let click = |d: &mut Desk| {
            d.type_in([]);
            assert_eq!(on_list(d, false, &[button(true, 1, 505, 5)]), [true]);
        };
        let release = |d: &mut Desk| assert_eq!(on_list(d, false, &[button(false, 1, 505, 5)]), [true]);
        click(&mut d);
        d.field(takes(Some(InputType::Text)));
        assert_eq!(d.took(), [Input::Text("k".into())], "what was composed is typed");
        assert_eq!(d.t.mode(), Some(OFF));
        release(&mut d);
        click(&mut d);
        d.field(takes(None));
        assert_eq!(d.t.mode(), Some("あ"), "with the focus in a list box");
        release(&mut d);
        d.compose('k', "k");
        d.took();
        click(&mut d);
        d.now += FIELD_LIMIT;
        d.t.tick(&mut d.q, d.now);
        assert_eq!(d.t.mode(), Some(OFF), "the program is busy");
        d.run();
        assert_eq!(d.took(), [Input::Text("k".into())], "and gets what was composed when it can");
        release(&mut d);
        d.target = None;
        click(&mut d);
        assert!(!d.t.waits() && d.t.mode() == Some("あ"), "no program at all");
        d.t.set_engine(false, &mut d.q);
        assert_eq!(d.t.mode(), None);
    }

    /// A window that reads single keys shows the engine as off until it is
    /// switched on there; another active window forgets that.
    #[test]
    fn the_indicator_follows_a_window_of_single_keys() {
        let mut d = Desk::new();
        d.type_in(press('k'));
        d.field(takes(Some(InputType::Raw)));
        assert_eq!(d.t.mode(), Some(OFF));
        // Seen as it is before the first key, asked beside all input
        // (review of round fifty-six: it showed the engine's mode).
        d.t.moved(Some(PROGRAM));
        assert_eq!(d.t.mode(), Some(UNNAMED), "not known yet");
        d.took();
        d.type_in([button(true, 1, 5, 5)]);
        assert_eq!(d.took(), [button(true, 1, 5, 5)], "nothing waits for it");
        assert_eq!(d.field(takes(Some(InputType::Raw))), []);
        assert_eq!(d.t.mode(), Some(OFF));
        // Off for text windows, and on by hand here.
        d.t.restore(true, &[(PROGRAM, WINDOW)]);
        assert_eq!(d.t.mode(), Some(UNNAMED));
        d.t.moved(Some(PROGRAM));
        assert_eq!(d.t.mode(), Some(OFF));
        d.field(takes(Some(InputType::Text)));
        assert_eq!(d.t.mode(), Some(OFF));
        assert_eq!(d.t.switches(), (true, vec![(PROGRAM, WINDOW)]));
    }

    /// The question for the indicator takes the place of one a busy program
    /// left unanswered, which it will never answer: its answer frees the
    /// program for the engine again.
    #[test]
    fn a_look_at_a_late_program_ends_its_lateness() {
        let mut d = Desk::new();
        d.type_in(press('k'));
        d.now += FIELD_LIMIT;
        d.t.tick(&mut d.q, d.now);
        d.run();
        d.t.idle();
        d.t.moved(Some(PROGRAM));
        d.field(takes(Some(InputType::Text)));
        d.type_in(press('a'));
        assert!(d.t.waits(), "asked about again");
        // With a key's question under way there is no other.
        d.t.moved(Some(PROGRAM));
        assert_eq!(d.t.asks().len(), 1);
    }

    /// A click made before the list changed under it chooses nothing
    /// (review of round fifty-six).
    #[test]
    fn a_click_on_a_page_that_is_gone_chooses_nothing() {
        let mut d = offering();
        d.type_in(press('k'));
        d.q.push_back(button(true, 1, 120, 105));
        d.t.queued();
        d.field(takes(Some(InputType::Text)));
        let more: Vec<String> = (0..12).map(|i| i.to_string()).collect();
        d.t.answer(d.t.last, Answer { candidates: more, selected: 9, ..composes("k") }, &mut d.q, d.now);
        d.t.placed(Some(Place { area: Rect::at(99, 99, 52, 32), rows: vec![(Rect::at(100, 100, 50, 10), 9)] }));
        // The composition, then the key's release go first.
        while !matches!(d.q.front(), Some(Input::Button { .. })) {
            if d.t.head(&mut d.q, d.target, d.now) == Head::Goes { d.q.pop_front(); d.t.went(); }
        }
        assert!(d.t.on_overlay(&mut d.q, d.target, false, d.now).is_some(), "it is the list's");
        assert!(!d.t.waits(), "and chose nothing");
        assert_eq!(on_list(&mut d, false, &[button(false, 1, 120, 105), button(true, 1, 120, 105)]), [true, true]);
        assert!(d.t.waits(), "one on the new page does");
    }

    /// Every button that went down on the list comes up on it, and one that
    /// went down elsewhere never does (review of round fifty-six).
    #[test]
    fn each_button_comes_up_where_it_went_down() {
        let mut d = offering();
        let both = [button(true, 1, 120, 115), button(true, 3, 120, 115), button(false, 1, 300, 300), button(false, 3, 300, 300)];
        assert_eq!(on_list(&mut d, false, &both), [true; 4]);
        // A release the host lost.
        assert_eq!(on_list(&mut d, false, &[button(true, 1, 120, 115), button(true, 1, 300, 300), button(false, 1, 300, 300)]), [true, false, false]);
    }

    /// A choice made as the program gives the composition up is none.
    #[test]
    fn a_choice_for_what_is_gone_is_dropped() {
        let mut d = offering();
        on_list(&mut d, false, &[button(true, 1, 120, 105)]);
        let asked = d.field(FieldAnswer { composing: false, ..takes(Some(InputType::Text)) });
        assert!(matches!(asked[..], [Request::Focus { field: None, .. }]), "{asked:?}");
        assert!(!d.t.waits() && d.t.offer().is_none());
        let mut d = offering();
        on_list(&mut d, false, &[button(true, 1, 120, 105)]);
        d.now += FIELD_LIMIT;
        d.t.tick(&mut d.q, d.now);
        d.run();
        assert_eq!(d.took(), [nothing()], "a busy program: no key comes of it");
        assert!(d.t.offer().is_none());
    }

    #[test]
    fn a_composition_given_up_in_the_program_is_over_for_the_engine() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.type_in(press('a'));
        let asked = d.field(FieldAnswer { composing: false, ..takes(Some(InputType::Text)) });
        assert!(matches!(asked[..], [Request::Focus { field: None, .. }, Request::Focus { field: Some(Field::Text), .. }, Request::Key { .. }]), "{asked:?}");
        // So is one behind a text of no key.
        d.answer(composes("a"));
        d.type_in([Input::Text("é".into())]);
        assert!(matches!(d.service()[..], [Request::Focus { field: None, .. }]));
    }

    #[test]
    fn an_answer_does_not_reach_another_program() {
        let mut d = Desk::new();
        d.type_in(press('k'));
        d.field(takes(Some(InputType::Text)));
        d.target = Some(PROGRAM + 1);
        d.answer(Answer { commit: "か".into(), ..Default::default() });
        assert_eq!(d.took(), press('k'), "the key goes where it is typed now, the text nowhere");
    }

    #[test]
    fn a_program_that_is_busy_gets_its_keys_as_typed() {
        let mut d = Desk::new();
        d.type_in(press('k').into_iter().chain(press('l')));
        d.now += FIELD_LIMIT - Duration::from_millis(1);
        d.t.tick(&mut d.q, d.now);
        assert!(d.t.waits());
        d.now += Duration::from_millis(1);
        d.t.tick(&mut d.q, d.now);
        d.run();
        assert_eq!(d.took(), [press('k'), press('l')].concat(), "the second key waits no second time");
        // Its answer, late, makes it a program like the others.
        let id = d.t.last;
        d.t.asks();
        // An answer to nothing does not.
        d.t.field(PROGRAM, FieldAnswer { id: id + 1, ..takes(None) }, &mut d.q, d.now);
        d.type_in(press('m'));
        assert!(!d.t.waits());
        d.t.field(PROGRAM, FieldAnswer { id, ..takes(None) }, &mut d.q, d.now);
        d.type_in(press('m'));
        assert!(d.t.waits());
    }

    /// Slow each time, but within each limit: what was typed at once is not
    /// held longer than one key may be.
    #[test]
    fn slow_answers_do_not_add_up() {
        let mut d = Desk::new();
        d.type_in("abcdefgh".chars().flat_map(press));
        let began = d.now;
        while !d.q.is_empty() || d.t.waits() {
            d.field(takes(Some(InputType::Text)));
            d.now += Duration::from_millis(900);
            d.t.tick(&mut d.q, d.now);
            d.run();
            if d.t.waits() { d.answer(Answer::default()); }
        }
        assert!(d.now - began <= WAIT_LIMIT + Duration::from_millis(900), "{:?}", d.now - began);
        assert_eq!(d.took(), "abcdefgh".chars().flat_map(press).collect::<Vec<_>>());
    }

    /// A key held down whose repeats the engine takes in part: the program
    /// gets a release if it got a press.
    #[test]
    fn a_release_comes_if_a_press_did() {
        let [down, _, up] = press('b');
        let answers = [Answer { taken: true, ..Default::default() }, Answer::default()];
        for order in [[0, 1], [1, 0]] {
            let mut d = Desk::new();
            for i in order {
                d.type_in([down.clone()]);
                d.field(takes(Some(InputType::Text)));
                d.answer(answers[i].clone());
            }
            d.type_in([up.clone()]);
            assert_eq!(d.took(), [down.clone(), up.clone()], "{order:?}");
        }
    }

    /// A menu hid the composition, and the desktop counted it as over.
    #[test]
    fn a_composition_the_program_still_has_is_ended() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.t.shown = None;
        d.type_in(press('x'));
        d.field(takes(None));
        assert_eq!(d.took(), [&[shows("")][..], &press('x')].concat());
    }

    #[test]
    fn a_silent_service_is_asked_no_more_until_it_answers() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.type_in(press('a'));
        d.field(takes(Some(InputType::Text)));
        let seq = d.t.last;
        d.now += ANSWER_LIMIT;
        d.t.tick(&mut d.q, d.now);
        d.run();
        d.type_in(press('b'));
        assert_eq!(d.took(), [&[shows("")][..], &press('a'), &press('b')].concat());
        d.t.asks();
        d.t.answer(seq, composes("ka"), &mut d.q, d.now);
        d.run();
        assert_eq!(d.took(), [], "too late");
        d.type_in(press('c'));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Focus { field: Some(_), .. }, Request::Key { .. }]));
    }

    #[test]
    fn an_engine_that_goes_leaves_the_keys_as_typed() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.type_in(press('a'));
        d.field(takes(Some(InputType::Text)));
        d.t.set_engine(false, &mut d.q);
        d.run();
        assert_eq!(d.took(), [&[shows("")][..], &press('a')].concat());
        d.type_in(press('b'));
        assert_eq!(d.took(), press('b'), "asked about no more");
        // The next one learns of the field anew, with a question to the
        // program under way or not.
        d.t.set_engine(true, &mut d.q);
        d.type_in(press('c'));
        d.t.set_engine(true, &mut d.q);
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [Request::Focus { field: Some(_), .. }, Request::Key { .. }]));
    }

    #[test]
    fn a_program_that_ends_leaves_nothing_waiting() {
        let mut d = Desk::new();
        d.compose('k', "k");
        d.took();
        d.type_in(press('a'));
        d.target = None;
        d.t.gone(PROGRAM, &mut d.q);
        d.run();
        assert_eq!(d.took(), press('a'), "to whoever is typed into now");
        assert!(!d.t.waits());
    }

    #[test]
    fn modifiers_and_the_desktops_own_keys_are_not_asked_about() {
        use sdl3::keyboard::{Keycode, Mod};
        let mut d = Desk::new();
        let ctrl_esc = Input::Key { down: true, scancode: Scancode::Escape as i32, keycode: Keycode::Escape as u32, mods: Mod::LCTRLMOD.bits(), repeat: false };
        d.type_in(named(Scancode::LShift, Keycode::LShift).into_iter().chain([ctrl_esc]));
        assert_eq!(d.took().len(), 3);
        d.type_in(named(Scancode::F1, Keycode::F1));
        assert!(matches!(d.field(takes(Some(InputType::Text)))[..], [_, Request::Key { key: Key { vk, ch: 0, .. }, .. }] if u32::from(vk) == VK_F1));
        // Two characters at once are none an engine could be asked about.
        d.answer(Answer::default());
        d.took();
        let mut dead = press('e');
        dead[1] = Input::Text("´e".into());
        d.type_in(dead.clone());
        assert_eq!(d.field(takes(Some(InputType::Text))), []);
        assert_eq!(d.took(), dead);
    }
}
