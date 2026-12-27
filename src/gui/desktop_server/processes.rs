// SPDX-License-Identifier: GPL-3.0-or-later

//! The process manager (ADR-0231): the desktop server's own window with the
//! session's processes, by which the user closes one or ends it at once.
//! This is what it shows and how input works it; [`draw`] is how it looks,
//! and the server (`desktop_server.rs`) gets the list from the process
//! keeper (`keeper/`) and carries out what is chosen.
//!
//! It is no window of any program. Its input never leaves the server, and
//! is taken as the host reports it, before anything waits for a program, so
//! it works while every program hangs. No message of a client's reaches it.
//! While it has the keyboard a press outside gives that back, and the press
//! goes where it was meant. What is asked before a process ends begins on
//! *Cancel*.

use std::collections::{HashMap, HashSet};

use sdl3::keyboard::{Mod, Scancode};

use crate::desktop::proto::Input;
use crate::gui::damage::Rect;
use crate::gui::desktop_events::CANCELLED;
use crate::gui::vio_view::{BarHit, ScrollBar};
use crate::keeper::proto::{Kind, Row};
use crate::loader::session_threads::Identity;
use crate::texts::{self, fill, Text};

pub mod draw;
pub mod serve;
use draw::Layout;

/// The rows a turn of the wheel scrolls, and the pels an arrow key moves the
/// window.
const WHEEL_ROWS: i32 = 3;
const MOVE_STEP: i32 = 10;
/// SDL's number of button 1, which alone works the window.
const BUTTON_1: u8 = 1;

/// How a process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// It has left its messages unread for [`super::INPUT_STALL`].
    NotAnswering,
    /// It was told to end.
    Ending,
}

/// A row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub row: Row,
    pub state: State,
    /// How many of the programs above started it, one by another.
    pub depth: usize,
}

/// What the user wants of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Close,
    ForceClose,
    /// With every program it started, and those they did.
    ForceCloseAll,
}

