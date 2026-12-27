// SPDX-License-Identifier: GPL-3.0-or-later

//! The on-screen keyboard (ADR-0215 stage 7), a panel along the desktop's
//! lower edge for whoever has no keyboard: when it opens, where its keys
//! are, and what they type. It is no window of any program. What it types is
//! input like a keyboard's, so the input method and the programs need not
//! know of it.
//!
//! **It opens by touch:** a finger's tap in a window that takes text. It
//! closes with its own key, when the focus goes to a window that takes no
//! text, and when somebody types on a real keyboard.
//!
//! **Its keys** are those of the session's keyboard layout (ADR-0139), in
//! their places, and digits alone where only digits are taken. An engine's
//! labels for them (`あ`, `ㄅ`) are drawn beside the letters. Shift, Ctrl, Alt
//! and AltGr hold for one key; Shift tapped twice stays.
//!
//! **The desktop moves up** as far as the text cursor needs to stay in view
//! ([`Panel::follow`]). No program is told, and no window is moved. Neither
//! that nor the panel comes under a finger that may tap a second time.
//!
//! The panel is in coordinates of the screen, as the user sees it; programs
//! and all else the server has are in those of the desktop, which lie
//! [`Panel::pan`] lower.
//!
//! How it looks and all of its behaviour are Warpine's own (unverified).

use std::time::{Duration, Instant};

use super::overlays::Picture;
use super::typing::LEFT_BUTTON;
use crate::desktop::proto::{Area, Input, InputType, SHADOW_NONE};
use crate::gui::canvas::Canvas;
use crate::gui::damage::Rect;
use crate::gui::desktop_events::CANCELLED;
use crate::gui::font::{self, FontSpec};
use crate::gui::gui_script::{self, key_for_char, Key, Mods};
use crate::gui::popup_menu::MenuColors;
use crate::gui::touch::{Finger, Phase, DOUBLE_TAP_TIME, SLOP};
use crate::loader::kbd_layout::{Layout, KBDSTF_RIGHTALT};
use crate::loader::key_codes::KBDSTF_LEFTSHIFT;

/// When it opens (`input.screen-keyboard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Opens {
    #[default]
    ByTouch,
    /// Wherever text is taken, for a pointer that is no finger.
    Always,
    Never,
}

/// The setting's variable, and its values.
pub const ENV: &str = "WARPINE_SCREEN_KEYBOARD";

impl Opens {
    pub fn from_env() -> Opens { Opens::named(&std::env::var(ENV).unwrap_or_default()) }

    fn named(name: &str) -> Opens {
        match name {
            "on" => Opens::Always,
            "off" => Opens::Never,
            _ => Opens::ByTouch,
        }
    }
}

/// Which keys it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Letters,
    /// With the signs of addresses beside the space bar.
    Address,
    Digits,
}

/// What a key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    /// The layout's key of this scan code.
    Types(u8),
    /// This character, whatever the layout.
    Sign(char),
    Presses(Key),
    Shift,
    Ctrl,
    Alt,
    AltGr,
    /// The function keys in place of the digits, and back.
    Functions,
    /// To the next input method.
    Next,
    Hide,
}

/// The layouts' scan codes, row by row (set 1, as `kbd_layout.rs` has them).
const DIGIT_ROW: [u8; 13] = [0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D];
const UPPER_ROW: [u8; 12] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B];
const HOME_ROW: [u8; 11] = [0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28];
const LOWER_ROW: [u8; 10] = [0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35];
const BACKSLASH: u8 = 0x2B;
const SPACE: u8 = 0x39;
/// The keys only some layouts have: right of the left Shift, and left of
/// the right one (Brazil's).
const BESIDE_SHIFT: u8 = 0x56;
const BRAZILS: u8 = 0x73;

/// A key's usual width, and a row's, in quarters of one.
const KEY_W: i32 = 4;
const ROW_W: i32 = 15 * KEY_W;
const DIGITS_W: i32 = 4 * KEY_W;
/// A row is this part of the desktop's height, within bounds in pels: large
/// enough for a finger, and never most of the desktop.
const ROWS_TO_A_SCREEN: i32 = 16;
const ROW_H: (i32, i32) = (26, 52);
/// The widest a usual key gets.
const MAX_KEY_W: i32 = 80;
/// Around the keys, and between two.
const MARGIN: i32 = 4;
const GAP: i32 = 2;

/// Room kept below the text cursor's line, for the start of a list of
/// candidates.
const BELOW_CURSOR: i32 = 24;

/// A key held repeats, but for those that change others.
const REPEATS_AFTER: Duration = Duration::from_millis(500);
const REPEATS_EVERY: Duration = Duration::from_millis(60);
/// Keys held at once.
const MAX_HELD: usize = 10;

/// Shift, tapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Shift {
    #[default]
    Off,
    Once,
    Stays,
}

/// The keys that change others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Changed { shift: Shift, ctrl: bool, alt: bool, altgr: bool, functions: bool, accent: u16 }

/// Who holds a key: a finger, by its number, or the mouse's button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Finger((u64, u64)),
    Mouse,
}

#[derive(Debug)]
struct Held {
    who: Who,
    /// None: beside the keys, or on one that is spent.
    key: Option<Does>,
    /// What its release sends, and what each repetition does, from when.
    up: Vec<Input>,
    again: Vec<Input>,
    next: Instant,
}

/// What a press or a release makes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Did {
    pub inputs: Vec<Input>,
    /// The user goes to the next input method.
    pub next_method: bool,
}

/// What the focused window takes, as its program said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Takes {
    pub slot: u32,
    pub window: u32,
    pub kind: InputType,
    /// Where that window is on the desktop.
    pub area: Rect,
}

/// All a picture of it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    shape: Shape,
    changed: Changed,
    held: Vec<Does>,
    labels: String,
    several: bool,
    screen: (i32, i32),
}

pub struct Panel {
    opens: Opens,
    layout: &'static Layout,
    open: Option<Shape>,
    /// What it is to be once the fingers rest.
    wanted: Option<Shape>,
    rests: Option<Instant>,
    /// Until when the next tap on its keys may follow the last one.
    typed: Option<Instant>,
    /// The focused window, while it takes text.
    into: Option<Takes>,
    /// Where a finger came down last.
    landed: (i32, i32),
    /// Where a finger tapped, in which program's window, until that says
    /// what it takes.
    tapped: Option<(u32, (i32, i32))>,
    /// The user closed it here (`Opens::Always`).
    unwanted: Option<(u32, u32)>,
    changed: Changed,
    held: Vec<Held>,
    /// The mouse's buttons pressed on it, whose release is not a program's.
    buttons: Vec<u8>,
    pan: i32,
    screen: (i32, i32),
    labels: String,
    several: bool,
    picture: Option<(Look, Picture)>,
    last_id: u32,
}

impl Panel {
    pub fn new(opens: Opens, layout: &'static Layout) -> Panel {
        Panel { opens, layout, open: None, wanted: None, rests: None, typed: None, into: None, landed: (0, 0), tapped: None, unwanted: None, changed: Changed::default(), held: Vec::new(), buttons: Vec::new(), pan: 0,
                screen: (0, 0), labels: String::new(), several: false, picture: None, last_id: 0 }
    }

    /// Whether it is to be told what the focused window takes: with
    /// `fingers` in use, and until it is closed when a mouse goes on.
    pub fn listens(&self, fingers: bool) -> bool {
        match self.opens { Opens::ByTouch => fingers || self.open.is_some() || self.wanted.is_some(), Opens::Always => true, Opens::Never => false }
    }

    /// How far down the desktop the screen's upper edge lies.
    pub fn pan(&self) -> i32 { self.pan }

    /// What of the desktop is in view: all of it but the panel.
    pub fn view(&self, (w, h): (i32, i32)) -> Rect { Rect::at(0, self.pan, w, h - self.area().height().max(self.pan)) }

    /// Where it is on the screen; empty while it is closed.
    pub fn area(&self) -> Rect {
        let Some(shape) = self.open else { return Rect::default() };
        let h = rows(shape) * self.row_h() + 2 * MARGIN;
        Rect::at(0, self.screen.1 - h, self.screen.0, h)
    }

    fn row_h(&self) -> i32 { (self.screen.1 / ROWS_TO_A_SCREEN).clamp(ROW_H.0, ROW_H.1) }

    /// Program `slot` got `input`, at `now`: a finger's tap in one of its
    /// windows opens the keyboard, if it takes text there.
    pub fn saw(&mut self, slot: u32, input: &Input, now: Instant) {
        let Input::Button { down, button: LEFT_BUTTON, clicks, x, y, touch } = *input else { return };
        if down { (self.landed, self.tapped) = ((x, y), None); }
        if !touch {
            // Nor may a mouse's second click hit what came under it.
            if self.opens == Opens::Always { self.rests = Some(now + DOUBLE_TAP_TIME); }
            return;
        }
        // A finger that went elsewhere dragged.
        let tapped = !down && clicks != CANCELLED && x.abs_diff(self.landed.0).max(y.abs_diff(self.landed.1)) <= SLOP as u32;
        if tapped && self.opens != Opens::Never { (self.tapped, self.rests) = (Some((slot, (x, y))), Some(now + DOUBLE_TAP_TIME)); }
    }

    /// Program `slot`, which is typed into, said what its focused window
    /// takes, `None` for no text.
    pub fn takes(&mut self, slot: u32, takes: Option<Takes>) {
        let tapped = self.tapped.take_if(|t| t.0 == slot);
        let Some(t) = takes else { return self.leaves() };
        self.into = takes;
        let shape = match t.kind {
            InputType::Text | InputType::Password | InputType::Raw => Shape::Letters,
            InputType::Address => Shape::Address,
            InputType::Digits => Shape::Digits,
        };
        let here = tapped.is_some_and(|(_, (x, y))| t.area.contains(&Rect::at(x, y, 1, 1)));
        if here || self.unwanted != Some((t.slot, t.window)) { self.unwanted = None; }
        let opens = here || self.opens == Opens::Always && self.unwanted.is_none();
        if self.wanted.is_some() || opens { self.wanted = Some(shape); }
    }

    /// No text is typed any more where it was.
    fn leaves(&mut self) { (self.into, self.wanted, self.unwanted) = (None, None, None); }

    /// Be what is wanted, and have the text cursor's `line` in view, unless
    /// a finger may still tap a second time at `now`, or is down or a window
    /// has the pointer (`busy`): what is touched and dragged stays under it.
    /// Whether the desktop moved.
    pub fn settle(&mut self, line: Option<Rect>, busy: bool, now: Instant) -> bool {
        if self.rests.is_some_and(|at| now < at) { return false; }
        self.rests = None;
        if self.typed.is_some_and(|at| now >= at) { self.typed = None; }
        if busy { return false; }
        let before = self.pan;
        if self.open != self.wanted {
            // Not under the fingers that type: the next tap would be for
            // what lies beneath.
            if self.typed.is_some() || !self.held.is_empty() {
                // (What is held was for the field left.)
                for h in &mut self.held { h.again.clear(); }
                return false;
            }
            self.let_go();
            self.open = self.wanted;
        }
        self.follow(line);
        self.pan != before
    }

    /// Program `slot` is typed into, or none; a tap there waits on for its
    /// word.
    pub fn typed_into(&mut self, slot: Option<u32>) {
        if self.into.is_some_and(|t| Some(t.slot) != slot) { self.leaves(); }
    }

    /// Somebody types on a keyboard.
    pub fn keyboard_used(&mut self) { if self.opens == Opens::ByTouch { self.close(); } }

    fn close(&mut self) {
        (self.open, self.wanted, self.rests, self.typed) = (None, None, None, None);
        self.let_go();
    }

    /// Nobody holds a key any more, as far as the host tells: what the
    /// programs hear of it.
    pub fn forget(&mut self) -> Vec<Input> { std::mem::take(&mut self.held).into_iter().flat_map(|h| h.up).collect() }

    fn let_go(&mut self) {
        self.changed = Changed::default();
        for h in &mut self.held { h.again.clear(); }
    }

    /// Move the desktop no further than it takes to have `line`, the text
    /// cursor's, or else the field in view.
    fn follow(&mut self, line: Option<Rect>) {
        let most = self.area().height();
        let seen = self.screen.1 - most;
        self.pan = match (line.or(self.into.map(|t| t.area)), self.open) {
            (Some(l), Some(_)) => {
                let bottom = l.y1.saturating_add(BELOW_CURSOR).saturating_sub(seen);
                // Its top is in view before its bottom.
                self.pan.max(bottom).min(l.y0.max(0)).clamp(0, most)
            }
            _ => 0,
        };
    }

    /// The engine's labels (`EngineMsg::Hello`).
    pub fn labelled(&mut self, labels: &str) { if self.labels != labels { self.labels = labels.into(); } }

    /// Whether there is another input method.
    pub fn has_several(&mut self, several: bool) { self.several = several; }

    pub fn resized(&mut self, screen: (i32, i32)) { self.screen = screen; }

    fn has(&self, scan: u8) -> bool { self.layout.translate(scan, 0).is_some() }

    fn has_altgr(&self) -> bool {
        DIGIT_ROW.iter().chain(&UPPER_ROW).chain(&HOME_ROW).chain(&LOWER_ROW).chain(&[BACKSLASH, BESIDE_SHIFT, BRAZILS])
            .any(|&s| self.layout.translate(s, KBDSTF_RIGHTALT).is_some_and(|c| c != '\0'))
    }