/// What comes of an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It is not for this window.
    Passed,
    /// Taken; the window may look different now.
    Taken,
    /// Ask this process's windows to close, or it to end when it has none.
    Ask(Identity),
    /// Ask this process itself to end: the Shell, whose windows are not it.
    AskToEnd(Identity),
    /// End these at once.
    End(Vec<Identity>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus { List, Close, ForceClose }

/// A sentence of the question, with what is filled in. Its text is asked for
/// as it is drawn: the session's language may change while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    text: Text,
    values: Vec<(&'static str, String)>,
}

impl Line {
    fn new(text: Text, values: &[(&'static str, &dyn std::fmt::Display)]) -> Line {
        Line { text, values: values.iter().map(|(name, v)| (*name, v.to_string())).collect() }
    }

    /// The sentence, its text as `shown` gives it.
    fn told(&self, shown: impl Fn(Text) -> &'static str) -> String {
        let values: Vec<(&str, &dyn std::fmt::Display)> = self.values.iter().map(|(name, v)| (*name, v as _)).collect();
        fill(shown(self.text), &values)
    }

    pub fn shown(&self) -> String { self.told(Text::shown) }
}

/// The question before a process ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub target: Identity,
    pub text: Vec<Line>,
    /// Its buttons, *Cancel* (`None`) the last.
    pub buttons: Vec<(Text, Option<Act>)>,
    pub focus: usize,
}

/// What the pointer or the keyboard is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// A button of the window or of the question, and whether the pointer is
    /// over it.
    Button(usize, bool),
    CloseBox(bool),
    /// The title bar: where in the window.
    Title(i32, i32),
    /// The scroll bar's thumb: where in it.
    Thumb(i32),
    Nothing,
}

/// The window while it is open.
pub struct Window {
    /// Its top left corner.
    at: (i32, i32),
    screen: (i32, i32),
    rows: Vec<Shown>,
    /// The keeper has not said anything yet, or there is none.
    pub note: Option<Text>,
    shell: Option<Identity>,
    /// None once the one selected has ended, until the user chooses again:
    /// a button must not end another in its place.
    selected: Option<Identity>,
    /// Where in the list the selection is, or was.
    place: usize,
    top: usize,
    focus: Focus,
    /// Whether the keys come here.
    active: bool,
    question: Option<Question>,
    held: Held,
    /// Alt+F7: the arrow keys move it, from where.
    moving: Option<(i32, i32)>,
}

/// The process manager, open or not.
#[derive(Default)]
pub struct Manager {
    window: Option<Window>,
    /// Keys and buttons (a bit each) that went down here and are to come up
    /// here, and buttons pressed elsewhere.
    keys: HashSet<i32>,
    /// The key that went down last, here or elsewhere: what it types goes
    /// where it does.
    last_key: Option<i32>,
    buttons: u32,
    elsewhere: u32,
    /// It is to be drawn again.
    pub dirty: bool,
}

/// Whether the key of `scancode` moves the selection or the window.
fn moves(scancode: i32) -> bool {
    use Scancode::*;
    [Up, Down, Left, Right, PageUp, PageDown].iter().any(|&k| k as i32 == scancode)
}

fn bit(button: u8) -> u32 { 1u32.checked_shl(u32::from(button)).unwrap_or(0) }

/// Whether `scancode` with `mods` is Ctrl+Shift+Esc, which opens it.
pub fn is_key(scancode: i32, mods: u16) -> bool {
    let mods = Mod::from_bits_truncate(mods);
    let any = |a, b| mods.intersects(a | b);
    scancode == Scancode::Escape as i32 && any(Mod::LCTRLMOD, Mod::RCTRLMOD) && any(Mod::LSHIFTMOD, Mod::RSHIFTMOD)
        && !any(Mod::LALTMOD, Mod::RALTMOD)
}

impl Manager {
    pub fn window(&self) -> Option<&Window> { self.window.as_ref() }
    pub fn window_mut(&mut self) -> Option<&mut Window> { self.window.as_mut() }

    /// Show it, with the keyboard: true if it was not open.
    pub fn show(&mut self, screen: (i32, i32)) -> bool {
        self.dirty = true;
        if let Some(w) = &mut self.window {
            // What is typed next may have been meant for another window.
            if !w.active { (w.active, w.question, w.held, w.focus) = (true, None, Held::Nothing, Focus::List); }
            return false;
        }
        self.window = Some(Window::new(screen));
        true
    }

    /// The key of `scancode` went down here.
    pub fn took_key(&mut self, scancode: i32) { self.keys.insert(scancode); }

    /// Whether Ctrl or Shift went down here.
    pub fn has_chord(&self) -> bool {
        use Scancode::*;
        [LCtrl, RCtrl, LShift, RShift].iter().any(|&k| self.keys.contains(&(k as i32)))
    }

    /// Whether it gets what is typed.
    pub fn is_active(&self) -> bool { self.window.as_ref().is_some_and(|w| w.active) }

    /// Whether the pointer at `(x, y)` is with it, over it or held by it.
    pub fn has_pointer(&self, x: i32, y: i32) -> bool {
        self.elsewhere == 0 && self.window.as_ref().is_some_and(|w| self.buttons != 0 || w.contains(x, y))
    }

    /// `input` as the host reported it: whether this takes it, and what
    /// comes of that. The key that opens it is the server's to see.
    pub fn input(&mut self, input: &Input) -> Outcome {
        if let Input::Key { down: true, scancode, .. } = *input { self.last_key = Some(scancode); }
        match *input {
            Input::Text(_) if self.last_key.is_some_and(|k| self.keys.contains(&k)) => return Outcome::Taken,
            // What went down here comes up here, though it has closed.
            Input::Key { down: false, scancode, .. } => return if self.keys.remove(&scancode) { Outcome::Taken } else { Outcome::Passed },
            Input::Button { down: false, button, clicks, x, y, touch } if self.buttons & bit(button) != 0 => {
                self.buttons &= !bit(button);
                // The host took the finger: it presses nothing.
                if touch && clicks == CANCELLED && let Some(w) = &mut self.window { (w.held, self.dirty) = (Held::Nothing, true); }
                return match &mut self.window { Some(_) if button == BUTTON_1 => self.act(|w| w.release(x, y)), _ => Outcome::Taken };
            }
            Input::Button { down: false, button, .. } => { self.elsewhere &= !bit(button); return Outcome::Passed; }
            // Held down, a key stays where it was pressed.
            Input::Key { repeat: true, scancode, .. } if !self.keys.contains(&scancode) => return Outcome::Passed,
            Input::Key { repeat: true, .. } if !self.is_active() => return Outcome::Taken,
            _ => {}
        }
        let Some(w) = &mut self.window else {
            if let Input::Button { button, .. } = input { self.elsewhere |= bit(*button); }
            return Outcome::Passed;
        };
        match input {
            Input::Key { scancode, keycode, mods, repeat, .. } if w.active => {
                self.keys.insert(*scancode);
                // Held down, a key goes on moving, and chooses nothing.
                if *repeat && !moves(*scancode) { return Outcome::Taken; }
                let (scancode, keycode, mods) = (*scancode, *keycode, Mod::from_bits_truncate(*mods));
                self.act(|w| w.key(scancode, keycode, mods))
            }
            Input::Text(_) | Input::Compose { .. } if w.active => Outcome::Taken,
            Input::Button { button, x, y, .. } => {
                if self.buttons != 0 || (self.elsewhere == 0 && w.contains(*x, *y)) {
                    self.buttons |= bit(*button);
                    (w.active, self.dirty) = (true, true);
                    if *button == BUTTON_1 { w.press(*x, *y); }
                    return Outcome::Taken;
                }
                self.elsewhere |= bit(*button);
                self.dirty |= w.active;
                w.leave();
                Outcome::Passed
            }
            Input::Motion { x, y, .. } if self.has_pointer(*x, *y) => {
                if self.buttons & bit(BUTTON_1) != 0 && let Some(w) = &mut self.window { w.motion(*x, *y); self.dirty = true; }
                Outcome::Taken
            }
            Input::Wheel { x, y, steps, touch, .. } if self.has_pointer(*x, *y) => {
                let rows = steps.saturating_mul(if *touch { 1 } else { WHEEL_ROWS });
                self.act(|w| { if w.question.is_none() { w.scroll_to(w.top as i32 - rows); } Step::Stay })
            }
            // Files are for a program.
            Input::Drop { x, y, .. } if self.has_pointer(*x, *y) => Outcome::Taken,
            _ => Outcome::Passed,
        }
    }

    /// Whether its window lies at point `(x, y)` of the screen.
    pub fn is_at(&self, x: i32, y: i32) -> bool { self.window.as_ref().is_some_and(|w| w.contains(x, y)) }

    fn act(&mut self, what: impl FnOnce(&mut Window) -> Step) -> Outcome {
        let Some(w) = &mut self.window else { return Outcome::Taken };
        self.dirty = true;
        match what(w) {
            Step::Stay => Outcome::Taken,
            Step::Shut => { self.window = None; Outcome::Taken }
            Step::Do(Outcome::End(who)) if who.is_empty() => Outcome::Taken,
            Step::Do(outcome) => outcome,
        }
    }
}

/// What an input does to the window.
enum Step { Stay, Shut, Do(Outcome) }

impl Window {
    fn new(screen: (i32, i32)) -> Window {
        let mut w = Window { at: (0, 0), screen, rows: Vec::new(), note: Some(texts::PROCESSES_LOOKING), shell: None, selected: None, place: 0, top: 0, focus: Focus::List,
                             active: true, question: None, held: Held::Nothing, moving: None };
        let (cx, cy) = w.layout().size;
        w.at = ((screen.0 - cx) / 2, (screen.1 - cy) / 2);
        w.keep_on_screen();
        w
    }

    pub fn layout(&self) -> Layout { Layout::new(self.screen) }

    /// The desktop has another size.
    pub fn resized(&mut self, screen: (i32, i32)) {
        self.screen = screen;
        self.keep_on_screen();
        self.scroll_to(self.top as i32);
    }

    /// The whole of it stays on the desktop.
    fn keep_on_screen(&mut self) {
        let (cx, cy) = self.layout().size;
        self.at = (self.at.0.min(self.screen.0 - cx).max(0), self.at.1.min(self.screen.1 - cy).max(0));
    }

    /// Where it is, and its question.
    pub fn area(&self) -> Rect { let (cx, cy) = self.layout().size; Rect::at(self.at.0, self.at.1, cx, cy) }
    pub fn question_area(&self) -> Option<Rect> {
        let (cx, cy) = draw::question_size(self.question.as_ref()?, self.screen);
        let a = self.area();
        let (x, y) = (a.x0 + (a.width() - cx) / 2, a.y0 + (a.height() - cy) / 2);
        Some(Rect::at(x.min(self.screen.0 - cx).max(0), y.min(self.screen.1 - cy).max(0), cx, cy))
    }

    /// The one with a close button to press: the question, if there is one.
    fn front(&self) -> Rect { self.question_area().unwrap_or_else(|| self.area()) }

    fn contains(&self, x: i32, y: i32) -> bool {
        self.area().contains_point(x, y) || self.question_area().is_some_and(|r| r.contains_point(x, y))
    }

    /// The program typed into has the keys again.
    fn leave(&mut self) {
        self.active = false;
        if let Some(from) = self.moving.take() { self.at = from; }
    }

    /// The list as it is now. The one selected stays so; after it has ended
    /// none is, and at first the first.
    /// `shell`: the process whose Task Bar is the session's.
    pub fn set_rows(&mut self, rows: Vec<Row>, shell: Option<Identity>, state: impl Fn(&Row) -> State) {
        self.shell = shell;
        let first = self.rows.is_empty() && self.selected.is_none();
        self.note = None;
        self.rows = arranged(rows).into_iter().map(|(row, depth)| { let state = state(&row); Shown { row, state, depth } }).collect();
        if first { self.select(0); }
        match self.index() {
            Some(i) => self.place = i,
            None => {
                self.selected = None;
                self.place = self.place.min(self.rows.len().saturating_sub(1));
                if self.question.is_none() && matches!(self.held, Held::Button(..)) { self.held = Held::Nothing; }
            }
        }
        self.scroll_to(self.top as i32);
        // What the question is about has ended by itself.
        if self.question.as_ref().is_some_and(|q| !self.rows.iter().any(|r| r.row.who == q.target)) { self.question = None; self.held = Held::Nothing; }
    }

    fn index(&self) -> Option<usize> { self.rows.iter().position(|r| Some(r.row.who) == self.selected) }

    /// Whether the one selected can be closed.
    fn can_end(&self) -> bool { self.index().is_some_and(|i| self.rows[i].row.kind == Kind::Program) }

    fn scroll_to(&mut self, top: i32) {
        let most = self.rows.len().saturating_sub(self.layout().visible);
        self.top = usize::try_from(top).unwrap_or(0).min(most);
    }

    fn select(&mut self, i: usize) {
        let Some(row) = self.rows.get(i.min(self.rows.len().saturating_sub(1))) else { return };
        self.selected = Some(row.row.who);
        let (i, visible) = (self.index().unwrap_or(0), self.layout().visible);
        self.place = i;
        if i < self.top { self.top = i; } else if i >= self.top + visible { self.top = i + 1 - visible; }
    }

    fn bar(&self) -> Option<ScrollBar> { self.layout().scroll_bar(self.rows.len(), self.top) }

    // ---------- the keyboard ----------

    fn key(&mut self, scancode: i32, keycode: u32, mods: Mod) -> Step {
        let alt = mods.intersects(Mod::LALTMOD | Mod::RALTMOD);
        let shift = mods.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
        let is = |s: Scancode| scancode == s as i32;
        let letter = char::from_u32(keycode).filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase());
        if self.moving.is_some() { self.move_key(scancode); return Step::Stay; }
        if alt && is(Scancode::F4) {
            if self.question.take().is_some() { return Step::Stay; }
            return Step::Shut;
        }
        if alt && is(Scancode::F7) { self.moving = Some(self.at); return Step::Stay; }
        if self.question.is_some() { return self.question_key(scancode, letter, shift); }
        if alt {
            return match letter { Some('c') => self.choose(Act::Close), Some('f') => self.choose(Act::ForceClose), _ => Step::Stay };
        }
        // From where the selection was, the keys choose again.
        let i = self.place;
        let next = if self.selected.is_some() { i + 1 } else { i };
        let page = self.layout().visible.saturating_sub(1).max(1);
        match () {
            _ if is(Scancode::Escape) => return Step::Shut,
            _ if is(Scancode::Tab) => {
                let order = [Focus::List, Focus::Close, Focus::ForceClose];
                let at = order.iter().position(|f| *f == self.focus).unwrap_or(0);
                self.focus = order[(at + if shift { 2 } else { 1 }) % 3];
            }
            _ if is(Scancode::Return) || is(Scancode::KpEnter) || is(Scancode::Space) => return match self.focus {
                Focus::List => Step::Stay,
                Focus::Close => self.choose(Act::Close),
                Focus::ForceClose => self.choose(Act::ForceClose),
            },
            _ if is(Scancode::Left) && self.focus == Focus::ForceClose => self.focus = Focus::Close,
            _ if is(Scancode::Right) && self.focus == Focus::Close => self.focus = Focus::ForceClose,
            _ if is(Scancode::Up) => self.select(i.saturating_sub(1)),
            _ if is(Scancode::Down) => self.select(next),
            _ if is(Scancode::PageUp) => self.select(i.saturating_sub(page)),
            _ if is(Scancode::PageDown) => self.select(i + page),
            _ if is(Scancode::Home) => self.select(0),
            _ if is(Scancode::End) => self.select(usize::MAX),
            _ => if let Some(c) = letter && !mods.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) {
                // The next that begins so.
                let begins = |k: &usize| self.rows[*k].row.name.chars().next().is_some_and(|n| n.to_ascii_lowercase() == c);
                if let Some(k) = (i + 1..self.rows.len()).chain(0..self.rows.len().min(i + 1)).find(begins) { self.select(k); }
            },
        }
        Step::Stay
    }

    fn move_key(&mut self, scancode: i32) {
        let is = |s: Scancode| scancode == s as i32;
        let (dx, dy) = match () {
            _ if is(Scancode::Left) => (-MOVE_STEP, 0),
            _ if is(Scancode::Right) => (MOVE_STEP, 0),
            _ if is(Scancode::Up) => (0, -MOVE_STEP),
            _ if is(Scancode::Down) => (0, MOVE_STEP),
            _ if is(Scancode::Return) || is(Scancode::KpEnter) => { self.moving = None; return; }
            _ if is(Scancode::Escape) => { if let Some(from) = self.moving.take() { self.at = from; } return; }
            _ => return,
        };
        self.at = (self.at.0 + dx, self.at.1 + dy);
        self.keep_on_screen();
    }

    fn question_key(&mut self, scancode: i32, letter: Option<char>, shift: bool) -> Step {
        let is = |s: Scancode| scancode == s as i32;
        let Some(q) = &mut self.question else { return Step::Stay };
        let n = q.buttons.len();
        match () {
            _ if is(Scancode::Escape) => self.question = None,
            _ if is(Scancode::Return) || is(Scancode::KpEnter) || is(Scancode::Space) => return self.answer(self.question.as_ref().map_or(0, |q| q.focus)),
            _ if (is(Scancode::Tab) && !shift) || is(Scancode::Right) || is(Scancode::Down) => q.focus = (q.focus + 1) % n,
            _ if is(Scancode::Tab) || is(Scancode::Left) || is(Scancode::Up) => q.focus = (q.focus + n - 1) % n,
            _ => if let Some(k) = letter.and_then(|c| q.buttons.iter().position(|(label, _)| draw::mnemonic(label.shown()) == Some(c))) { return self.answer(k); },
        }
        Step::Stay
    }

    // ---------- the pointer ----------

    fn press(&mut self, x: i32, y: i32) {
        self.moving = None;
        self.held = Held::Nothing;
        let asked = self.question_area();
        if let Some(q) = &mut self.question {
            // The window waits for the answer.
            if let Some(k) = asked.and_then(|a| draw::question_buttons(q, a).iter().position(|r| r.contains_point(x, y))) {
                q.focus = k;
                self.held = Held::Button(k, true);
            } else if draw::close_box(self.front()).contains_point(x, y) {
                self.held = Held::CloseBox(true);
            }
            return;
        }
        let area = self.area();
        if draw::close_box(area).contains_point(x, y) { self.held = Held::CloseBox(true); return; }
        if y < area.y0 + draw::title_h() { self.held = Held::Title(x - area.x0, y - area.y0); return; }
        let l = self.layout();
        let (x, y) = (x - area.x0, y - area.y0);
        if let Some(k) = l.buttons.iter().position(|r| r.contains_point(x, y)) {
            if self.can_end() {
                self.focus = [Focus::Close, Focus::ForceClose][k];
                self.held = Held::Button(k, true);
            }
        } else if let Some((bar, hit)) = self.bar().and_then(|b| Some((b, b.hit(x, y)?))) {
            match hit {
                BarHit::Thumb { offset } => self.held = Held::Thumb(offset),
                hit => self.scroll_to(bar.scrolled(hit)),
            }
        } else if let Some(k) = (0..l.visible).find(|&k| l.row(k).contains_point(x, y)) {
            self.focus = Focus::List;
            if self.top + k < self.rows.len() { self.select(self.top + k); }
        }
    }

    fn motion(&mut self, x: i32, y: i32) {
        let area = self.area();
        match self.held {
            Held::Button(k, _) => self.held = Held::Button(k, self.button(k).is_some_and(|r| r.contains_point(x, y))),
            Held::CloseBox(_) => self.held = Held::CloseBox(draw::close_box(self.front()).contains_point(x, y)),
            Held::Title(dx, dy) => { self.at = (x - dx, y - dy); self.keep_on_screen(); }
            Held::Thumb(offset) => if let Some(b) = self.bar() { self.scroll_to(b.pos_for_thumb(y - area.y0 - b.start() - offset)); },
            Held::Nothing => {}
        }
    }

    /// Button `k` on the desktop: the question's while there is one.
    fn button(&self, k: usize) -> Option<Rect> {
        if let (Some(q), Some(area)) = (&self.question, self.question_area()) { return draw::question_buttons(q, area).get(k).copied(); }
        self.layout().buttons.get(k).map(|r| r.offset(self.at.0, self.at.1))
    }

    fn release(&mut self, x: i32, y: i32) -> Step {
        self.motion(x, y);
        match std::mem::replace(&mut self.held, Held::Nothing) {
            Held::Button(k, true) if self.question.is_some() => self.answer(k),
            Held::Button(k, true) => self.choose([Act::Close, Act::ForceClose][k]),
            // The question's cancels it.
            Held::CloseBox(true) => if self.question.take().is_some() { Step::Stay } else { Step::Shut },
            _ => Step::Stay,
        }
    }

    // ---------- ending one ----------

    /// The user chose `act` for the one selected: done, or asked about.
    fn choose(&mut self, act: Act) -> Step {
        let Some(at) = self.index().filter(|_| self.can_end()) else { return Step::Stay };
        let row = &self.rows[at].row;
        let shell = Some(row.who) == self.shell || is_shell(row);
        if act == Act::Close && !shell { return Step::Do(Outcome::Ask(row.who)); }
        let (alone, all) = (self.ended_with(row.who, false).len(), self.ended_with(row.who, true).len());
        let name = &row.name;
        let mut text = vec![Line::new(if act == Act::Close { texts::PROCESSES_CLOSE_IT } else { texts::PROCESSES_FORCE_IT }, &[("program", name)])];
        if alone > 1 { text.push(Line::new(texts::PROCESSES_WHOLE_PACKAGE, &[("count", &alone)])); }
        if act != Act::Close {
            text.push(Line::new(texts::PROCESSES_UNSAVED, &[]));
            match all - alone { 0 => {} 1 => text.push(Line::new(texts::PROCESSES_STARTED_ONE, &[])), n => text.push(Line::new(texts::PROCESSES_STARTED, &[("count", &n)])) }
        }
        if shell {
            text.push(Line::new(texts::PROCESSES_SHELL, &[]));
            text.push(Line::new(texts::PROCESSES_SHELL_ENDS, &[]));
        }
        let mut buttons = match act {
            Act::Close => vec![(texts::CLOSE, Some(Act::Close))],
            _ => vec![(texts::PROCESSES_FORCE_CLOSE, Some(Act::ForceClose))],
        };
        if act != Act::Close && all > alone { buttons.push((texts::PROCESSES_FORCE_CLOSE_ALL, Some(Act::ForceCloseAll))); }
        buttons.push((texts::CANCEL, None));
        self.question = Some(Question { target: row.who, text, focus: buttons.len() - 1, buttons });
        self.held = Held::Nothing;
        Step::Stay
    }

    fn answer(&mut self, k: usize) -> Step {
        let Some(q) = self.question.take() else { return Step::Stay };
        match q.buttons.get(k).and_then(|b| b.1) {
            None => Step::Stay,
            Some(Act::Close) => Step::Do(Outcome::AskToEnd(q.target)),
            Some(act) => Step::Do(Outcome::End(self.ended_with(q.target, act == Act::ForceCloseAll))),
        }
    }

    /// The programs that end with `who`: with `started` all that it or any
    /// of them started, and of a package always the whole run. What
    /// Warpine's own processes started, they did for others too.
    fn ended_with(&self, who: Identity, started: bool) -> Vec<Identity> {
        let Some(target) = self.rows.iter().map(|r| &r.row).find(|r| r.who == who) else { return Vec::new() };
        let mut runs: HashSet<u64> = HashSet::from([target.run]);
        let mut ends: HashSet<u32> = HashSet::from([who.pid]);
        loop {
            // 0 is no package's.
            let goes = |r: &Row| (r.run != 0 && runs.contains(&r.run)) || (started && ends.contains(&r.parent));
            let more: Vec<(u32, u64)> = self.rows.iter().map(|r| &r.row).filter(|r| r.kind == Kind::Program && !ends.contains(&r.who.pid) && goes(r)).map(|r| (r.who.pid, r.run)).collect();
            if more.is_empty() { break; }
            ends.extend(more.iter().map(|m| m.0));
            runs.extend(more.iter().map(|m| m.1));
        }
        self.rows.iter().map(|r| &r.row).filter(|r| r.kind == Kind::Program && ends.contains(&r.who.pid)).map(|r| r.who).collect()
    }
}