    /// The rows of keys, each with its width in quarters.
    fn rows(&self, shape: Shape) -> Vec<Vec<(i32, Does)>> {
        use Does::*;
        let keys = |scans: &[u8]| scans.iter().map(|&s| (KEY_W, Types(s))).collect::<Vec<_>>();
        if shape == Shape::Digits {
            let row = |signs: [char; 3], last: Does| signs.map(|c| (KEY_W, Sign(c))).into_iter().chain([(KEY_W, last)]).collect();
            return vec![row(['7', '8', '9'], Presses(Key::Backspace)), row(['4', '5', '6'], Presses(Key::Tab)),
                        row(['1', '2', '3'], Presses(Key::Enter)), row(['-', '0', '.'], Hide)];
        }
        let digits = if self.changed.functions {
            [(KEY_W, Presses(Key::Esc))].into_iter().chain((1..=12).map(|n| (KEY_W, Presses(Key::F(n))))).chain([(8, Presses(Key::Insert))]).collect()
        } else {
            [keys(&DIGIT_ROW), vec![(8, Presses(Key::Backspace))]].concat()
        };
        let upper = [vec![(6, Presses(Key::Tab))], keys(&UPPER_ROW), vec![(6, Types(BACKSLASH))]].concat();
        let home = [vec![(7, Presses(Key::Esc))], keys(&HOME_ROW), vec![(9, Presses(Key::Enter))]].concat();
        let shift = if self.has(BESIDE_SHIFT) { vec![(KEY_W, Shift), (KEY_W, Types(BESIDE_SHIFT))] } else { vec![(8, Shift)] };
        let by_up = if self.has(BRAZILS) { Types(BRAZILS) } else { Presses(Key::Delete) };
        let lower = [shift, keys(&LOWER_ROW), vec![(KEY_W, by_up), (KEY_W, Presses(Key::Up)), (KEY_W, Hide)]].concat();
        let mut left = if shape == Shape::Address { Vec::new() } else { vec![(6, Ctrl), (5, Functions), (5, Alt)] };
        if self.several { left.push((5, Next)); }
        let signs: &[char] = if shape == Shape::Address { &['@', ':', '/', '-', '.'] } else { &[] };
        let mut right: Vec<(i32, Does)> = signs.iter().map(|&c| (KEY_W, Sign(c))).collect();
        if self.has_altgr() { right.push((5, AltGr)); }
        right.extend([Key::Left, Key::Down, Key::Right].map(|k| (KEY_W, Presses(k))));
        let space = ROW_W - left.iter().chain(&right).map(|k| k.0).sum::<i32>();
        left.push((space, Types(SPACE)));
        left.extend(right);
        vec![digits, upper, home, lower, left]
    }

    /// The keys and where they are on the screen.
    fn keys(&self) -> Vec<(Rect, Does)> {
        let Some(shape) = self.open else { return Vec::new() };
        let (area, row_h) = (self.area(), self.row_h());
        let quarters = if shape == Shape::Digits { DIGITS_W } else { ROW_W };
        let w = (area.width() - 2 * MARGIN).min(quarters * MAX_KEY_W / KEY_W);
        let x0 = area.x0 + (area.width() - w) / 2;
        let mut out = Vec::new();
        for (row, y) in self.rows(shape).into_iter().zip((area.y0 + MARGIN..).step_by(row_h.max(1) as usize)) {
            let mut at = 0;
            for (wide, does) in row {
                // From the row's start, so that a remainder is spread.
                let (a, b) = (x0 + at * w / quarters, x0 + (at + wide) * w / quarters);
                out.push((Rect::at(a, y, b - a, row_h), does));
                at += wide;
            }
        }
        out
    }

    /// Whether point `at` of the screen is on it.
    pub fn is_at(&self, (x, y): (i32, i32)) -> bool { self.area().contains(&Rect::at(x, y, 1, 1)) }

    /// Whether `who` pressed on it and has not let go.
    fn holds(&self, who: Who) -> bool { self.held.iter().any(|h| h.who == who) }

    /// `who` presses at point `at` of the screen, which is on it.
    pub fn press(&mut self, who: Who, (x, y): (i32, i32), now: Instant) -> Did {
        let key = self.keys().into_iter().find(|(r, _)| r.contains(&Rect::at(x, y, 1, 1))).map(|k| k.1);
        // (The host told of no release of the one before.)
        let before = self.held.iter().position(|h| h.who == who).map_or_else(Vec::new, |i| self.held.remove(i).up);
        let (mut did, mut up, mut again) = (Did { inputs: before, next_method: false }, Vec::new(), Vec::new());
        if self.held.len() >= MAX_HELD { return did; }
        if !matches!(key, None | Some(Does::Hide)) { self.typed = Some(now + DOUBLE_TAP_TIME); }
        let c = &mut self.changed;
        match key {
            None | Some(Does::Hide) => {}
            Some(Does::Shift) => c.shift = match c.shift { Shift::Off => Shift::Once, Shift::Once => Shift::Stays, Shift::Stays => Shift::Off },
            Some(Does::Ctrl) => c.ctrl = !c.ctrl,
            Some(Does::Alt) => c.alt = !c.alt,
            Some(Does::AltGr) => c.altgr = !c.altgr,
            Some(Does::Functions) => c.functions = !c.functions,
            Some(Does::Next) => did.next_method = true,
            Some(does @ (Does::Types(_) | Does::Sign(_) | Does::Presses(_))) => {
                let (down, repeated, released) = self.strokes(does);
                did.inputs.extend(down);
                (again, up) = (repeated, released);
            }
        }
        self.held.push(Held { who, key, up, again, next: now + REPEATS_AFTER });
        did
    }

    /// `who` lets go, at `at`: of [`Does::Hide`] only there.
    pub fn release(&mut self, who: Who, (x, y): (i32, i32)) -> Vec<Input> {
        let Some(i) = self.held.iter().position(|h| h.who == who) else { return Vec::new() };
        let held = self.held.remove(i);
        if held.key == Some(Does::Hide) && self.keys().iter().any(|(r, k)| *k == Does::Hide && r.contains(&Rect::at(x, y, 1, 1))) {
            self.unwanted = self.into.map(|t| (t.slot, t.window));
            self.close();
        }
        held.up
    }

    /// When there is something to do: a key that is held repeats, or the
    /// fingers have rested.
    pub fn deadline(&self) -> Option<Instant> {
        let typed = self.typed.filter(|_| self.open != self.wanted && self.rests.is_none() && self.held.is_empty());
        self.held.iter().filter(|h| !h.again.is_empty()).map(|h| h.next).chain(self.rests).chain(typed).min()
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Input> {
        let mut out = Vec::new();
        for h in self.held.iter_mut().filter(|h| !h.again.is_empty() && h.next <= now) {
            out.extend(h.again.iter().cloned());
            h.next = now + REPEATS_EVERY;
        }
        out
    }

    /// The input of a key pressed, repeated and let go. What was held for
    /// one key is spent.
    fn strokes(&mut self, does: Does) -> (Vec<Input>, Vec<Input>, Vec<Input>) {
        let c = self.changed;
        let shift = c.shift != Shift::Off;
        let mods = Mods { shift, ctrl: c.ctrl, alt: c.alt, ..Mods::default() };
        let chord = c.ctrl || c.alt;
        let mut strokes = Strokes::default();
        match does {
            Does::Presses(key) => strokes.press(key, mods, None),
            Does::Types(scan) if chord => {
                // Its plain character is what a shortcut is named by.
                if let Some((key, _)) = self.layout.translate(scan, 0).and_then(key_for_char) { strokes.press(key, mods, None); }
            }
            Does::Types(scan) => {
                let state = if shift { KBDSTF_LEFTSHIFT } else { 0 } | if c.altgr { KBDSTF_RIGHTALT } else { 0 };
                // An accent waits for its letter; one the letter does not
                // take comes before it.
                let first = self.layout.xlate_step(scan, state, c.accent);
                self.changed.accent = first.state;
                strokes.types(first.ch);
                if !first.complete && first.ch.is_some_and(|c| c != '\0') {
                    let own = self.layout.xlate_step(scan, state, first.state);
                    self.changed.accent = if own.complete { 0 } else { own.state };
                    strokes.types(own.ch);
                }
            }
            Does::Sign(c) => strokes.types(Some(c)),
            _ => {}
        }
        let c = &mut self.changed;
        if c.shift == Shift::Once { c.shift = Shift::Off; }
        (c.ctrl, c.alt, c.altgr) = (false, false, false);
        (strokes.down, strokes.again, strokes.up)
    }

    /// Draw it again if it looks other than before: what of the screen is to
    /// be drawn then.
    pub fn draw(&mut self, colors: &MenuColors) -> Vec<Area> {
        let look = self.open.map(|shape| Look {
            shape, changed: self.changed, held: self.held.iter().filter_map(|h| h.key).collect(),
            // A password is typed as the keys say.
            labels: if shape == Shape::Letters && self.into.is_none_or(|t| t.kind != InputType::Password) { self.labels.clone() } else { String::new() },
            several: self.several, screen: self.screen,
        });
        if look.as_ref() == self.picture.as_ref().map(|p| &p.0) { return Vec::new(); }
        let mut damage = self.picture.take().map_or_else(Vec::new, |p| crate::desktop::model::item_damage(&p.1.item));
        let Some(look) = look else { return damage };
        self.last_id = (self.last_id + 1) % PICTURES;
        let (area, keys) = (self.area(), self.keys());
        let picture = Picture::new(super::overlays::KEYBOARD_ID | self.last_id, area, SHADOW_NONE, |cv| self.paint(&look, area, &keys, cv, colors));
        self.picture = picture.map(|p| {
            damage.extend(crate::desktop::model::item_damage(&p.item));
            (look, p)
        });
        damage
    }

    /// The system colours changed.
    pub fn redraw(&mut self) -> Vec<Area> { self.picture.take().map_or_else(Vec::new, |p| crate::desktop::model::item_damage(&p.1.item)) }

    pub(crate) fn placed(&self) -> Option<crate::gui::sdl_renderer::compositor::Placed<'_>> { self.picture.as_ref().map(|p| p.1.placed()) }

    fn paint(&self, look: &Look, area: Rect, keys: &[(Rect, Does)], cv: &mut Canvas, colors: &MenuColors) {
        cv.fill_rect(0, 0, area.width(), area.height(), colors.bg);
        cv.fill_rect(0, 0, area.width(), 1, colors.sunken_light);
        let c = look.changed;
        for &(r, does) in keys {
            let r = r.offset(-area.x0, -area.y0);
            let r = Rect::at(r.x0 + GAP / 2, r.y0 + GAP / 2, r.width() - GAP, r.height() - GAP);
            let on = match does {
                Does::Shift => c.shift != Shift::Off,
                Does::Ctrl => c.ctrl,
                Does::Alt => c.alt,
                Does::AltGr => c.altgr,
                Does::Functions => c.functions,
                _ => false,
            };
            let down = look.held.contains(&does);
            let (upper, lower) = if down || on { (colors.sunken_dark, colors.sunken_light) } else { (colors.sunken_light, colors.sunken_dark) };
            cv.fill_rect(r.x0, r.y0, r.x1, r.y1, lower);
            cv.fill_rect(r.x0, r.y0, r.x1 - 1, r.y1 - 1, upper);
            cv.fill_rect(r.x0 + 1, r.y0 + 1, r.x1 - 1, r.y1 - 1, if on { colors.hilite } else { colors.bg });
            self.cap(look, does, r, if on { colors.hilite_text } else { colors.text }, colors, cv);
        }
    }

    /// What is written on a key, or drawn.
    fn cap(&self, look: &Look, does: Does, r: Rect, ink: u32, colors: &MenuColors, cv: &mut Canvas) {
        let face = FontSpec::system();
        let line = font::metrics(face).line_height;
        let mid = |text: &str, r: Rect, face: FontSpec, ink: u32, cv: &mut Canvas| {
            let text = font::fit_text(text, r.width(), face);
            let high = font::metrics(face).line_height;
            cv.text(r.x0 + (r.width() - font::text_width(text, face)) / 2, r.y0 + (r.height() - high) / 2, text, ink, face);
        };
        let (x, y) = (r.x0 + r.width() / 2, r.y0 + r.height() / 2);
        let arrow = |dx: i32, dy: i32, y: i32, cv: &mut Canvas| for i in 0..6 {
            // A row or column from the tip on, each a pel wider.
            let (a, b) = (i - 3, i);
            if dy != 0 { cv.fill_rect(x - b, y + dy * a, x + b + 1, y + dy * a + 1, ink); } else { cv.fill_rect(x + dx * a, y - b, x + dx * a + 1, y + b + 1, ink); }
        };
        match does {
            Does::Types(SPACE) => {}
            Does::Types(scan) => {
                let c = look.changed;
                let state = if c.shift != Shift::Off { KBDSTF_LEFTSHIFT } else { 0 } | if c.altgr { KBDSTF_RIGHTALT } else { 0 };
                let shown = |state| self.layout.translate(scan, state).filter(|&c| c != '\0').map(String::from).unwrap_or_default();
                let label = self.layout.translate(scan, 0).and_then(|c| label(&look.labels, c)).filter(|_| state == 0);
                let own = shown(state);
                let half = Rect::at(r.x0, r.y0, r.width() / 2, r.height());
                match label {
                    // As on such a keyboard: the letter to the left, what the
                    // input method makes of it large to the right.
                    Some(label) => {
                        mid(&own, half, face, colors.disabled, cv);
                        mid(label, Rect::at(half.x1, r.y0, r.width() - half.width(), r.height()), face, ink, cv);
                    }
                    None => {
                        // The other character of a key that has no letter.
                        let other = shown(state ^ KBDSTF_LEFTSHIFT);
                        let letter = own.to_lowercase() == other.to_lowercase();
                        if !letter && !c.altgr && r.height() >= 2 * line { cv.text(r.x0 + GAP + 1, r.y0 + 1, &other, colors.disabled, face); }
                        mid(&own, r, face, ink, cv);
                    }
                }
            }
            Does::Sign(c) => mid(&c.to_string(), r, face, ink, cv),
            Does::Presses(Key::Left) => arrow(1, 0, y, cv),
            Does::Presses(Key::Right) => arrow(-1, 0, y, cv),
            Does::Presses(Key::Up) => arrow(0, 1, y, cv),
            Does::Presses(Key::Down) => arrow(0, -1, y, cv),
            Does::Presses(Key::Backspace) => {
                arrow(1, 0, y, cv);
                cv.fill_rect(x + 3, y - 1, x + 12, y + 2, ink);
            }
            // The panel going down.
            Does::Hide => {
                cv.fill_rect(x - 8, y - 8, x + 9, y - 1, ink);
                for i in 0..4 { cv.fill_rect(x - 6 + 4 * i, y - 6, x - 4 + 4 * i, y - 4, colors.bg); }
                arrow(0, -1, y + 5, cv);
            }
            Does::Presses(Key::F(n)) => mid(&format!("F{n}"), r, face, ink, cv),
            Does::Presses(key) => mid(match key { Key::Enter => "Enter", Key::Tab => "Tab", Key::Esc => "Esc", Key::Delete => "Del", _ => "Ins" }, r, face, ink, cv),
            Does::Shift => {
                mid("Shift", r, face, ink, cv);
                if look.changed.shift == Shift::Stays { cv.fill_rect(r.x0 + 6, r.y1 - 6, r.x1 - 6, r.y1 - 4, ink); }
            }
            Does::Ctrl => mid("Ctrl", r, face, ink, cv),
            Does::Alt => mid("Alt", r, face, ink, cv),
            Does::AltGr => mid("AltGr", r, face, ink, cv),
            Does::Functions => mid("Fn", r, face, ink, cv),
            Does::Next => mid(super::overlays::UNNAMED, r, face, ink, cv),
        }
    }
}

impl super::Server {
    /// Take `input`, a point of the screen's in it, for the keyboard, over
    /// which the mouse is or whose key its button holds.
    pub fn on_screen_keyboard(&mut self, input: &Input) -> bool {
        let (k, now) = (&mut self.screen_keyboard, Instant::now());
        match *input {
            Input::Button { down: true, button, x, y, .. } if k.is_at((x, y)) => {
                if !k.buttons.contains(&button) { k.buttons.push(button); }
                if button == LEFT_BUTTON {
                    let did = k.press(Who::Mouse, (x, y), now);
                    self.keyboard_did(did);
                }
            }
            Input::Button { down: false, button, x, y, .. } if k.buttons.contains(&button) => {
                k.buttons.retain(|b| *b != button);
                if button == LEFT_BUTTON {
                    let inputs = k.release(Who::Mouse, (x, y));
                    self.keyboard_did(Did { inputs, next_method: false });
                }
            }
            // (What a window dragged or a menu gets, it gets here too.)
            Input::Motion { x, y, .. } if k.is_at((x, y)) && !self.model.pointer_taken() =>
                if let Some(shape) = self.owners.left() { self.pointer.apply(shape); },
            Input::Wheel { x, y, .. } | Input::Drop { x, y, .. } if k.is_at((x, y)) => {}
            _ => return false,
        }
        true
    }