/// The program that is the session's desktop (ADR-0192), its Task Bar
/// there or not.
fn is_shell(row: &Row) -> bool { row.name == "WPSHELL.EXE" && row.package.is_empty() }

/// The programs, each below the one that started it and with how many are
/// above it, then Warpine's own processes.
fn arranged(rows: Vec<Row>) -> Vec<(Row, usize)> {
    let (programs, services): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|r| r.kind == Kind::Program);
    let is_program: HashSet<u32> = programs.iter().map(|r| r.who.pid).collect();
    // Not by way of a process of Warpine's own: whichever program came first
    // started that, for all.
    let starter = |row: &Row| is_program.contains(&row.parent).then_some(row.parent);
    let mut below: HashMap<Option<u32>, Vec<Row>> = HashMap::new();
    for row in programs { below.entry(starter(&row)).or_default().push(row); }
    let mut out = Vec::new();
    let mut next: Vec<(Row, usize)> = below.remove(&None).unwrap_or_default().into_iter().rev().map(|r| (r, 0)).collect();
    while let Some((row, depth)) = next.pop() {
        next.extend(below.remove(&Some(row.who.pid)).unwrap_or_default().into_iter().rev().map(|r| (r, depth + 1)));
        out.push((row, depth));
    }
    // Process IDs are used again, so two may seem to have started each other.
    let mut left: Vec<Row> = below.into_values().flatten().collect();
    left.sort_by_key(|r| r.who.pid);
    out.extend(left.into_iter().chain(services).map(|r| (r, 0)));
    out
}

#[cfg(test)]
mod tests;