    /// Take finger event `f` for the keyboard, if it is on it, before
    /// gestures are made of it: several fingers type at once, and a key is
    /// pressed when it is touched.
    pub fn finger_on_screen_keyboard(&mut self, f: &Finger, now: Instant) -> bool {
        let (who, at) = (Who::Finger(f.id), (f.x as i32, f.y as i32));
        let k = &mut self.screen_keyboard;
        let did = match f.phase {
            Phase::Down if k.is_at(at) && !self.processes.manager.has_pointer(at.0, at.1) => k.press(who, at, now),
            _ if !k.holds(who) => return false,
            Phase::Up => Did { inputs: k.release(who, at), next_method: false },
            Phase::Cancel => Did { inputs: k.release(who, NOWHERE), next_method: false },
            Phase::Down | Phase::Move => Did::default(),
        };
        self.pointer.moved_by_touch(true);
        self.keyboard_did(did);
        true
    }

    pub fn keyboard_did(&mut self, did: Did) {
        for i in did.inputs { self.queue_input(i); }
        if did.next_method { self.typing.next_method(&mut self.queue); }
    }

    /// Open, close, move and draw it as what is typed into asks for.
    pub fn keep_screen_keyboard(&mut self) {
        let now = Instant::now();
        self.typing.watch(self.screen_keyboard.listens(self.pointer.is_touched()));
        let typed_into = self.model.system_modal().or_else(|| self.model.active().map(|(slot, _)| slot));
        self.screen_keyboard.typed_into(typed_into);
        let again = self.screen_keyboard.tick(now);
        self.keyboard_did(Did { inputs: again, next_method: false });
        let k = &mut self.screen_keyboard;
        // While a window is asked, they stay as they are.
        if let Some(on) = self.typing.is_on_here() { k.labelled(if on { &self.engine_labels } else { "" }); }
        k.has_several(self.typing.has_several());
        let line = k.into.and_then(|t| self.overlays.line_of(t.slot).filter(|l| !l.intersect(&t.area).is_empty()));
        if k.settle(line, self.model.pointer_taken() || self.touch.is_touched(), now) {
            self.full = true;
            self.place_hosts_list();
        }
        let k = &mut self.screen_keyboard;
        let damage = k.draw(&MenuColors::of(&self.sys_colors));
        self.damage_screen(damage);
    }

    /// `areas` of the screen, which are those of the desktop so much lower,
    /// are to be drawn again.
    pub fn damage_screen(&mut self, areas: Vec<Area>) {
        let pan = self.screen_keyboard.pan();
        self.damage.extend(areas.into_iter().map(|a| Area { y: a.y.saturating_add(pan), ..a }));
    }
}

/// No point of the screen.
const NOWHERE: (i32, i32) = (-1, -1);

/// How many of its pictures are told apart.
const PICTURES: u32 = 1 << 16;

fn rows(shape: Shape) -> i32 { if shape == Shape::Digits { 4 } else { 5 } }

/// The label of the key of character `c` in `labels` (`EngineMsg::Hello`).
fn label(labels: &str, c: char) -> Option<&str> { labels.split(' ').find_map(|w| w.strip_prefix(c)).filter(|l| !l.is_empty()) }

/// The input of keys pressed and let go together.
#[derive(Default)]
struct Strokes { down: Vec<Input>, again: Vec<Input>, up: Vec<Input> }

impl Strokes {
    /// `key` with `mods` held, which are pressed for it as a keyboard does.
    fn press(&mut self, key: Key, mods: Mods, text: Option<char>) {
        let with = [(mods.ctrl, Key::Ctrl), (mods.alt, Key::Alt), (mods.shift, Key::Shift)].into_iter().filter(|m| m.0).map(|m| m.1);
        self.down.extend(with.clone().filter_map(|m| input(m, mods, true, false)));
        self.down.extend(input(key, mods, true, false));
        self.again.extend(input(key, mods, true, true));
        for list in [&mut self.down, &mut self.again] { list.extend(text.map(|c| Input::Text(c.into()))); }
        self.up.extend(input(key, mods, false, false));
        self.up.extend(with.filter_map(|m| input(m, Mods::default(), false, false)));
    }

    /// A character: with the key it has on a US keyboard, as every place
    /// that looks at keys knows those, or else alone.
    fn types(&mut self, ch: Option<char>) {
        let Some(c) = ch.filter(|&c| c != '\0') else { return };
        match key_for_char(c) {
            Some((key, shift)) => self.press(key, Mods { shift, ..Mods::default() }, Some(c)),
            None => for list in [&mut self.down, &mut self.again] { list.push(Input::Text(c.into())); },
        }
    }
}

/// A key's input, as SDL would have reported it.
fn input(key: Key, mods: Mods, down: bool, repeat: bool) -> Option<Input> {
    let step = if down { gui_script::Input::KeyDown { key, mods } } else { gui_script::Input::KeyUp { key, mods } };
    let mut input = crate::gui::desktop_events::to_input(&crate::gui::sdl_renderer::script_input_to_event(&step)?)?;
    if let Input::Key { repeat: r, .. } = &mut input { *r = repeat; }
    Some(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::proto::MAX_COORD;
    use crate::loader::kbd_layout::{find, us, LAYOUTS};

    const SCREEN: (i32, i32) = (1024, 768);
    const F: Who = Who::Finger((1, 1));

    fn field(kind: InputType) -> Takes { Takes { slot: 3, window: 9, kind, area: Rect::at(100, 600, 200, 24) } }

    /// A finger's tap in a window of `slot`, long enough ago.
    fn tapped(p: &mut Panel, slot: u32, (x, y): (i32, i32)) {
        for down in [true, false] { p.saw(slot, &Input::Button { down, button: LEFT_BUTTON, clicks: 1, x, y, touch: true }, long_ago()); }
    }
    fn long_ago() -> Instant { Instant::now().checked_sub(DOUBLE_TAP_TIME).unwrap() }

    /// The program's word, and what comes of it.
    fn takes(p: &mut Panel, t: Option<Takes>) {
        p.takes(3, t);
        p.settle(None, false, Instant::now());
    }

    fn panel(layout: &'static Layout, kind: InputType) -> Panel {
        let mut p = Panel::new(Opens::ByTouch, layout);
        p.resized(SCREEN);
        tapped(&mut p, 3, (110, 610));
        takes(&mut p, Some(field(kind)));
        assert!(p.open.is_some());
        p
    }

    fn centre(p: &Panel, does: Does) -> (i32, i32) {
        let r = p.keys().into_iter().find(|k| k.1 == does).unwrap_or_else(|| panic!("no {does:?}")).0;
        ((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2)
    }

    /// The key of `does` tapped: the text it types.
    fn tap(p: &mut Panel, does: Does) -> String {
        let at = centre(p, does);
        let did = p.press(F, at, Instant::now());
        p.release(F, at);
        did.inputs.iter().filter_map(|i| if let Input::Text(t) = i { Some(t.as_str()) } else { None }).collect()
    }

    #[test]
    fn it_opens_where_a_finger_taps_a_field_and_closes_when_the_focus_leaves() {
        let mut p = Panel::new(Opens::ByTouch, us());
        p.resized(SCREEN);
        takes(&mut p, Some(field(InputType::Text)));
        assert!(p.open.is_none() && p.area().is_empty(), "the focus alone");
        tapped(&mut p, 3, (10, 10));
        takes(&mut p, Some(field(InputType::Text)));
        assert!(p.open.is_none(), "a tap elsewhere in its window");
        tapped(&mut p, 4, (110, 610));
        takes(&mut p, Some(field(InputType::Text)));
        assert!(p.open.is_none(), "in another program's");
        tapped(&mut p, 3, (110, 610));
        takes(&mut p, Some(field(InputType::Text)));
        assert_eq!(p.open, Some(Shape::Letters));
        takes(&mut p, Some(field(InputType::Digits)));
        assert_eq!(p.open, Some(Shape::Digits), "the next field, by the Tab key");
        p.typed_into(Some(3));
        assert!(p.open.is_some());
        p.typed_into(Some(4));
        p.settle(None, false, Instant::now());
        assert!(p.open.is_none() && p.into.is_none());
        // Tapped in another program, which is asked once it is active.
        takes(&mut p, Some(field(InputType::Text)));
        tapped(&mut p, 4, (110, 610));
        p.typed_into(Some(4));
        p.takes(4, Some(Takes { slot: 4, ..field(InputType::Text) }));
        p.settle(None, false, Instant::now());
        assert!(p.open.is_some() && p.listens(false), "a mouse may close it by going elsewhere");
        p.takes(4, None);
        p.settle(None, false, Instant::now());
        assert!(p.open.is_none() && !p.listens(false) && p.listens(true));
        // Its own key, and a real keyboard.
        for close in [|p: &mut Panel| { let at = centre(p, Does::Hide); p.press(F, at, Instant::now()); p.release(F, at); }, |p: &mut Panel| p.keyboard_used()] {
            let mut p = panel(us(), InputType::Text);
            close(&mut p);
            assert!(p.open.is_none());
            takes(&mut p, Some(field(InputType::Text)));
            assert!(p.open.is_none(), "it stays closed until the next tap");
        }
    }

    #[test]
    fn it_can_open_always_or_never() {
        assert_eq!(["", "touch", "on", "off", "?"].map(Opens::named), [Opens::ByTouch, Opens::ByTouch, Opens::Always, Opens::Never, Opens::ByTouch]);
        let mut p = Panel::new(Opens::Always, us());
        p.resized(SCREEN);
        takes(&mut p, Some(field(InputType::Text)));
        p.keyboard_used();
        assert!(p.open.is_some());
        let at = centre(&p, Does::Hide);
        p.press(Who::Mouse, at, Instant::now());
        p.release(Who::Mouse, at);
        takes(&mut p, Some(field(InputType::Text)));
        assert!(p.open.is_none(), "closed for this field");
        takes(&mut p, Some(Takes { window: 10, ..field(InputType::Text) }));
        assert!(p.open.is_some(), "not for the next");
        let at = centre(&p, Does::Hide);
        p.press(Who::Mouse, at, Instant::now());
        p.release(Who::Mouse, at);
        takes(&mut p, None);
        takes(&mut p, Some(Takes { window: 10, ..field(InputType::Text) }));
        assert!(p.open.is_some(), "nor when the user comes back");
        // The second click of two is for what the first was on.
        takes(&mut p, None);
        let now = Instant::now();
        p.saw(3, &Input::Button { down: true, button: LEFT_BUTTON, clicks: 1, x: 110, y: 610, touch: false }, now);
        p.takes(3, Some(field(InputType::Text)));
        assert!(!p.settle(None, false, now) && p.open.is_none());
        assert!(p.settle(None, false, now + DOUBLE_TAP_TIME) && p.open.is_some());
        let mut p = Panel::new(Opens::Never, us());
        tapped(&mut p, 3, (110, 610));
        takes(&mut p, Some(field(InputType::Text)));
        assert!(p.open.is_none());
    }

    /// In every layout and shape, at the smallest desktop too.
    #[test]
    fn the_keys_of_a_row_fill_it_and_no_two_overlap() {
        for layout in &LAYOUTS {
            for (kind, screen) in [(InputType::Text, SCREEN), (InputType::Address, (640, 480)), (InputType::Digits, (640, 480)), (InputType::Raw, (3840, 2160))] {
                for several in [false, true] {
                    let mut p = panel(layout, kind);
                    p.resized(screen);
                    p.has_several(several);
                    let (keys, area) = (p.keys(), p.area());
                    assert!(area.height() < screen.1 * 2 / 5, "{area:?}");
                    for (i, (r, k)) in keys.iter().enumerate() {
                        assert!(area.contains(r) && r.width() >= 24 && r.height() >= ROW_H.0, "{} {k:?} {r:?}", layout.code);
                        assert!(keys[..i].iter().all(|(o, _)| o.intersect(r).is_empty()), "{} {k:?}", layout.code);
                    }
                    let quarters = if kind == InputType::Digits { DIGITS_W } else { ROW_W };
                    for row in p.rows(p.open.unwrap()) { assert_eq!(row.iter().map(|k| k.0).sum::<i32>(), quarters, "{} {row:?}", layout.code); }
                }
            }
        }
    }

    #[test]
    fn a_key_types_its_character_with_its_us_key() {
        let mut p = panel(us(), InputType::Text);
        let at = centre(&p, Does::Types(0x1E));
        let did = p.press(F, at, Instant::now());
        let key = |down| input(Key::Char('a'), Mods::default(), down, false).unwrap();
        assert_eq!(did.inputs, [key(true), Input::Text("a".into())]);
        // A release the host lost comes before the next key, or at last.
        assert_eq!(p.press(F, at, Instant::now()).inputs, [key(false), key(true), Input::Text("a".into())]);
        assert_eq!(p.release(F, at), [key(false)]);
        assert!(p.release(F, at).is_empty());
        p.press(F, at, Instant::now());
        assert_eq!(p.forget(), [key(false)]);
        assert!(p.deadline().is_none() && p.release(F, at).is_empty());
        // Another layout's character is typed with the key a US keyboard
        // has it on, one that has none without.
        let mut p = panel(find("GR", None).unwrap(), InputType::Text);
        assert_eq!((tap(&mut p, Does::Types(0x15)), tap(&mut p, Does::Types(0x27))), ("z".into(), "ö".into()));
        tap(&mut p, Does::AltGr);
        assert_eq!((tap(&mut p, Does::Types(0x10)), tap(&mut p, Does::Types(0x10))), ("@".into(), "q".into()), "AltGr holds for one key");
    }

    #[test]
    fn shift_holds_for_a_key_and_tapped_twice_it_stays() {
        let mut p = panel(us(), InputType::Text);
        let two = |p: &mut Panel| (tap(p, Does::Types(0x1E)), tap(p, Does::Types(0x02)));
        tap(&mut p, Does::Shift);
        assert_eq!(two(&mut p), ("A".into(), "1".into()));
        for _ in 0..2 { tap(&mut p, Does::Shift); }
        assert_eq!(two(&mut p), ("A".into(), "!".into()));
        tap(&mut p, Does::Shift);
        assert_eq!(two(&mut p), ("a".into(), "1".into()));
        // A program that asks for the state of the keys finds it pressed.
        tap(&mut p, Does::Shift);
        let at = centre(&p, Does::Presses(Key::Left));
        let mods = Mods { shift: true, ..Mods::default() };
        assert_eq!(p.press(F, at, Instant::now()).inputs, [input(Key::Shift, mods, true, false).unwrap(), input(Key::Left, mods, true, false).unwrap()]);
        assert_eq!(p.release(F, at), [input(Key::Left, mods, false, false).unwrap(), input(Key::Shift, Mods::default(), false, false).unwrap()]);
    }

    #[test]
    fn an_accent_waits_for_its_letter() {
        let mut p = panel(find("FR", None).unwrap(), InputType::Text);
        let (circumflex, e, m) = (Does::Types(0x1A), Does::Types(0x12), Does::Types(0x27));
        assert_eq!((tap(&mut p, circumflex), tap(&mut p, e)), (String::new(), "ê".into()));
        assert_eq!((tap(&mut p, circumflex), tap(&mut p, m)), (String::new(), "^m".into()));
        assert_eq!((tap(&mut p, circumflex), tap(&mut p, Does::Types(SPACE))), (String::new(), "^".into()));
        assert_eq!(tap(&mut p, e), "e");
    }

    #[test]
    fn ctrl_makes_a_shortcut_of_the_next_key() {
        let mut p = panel(us(), InputType::Raw);
        tap(&mut p, Does::Ctrl);
        let at = centre(&p, Does::Types(0x2E));
        let mods = Mods { ctrl: true, ..Mods::default() };
        let did = p.press(F, at, Instant::now());
        assert_eq!(did.inputs, [input(Key::Ctrl, mods, true, false).unwrap(), input(Key::Char('c'), mods, true, false).unwrap()], "no text");
        assert_eq!(p.release(F, at), [input(Key::Char('c'), mods, false, false).unwrap(), input(Key::Ctrl, Mods::default(), false, false).unwrap()]);
        assert_eq!(tap(&mut p, Does::Types(0x2E)), "c");
        tap(&mut p, Does::Functions);
        let at = centre(&p, Does::Presses(Key::F(10)));
        assert_eq!(p.press(F, at, Instant::now()).inputs, [input(Key::F(10), Mods::default(), true, false).unwrap()]);
    }

    #[test]
    fn a_key_held_repeats_and_two_fingers_type_at_once() {
        let mut p = panel(us(), InputType::Text);
        let start = Instant::now();
        let other = Who::Finger((1, 2));
        let (a, b) = (centre(&p, Does::Presses(Key::Backspace)), centre(&p, Does::Types(0x30)));
        p.press(F, a, start);
        assert_eq!(p.press(other, b, start).inputs.last(), Some(&Input::Text("b".into())));
        assert_eq!(p.release(other, b).len(), 1);
        assert_eq!(p.deadline(), Some(start + REPEATS_AFTER));
        assert!(p.tick(start).is_empty());
        let again = [input(Key::Backspace, Mods::default(), true, true).unwrap()];
        assert_eq!(p.tick(start + REPEATS_AFTER), again);
        assert!(p.tick(start + REPEATS_AFTER).is_empty());
        assert_eq!(p.tick(start + REPEATS_AFTER + REPEATS_EVERY), again);
        // Closed under the finger, it stops; the program hears the key go.
        takes(&mut p, None);
        assert!(p.deadline().is_none() && p.holds(F));
        assert_eq!(p.release(F, a).len(), 1);
        assert!(!p.holds(F));
    }

    #[test]
    fn the_desktop_moves_up_no_further_than_the_cursor_needs() {
        let mut p = panel(us(), InputType::Text);
        let (h, seen) = (p.area().height(), SCREEN.1 - p.area().height());
        let line = |y| Some(Rect::at(100, y, 200, 16));
        let now = Instant::now();
        assert_eq!(p.pan(), 600 + 24 + BELOW_CURSOR - seen, "the field");
        assert!(p.settle(line(100), false, now) && p.pan() == 100, "up to it");
        assert!(p.settle(line(600), false, now) && p.pan() == (600 + 16 + BELOW_CURSOR - seen).max(100));
        let there = p.pan();
        assert!(!p.settle(line(590), false, now), "in view, it stays");
        assert_eq!(p.view(SCREEN), Rect::at(0, there, SCREEN.0, seen));
        assert!(!p.settle(line(20), true, now), "something is dragged");
        assert!(p.settle(line(20), false, now) && p.pan() == 20);
        p.settle(line(760), false, now);
        assert_eq!(p.pan(), h, "no further than the panel is high");
        p.settle(Some(Rect::at(0, MAX_COORD, 1, 1)), false, now);
        p.settle(Some(Rect::at(0, -MAX_COORD, 1, 1)), false, now);
        assert_eq!(p.pan(), 0);
        p.settle(line(760), false, now);
        p.takes(3, None);
        assert!(!p.settle(line(600), true, now) && p.pan() == h && p.open.is_some(), "not under what is dragged");
        assert!(p.settle(line(600), false, now) && p.pan() == 0, "nothing covers what is below it");
        // Its own key closes it at once; the desktop follows when it can.
        let mut p = panel(us(), InputType::Text);
        p.keyboard_used();
        assert!(!p.settle(None, true, now) && p.pan() > 0);
        assert_eq!(p.view(SCREEN).y1, SCREEN.1, "nothing below the desktop");
        assert!(p.settle(None, false, now) && p.pan() == 0);
    }

    /// The second tap of two finds what the first was on.
    #[test]
    fn it_waits_for_a_second_tap() {
        let mut p = Panel::new(Opens::ByTouch, us());
        p.resized(SCREEN);
        let now = Instant::now();
        let button = |down, x| Input::Button { down, button: LEFT_BUTTON, clicks: 1, x, y: 610, touch: true };
        for down in [true, false] { p.saw(3, &button(down, 110), now); }
        p.takes(3, Some(field(InputType::Text)));
        assert!(!p.settle(None, false, now) && p.open.is_none());
        assert_eq!(p.deadline(), Some(now + DOUBLE_TAP_TIME));
        assert!(!p.settle(None, true, now + DOUBLE_TAP_TIME) && p.open.is_none(), "it is down for the second time");
        assert_eq!(p.deadline(), None, "nothing to do until it is up");
        assert!(p.settle(None, false, now + DOUBLE_TAP_TIME) && p.open.is_some());
        // One that dragged, one the host took, and the mouse's are none.
        let mut p = Panel::new(Opens::ByTouch, us());
        p.resized(SCREEN);
        p.saw(3, &button(true, 110), now);
        p.saw(3, &button(false, 150), now);
        p.saw(3, &Input::Button { down: false, button: LEFT_BUTTON, clicks: CANCELLED, x: 110, y: 610, touch: true }, now);
        p.saw(3, &Input::Button { down: false, button: LEFT_BUTTON, clicks: 1, x: 110, y: 610, touch: false }, now);
        assert!(p.tapped.is_none() && p.rests.is_none());
    }

    /// Enter closes the dialog that is typed into, Tab goes to a field of
    /// digits: the keys stay under the fingers until they rest.
    #[test]
    fn it_stays_under_the_fingers_that_type() {
        for next in [None, Some(field(InputType::Digits))] {
            let mut p = panel(us(), InputType::Text);
            let (at, now) = (centre(&p, Does::Presses(Key::Enter)), Instant::now());
            p.press(F, at, now);
            p.takes(3, next);
            p.settle(None, false, now + DOUBLE_TAP_TIME);
            assert_eq!(p.open, Some(Shape::Letters), "a finger is down");
            p.release(F, at);
            p.press(F, at, now + DOUBLE_TAP_TIME);
            p.release(F, at);
            p.settle(None, false, now + DOUBLE_TAP_TIME);
            assert_eq!(p.open, Some(Shape::Letters), "the next tap may come");
            assert_eq!(p.deadline(), Some(now + 2 * DOUBLE_TAP_TIME));
            p.settle(None, false, now + 2 * DOUBLE_TAP_TIME);
            assert_eq!((p.open, p.deadline()), (next.map(|_| Shape::Digits), None));
        }
    }

    #[test]
    fn an_engines_labels_are_on_the_keys() {
        assert_eq!(['q', 'ㄅ', 'a', 'z', ' '].map(|c| label("1ㄅ qㄆ a1- z", c)), [Some("ㄆ"), None, Some("1-"), None, None]);
        let mut p = panel(us(), InputType::Text);
        let colors = MenuColors::default();
        assert!(!p.draw(&colors).is_empty());
        assert!(p.draw(&colors).is_empty(), "the same");
        p.labelled("1ㄅ qㄆ");
        assert!(!p.draw(&colors).is_empty());
        takes(&mut p, Some(field(InputType::Password)));
        assert!(!p.draw(&colors).is_empty() && p.picture.as_ref().unwrap().0.labels.is_empty());
        takes(&mut p, None);
        assert!(!p.draw(&colors).is_empty() && p.placed().is_none());
    }
}
