// SPDX-License-Identifier: GPL-3.0-or-later

//! Scripted GUI sessions for automated testing.
//!
//! When `WARPINE_GUI_SCRIPT` names a script file, the PM renderer replays it
//! against the virtual desktop: it injects mouse and keyboard input, writes
//! the composited desktop to image files, and can end the session. Combined
//! with `SDL_VIDEODRIVER=dummy` this drives a PM application with no display,
//! which is how the GUI regression tests in `tests/integration.rs` work.
//!
//! This module is free of SDL types. A script line is parsed into an
//! [`Action`] (what the user does), which is expanded into primitive
//! [`Input`]s (what the input devices report); the renderer translates those
//! into SDL events.
//!
//! # Script format
//!
//! One step per line, `<milliseconds since start> <action> [arguments]`.
//! Blank lines and lines starting with `#` are ignored.
//!
//! ```text
//! # open the File menu, pick the first item, capture, exit
//! 800  click 52 62
//! 1600 click 62 80
//! 2600 dump  /tmp/about.ppm
//! 2700 quit
//! ```
//!
//! Coordinates are desktop pixels, origin top-left.
//!
//! * `click X Y` — left button press and release at `(X, Y)`.
//! * `[MOD+]...click X Y` — the same with modifier keys held, e.g.
//!   `shift+click 10 20`: the modifiers go down before the press and up
//!   after the release.
//! * `move X Y` — the pointer moves to `(X, Y)`, no button held.
//! * `rclick X Y` — right button press and release at `(X, Y)`.
//! * `[MOD+]...rclick X Y` — the same with modifier keys held: `alt+rclick`
//!   picks up for a lazy drag (`WM_PICKUP`), `ctrl+rclick` drops one.
//! * `mclick`, `mdblclick X Y`, `mdrag X1 Y1 X2 Y2` — as `click`,
//!   `dblclick` and `drag`, with the middle button (PM's button 3).
//! * `chord X Y` — both buttons pressed at `(X, Y)`, the left first, and
//!   released, the right first (`WM_CHORD`).
//! * `wheel X Y N [H]` — the mouse wheel turned `N` notches (up positive,
//!   within ±64) and, optionally, tilted `H` notches (right positive,
//!   within ±64) with the pointer at `(X, Y)`.
//! * `dblclick X Y` — two left clicks at `(X, Y)`, the second press
//!   reported as the second click of a double click.
//! * `drag X1 Y1 X2 Y2` — left button down at `(X1, Y1)`, [`DRAG_MOVES`]
//!   evenly spaced mouse moves ending at `(X2, Y2)`, button up there. The
//!   events are [`DRAG_STEP_MS`] apart, so a drag takes
//!   `(DRAG_MOVES + 1) * DRAG_STEP_MS` = 100 ms.
//! * `drag X1 Y1 X2 Y2 MS`, `rdrag X1 Y1 X2 Y2 MS` — the same spread over
//!   `MS` milliseconds, a move every [`DRAG_STEP_MS`] (smooth animated
//!   screenshots).
//! * `glide X1 Y1 X2 Y2 MS` — the pointer moves from `(X1, Y1)` to
//!   `(X2, Y2)` over `MS` milliseconds, no button held.
//! * `step MS` — later `drag … MS`, `rdrag … MS` and `glide` lines move
//!   the pointer every `MS` milliseconds (1–1000) instead of every
//!   [`DRAG_STEP_MS`]: as often as a real mouse reports, to measure
//!   smoothness (`ci/measure_smoothness.sh`). The time on its line is
//!   ignored.
//! * `tap X Y`, `dbltap X Y` — a finger taps at `(X, Y)`, once or twice
//!   (ADR-0240). `hold X Y MS` — it rests there for `MS` milliseconds (500
//!   are a long press); `holdtaken X Y MS` — and then the host takes it, for
//!   a gesture of its own.
//! * `swipe X1 Y1 X2 Y2 MS` — a finger comes down at `(X1, Y1)`, goes to
//!   `(X2, Y2)` over `MS` milliseconds and lifts; `swipe2` — two do, the
//!   second 40 pels right of the first; `holdswipe` — one that rests for a
//!   long press first.
//! * `rdrag X1 Y1 X2 Y2` — the same with the right button, OS/2's drag
//!   button; `[MOD+]...rdrag` holds modifier keys until the release (`ctrl+rdrag`
//!   copies in a PM drag).
//! * `drop X Y PATH` — host file `PATH` (the rest of the line) dropped on
//!   the desktop at `(X, Y)`, as a file manager drops it.
//! * `key [MOD+]...NAME` — press and release one key. `NAME` is one of
//!   `enter`, `tab`, `esc`, `backspace`, `delete`, `insert`, `left`, `right`,
//!   `up`, `down`, `home`, `end`, `pageup`, `pagedown`, `space`, `f1`..`f12`
//!   (case-insensitive), or a single printable ASCII character (`key a`).
//!   Modifiers are `shift+`, `ctrl+` and `alt+`, e.g. `key alt+f4`,
//!   and the lock states `caps+` and `num+` (Caps Lock / Num Lock on in
//!   the host's modifier state of every event, no key pressed for them),
//!   `key ctrl+shift+tab`; `key ctrl+shift` presses the two alone. A character that needs Shift on a US keyboard
//!   (`key A`, `key ?`) implies `shift+`. Modifier keys are pressed before
//!   and released after the key, as on a real keyboard.
//! * `dragkey [MOD+]...NAME` — the same, at its own time even inside a
//!   drag (whose events otherwise run to completion first): Esc or F1
//!   pressed while a button is held.
//! * `text STRING` — type the rest of the line, one character every
//!   [`TEXT_CHAR_MS`]. An ASCII character is the US-layout keystroke that
//!   produces it plus the text-input event carrying the character; any other
//!   character arrives as a text-input event alone, the way an input method
//!   commits it. Leading and trailing blanks are not part of the string (use
//!   `key space`).
//! * `compose STRING` — an input method composing the rest of the line, not
//!   committed (SDL's text-editing event, the cursor at its end; ADR-0197):
//!   it shows at the focused control's caret; a later `text` commits it.
//!   `compose` alone gives the composition up.
//! * `dump PATH` — write the desktop as a binary PPM (P6) image. The path is
//!   the rest of the line.
//! * `pdump PATH` — the same with the pointer drawn in (the host cursor is
//!   not part of the desktop): its current shape, an animated pointer's
//!   current frame, at the scripted pointer's last place. Animated
//!   screenshots are a series of them (`snap.sh --animate`).
//! * `effects MS` — move the clock of the window effects (ADR-0216) on by
//!   `MS` milliseconds. In a script with such a line that clock stands
//!   still but for them, from the start, so a `dump` shows a chosen moment
//!   of an effect (with `WARPINE_ANIMATIONS=on`; so far only the
//!   in-process software compositor has effects).
//! * `quit` — end the session as if the desktop window had been closed.
//!
//! Steps never interleave: a step whose time falls inside a preceding `drag`
//! or `text` starts when that one has finished. Dumps are the exception:
//! they change nothing and keep their own time, so an animation's frames
//! fall among a drag's moves.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::touch::Phase;

/// Environment variable naming the script file.
pub const SCRIPT_ENV: &str = "WARPINE_GUI_SCRIPT";

/// Number of mouse-move events a `drag` generates between press and release.
pub const DRAG_MOVES: u64 = 4;
/// Milliseconds between the successive events of a `drag`.
pub const DRAG_STEP_MS: u64 = 20;
/// Milliseconds between the characters of a `text`.
pub const TEXT_CHAR_MS: u64 = 10;
/// Highest function key number accepted by `key fN`.
pub const MAX_FUNCTION_KEY: u8 = 12;

/// A key on a US keyboard, named by what it does rather than by any
/// toolkit's key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter, Tab, Esc, Backspace, Delete, Insert,
    Left, Right, Up, Down, Home, End, PageUp, PageDown, Space,
    /// Function key `F1`..`F12`.
    F(u8),
    /// A printable key, identified by the character it types unshifted:
    /// a lowercase letter, a digit, or one of `` ` - = [ ] \ ; ' , . / ``.
    Char(char),
    /// Modifier keys; these appear in [`Input`]s only, never in an [`Action`].
    Shift, Ctrl, Alt,
}

/// Modifier keys held down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Caps Lock on (a lock state: no key is pressed for it).
    pub caps: bool,
    /// Num Lock on.
    pub num: bool,
}

/// Mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button { Left, Right, Middle }

/// Names accepted by `key`, lowercase. `f1`..`f12` and single characters are
/// handled by [`key_from_name`].
pub const KEY_NAMES: &[(&str, Key)] = &[
    ("enter", Key::Enter), ("return", Key::Enter),
    ("tab", Key::Tab),
    ("esc", Key::Esc), ("escape", Key::Esc),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete), ("del", Key::Delete),
    ("insert", Key::Insert), ("ins", Key::Insert),
    ("left", Key::Left), ("right", Key::Right), ("up", Key::Up), ("down", Key::Down),
    ("home", Key::Home), ("end", Key::End),
    ("pageup", Key::PageUp), ("pgup", Key::PageUp),
    ("pagedown", Key::PageDown), ("pgdn", Key::PageDown),
    ("space", Key::Space),
];

/// Characters typed with Shift on a US keyboard; the unshifted character of
/// the same key is at the same index in [`US_UNSHIFTED`].
const US_SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
const US_UNSHIFTED: &str = "`1234567890-=[]\\;',./";

/// The US-layout keystroke that types `c`: the key and whether Shift is held.
/// `None` for anything but printable ASCII.
pub fn key_for_char(c: char) -> Option<(Key, bool)> {
    if c == ' ' {
        Some((Key::Space, false))
    } else if c.is_ascii_uppercase() {
        Some((Key::Char(c.to_ascii_lowercase()), true))
    } else if let Some(i) = US_SHIFTED.find(c) {
        // Both tables are ASCII, so byte index == character index.
        Some((Key::Char(US_UNSHIFTED.as_bytes()[i] as char), true))
    } else if c.is_ascii_graphic() {
        Some((Key::Char(c), false))
    } else {
        None
    }
}

/// Resolve a key name as written in a script (without modifier prefixes) to
/// the key and whether typing it needs Shift.
pub fn key_from_name(name: &str) -> Option<(Key, bool)> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return key_for_char(c);
    }
    let lower = name.to_ascii_lowercase();
    if let Some(&(_, key)) = KEY_NAMES.iter().find(|(n, _)| *n == lower) {
        return Some((key, false));
    }
    // `f1`..`f12`, written without sign or leading zero.
    let digits = lower.strip_prefix('f')?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u8 = digits.parse().ok()?;
    (1..=MAX_FUNCTION_KEY).contains(&n).then_some((Key::F(n), false))
}

/// Parse the argument of `key`: optional `shift+` / `ctrl+` / `alt+` prefixes
/// and a key name.
pub fn parse_key_spec(spec: &str) -> Option<(Key, Mods)> {
    let mut mods = Mods::default();
    let mut name = spec;
    // A lone remaining character is the key itself, so `ctrl++` is Ctrl and `+`.
    while name.chars().count() > 1 {
        let Some((prefix, rest)) = name.split_once('+') else { break };
        match prefix.to_ascii_lowercase().as_str() {
            "shift" => mods.shift = true,
            "ctrl" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "caps" => mods.caps = true,
            "num" => mods.num = true,
            _ => return None,
        }
        name = rest;
    }
    // Ctrl+Shift alone, which goes to the next input method.
    if name.eq_ignore_ascii_case("shift") && mods == (Mods { ctrl: true, ..Mods::default() }) { return Some((Key::Shift, mods)); }
    let (key, shifted) = key_from_name(name)?;
    mods.shift |= shifted;
    Some((key, mods))
}

/// Parse `shift+ctrl` style modifier names joined by `+`.
fn parse_mods(spec: &str) -> Option<Mods> {
    let mut mods = Mods::default();
    for name in spec.split('+') {
        match name.to_ascii_lowercase().as_str() {
            "shift" => mods.shift = true,
            "ctrl" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "caps" => mods.caps = true,
            "num" => mods.num = true,
            _ => return None,
        }
    }
    Some(mods)
}

/// One scripted action: what the user does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Click { x: i32, y: i32 },
    /// The pointer moved to `(x, y)`, no button held (`move X Y`).
    Move { x: i32, y: i32 },
    /// A left click with modifier keys held (`shift+click X Y`).
    ModClick { x: i32, y: i32, mods: Mods },
    /// `MOD+rclick`: the right button clicked with modifier keys held
    /// (Alt picks up for a lazy drag, Ctrl / Shift drops one).
    ModRClick { x: i32, y: i32, mods: Mods },
    RClick { x: i32, y: i32 },
    MClick { x: i32, y: i32 },
    /// Both buttons pressed and released at a point.
    Chord { x: i32, y: i32 },
    /// The wheel turned `steps` notches and tilted `h_steps` at `(x, y)`
    /// (`wheel X Y N [H]`).
    Wheel { x: i32, y: i32, steps: i32, h_steps: i32 },
    /// A finger taps at `(x, y)`, `taps` times in quick succession
    /// (`tap X Y`, `dbltap X Y`; ADR-0240).
    Tap { x: i32, y: i32, taps: u8 },
    /// `fingers` side by side come down at `(x1, y1)`, rest for `hold` ms,
    /// go to `(x2, y2)` over `ms` and lift (`swipe X1 Y1 X2 Y2 MS`, `swipe2`
    /// with two, `hold X Y MS`, `holdswipe X1 Y1 X2 Y2 MS`), or the host
    /// takes them (`end`; `holdtaken X Y MS`).
    Swipe { fingers: u8, x1: i32, y1: i32, x2: i32, y2: i32, hold: u64, ms: u64, step: u64, end: Phase },
    /// Two left clicks in quick succession (`dblclick X Y`).
    DblClick { button: Button, x: i32, y: i32 },
    Drag { x1: i32, y1: i32, x2: i32, y2: i32 },
    /// A drag with the right button (`rdrag X1 Y1 X2 Y2`): the OS/2 drag
    /// button.
    RDrag { x1: i32, y1: i32, x2: i32, y2: i32 },
    MDrag { x1: i32, y1: i32, x2: i32, y2: i32 },
    /// `drag` / `rdrag` with a duration (`drag X1 Y1 X2 Y2 MS`): the moves
    /// spread over `ms`, one every [`DRAG_STEP_MS`] (smooth animations).
    DragOver { button: Button, x1: i32, y1: i32, x2: i32, y2: i32, ms: u64, step: u64 },
    /// The pointer glides from `(x1, y1)` to `(x2, y2)` over `ms`, no
    /// button held (`glide X1 Y1 X2 Y2 MS`).
    Glide { x1: i32, y1: i32, x2: i32, y2: i32, ms: u64, step: u64 },
    /// A button-2 drag with modifier keys held throughout (`ctrl+rdrag …`).
    ModRDrag { x1: i32, y1: i32, x2: i32, y2: i32, mods: Mods },
    /// A host file dropped on the desktop at `(x, y)` (`drop X Y PATH`),
    /// as a file manager drops it.
    Drop { x: i32, y: i32, path: PathBuf },
    Key { key: Key, mods: Mods },
    /// A key pressed at its own time, inside a drag too (`dragkey NAME`).
    DragKey { key: Key, mods: Mods },
    Text(String),
    /// `compose STRING`: an input method composing the string (ADR-0197);
    /// `compose` alone gives the composition up.
    Compose(String),
    /// `dump PATH` (`false`), or `pdump PATH` (`true`: the pointer drawn in).
    Dump(PathBuf, bool),
    /// The effects' clock moved on by so many milliseconds (`effects MS`).
    Effects(u64),
    Quit,
}

/// One primitive event of a session: what an input device reports, or a
/// request to the renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    MouseDown { button: Button, x: i32, y: i32 },
    /// The second press of a double click.
    MouseDoubleDown { button: Button, x: i32, y: i32 },
    /// Pointer moved to `(x, y)` by `(dx, dy)` with `button` held.
    MouseDrag { button: Button, x: i32, y: i32, dx: i32, dy: i32 },
    /// Pointer moved to `(x, y)` with no button held.
    MouseMove { x: i32, y: i32 },
    MouseUp { button: Button, x: i32, y: i32 },
    /// `mods` is the modifier state including the effect of this event, so
    /// pressing Shift reports `shift: true` and releasing it `shift: false`.
    KeyDown { key: Key, mods: Mods },
    KeyUp { key: Key, mods: Mods },
    /// Text committed by the keyboard or an input method.
    TextInput(String),
    /// Text an input method is composing, not committed (empty: given up).
    TextEditing(String),
    /// The wheel turned `steps` notches (up positive) and tilted `h_steps`
    /// (right positive) at `(x, y)`.
    Wheel { x: i32, y: i32, steps: i32, h_steps: i32 },
    /// What a finger did, at its time in the script: whether it rests is
    /// told by that and not by how fast the machine is.
    Finger { at: u64, id: u64, phase: Phase, x: i32, y: i32 },
    /// Host file `path` dropped at `(x, y)`.
    Drop { x: i32, y: i32, path: String },
    /// Write the desktop to the path; with `Some((x, y))` the pointer is
    /// drawn in at the scripted pointer's place (`pdump`).
    Dump(PathBuf, Option<(i32, i32)>),
    /// Move the window effects' clock on by so many milliseconds.
    Effects(u64),
    Quit,
}

/// Append the events of one keystroke: modifiers down, key down, key up,
/// modifiers up in reverse order. `between` goes between key down and key up.
fn push_keystroke(out: &mut Vec<(u64, Input)>, at: u64, key: Key, mods: Mods, between: Option<Input>) {
    push_with_mods(out, at, mods, |out| {
        out.push((at, Input::KeyDown { key, mods }));
        out.extend(between.map(|i| (at, i)));
        out.push((at, Input::KeyUp { key, mods }));
    });
}

/// Append the modifier keys of `mods` going down, the events `inner` adds,
/// then the modifiers going up in reverse order.
fn push_with_mods(out: &mut Vec<(u64, Input)>, at: u64, mods: Mods,
                  inner: impl FnOnce(&mut Vec<(u64, Input)>)) {
    push_with_mods_until(out, at, at, mods, inner);
}

/// [`push_with_mods`] with the modifiers going up at `end` ms.
fn push_with_mods_until(out: &mut Vec<(u64, Input)>, at: u64, end: u64, mods: Mods,
                        inner: impl FnOnce(&mut Vec<(u64, Input)>)) {
    let held: Vec<Key> = [(mods.ctrl, Key::Ctrl), (mods.alt, Key::Alt), (mods.shift, Key::Shift)]
        .into_iter().filter_map(|(on, k)| on.then_some(k)).collect();
    let set = |m: &mut Mods, k: Key, on: bool| match k {
        Key::Ctrl => m.ctrl = on,
        Key::Alt => m.alt = on,
        _ => m.shift = on,
    };
    // The lock states hold through every event.
    let mut state = Mods { caps: mods.caps, num: mods.num, ..Mods::default() };
    for &k in &held {
        set(&mut state, k, true);
        out.push((at, Input::KeyDown { key: k, mods: state }));
    }
    inner(out);
    for &k in held.iter().rev() {
        set(&mut state, k, false);
        out.push((end, Input::KeyUp { key: k, mods: state }));
    }
}

/// Append a drag with `button` from `(x1, y1)` to `(x2, y2)`: the press,
/// `DRAG_MOVES` moves `DRAG_STEP_MS` apart, the release.
fn push_drag(out: &mut Vec<(u64, Input)>, at: u64, button: Button, from: (i32, i32), to: (i32, i32)) {
    push_drag_moves(out, at, button, from, to, DRAG_MOVES, DRAG_STEP_MS);
}

/// The longest `drag` / `glide` duration taken (ms), so a script cannot ask
/// for millions of moves.
pub const MAX_GLIDE_MS: u64 = 60_000;

/// The shortest and longest `step` (ms).
const MIN_STEP_MS: u64 = 1;
const MAX_STEP_MS: u64 = 1000;

/// The number of moves of a drag or glide lasting `ms`, one every `step`.
fn glide_moves(ms: u64, step: u64) -> u64 {
    (ms.min(MAX_GLIDE_MS) / step.clamp(MIN_STEP_MS, MAX_STEP_MS)).max(1)
}

/// The pointer's moves from `(x1, y1)` to `(x2, y2)`, `n` of them, one every
/// `step` ms from `at`, with no button held.
fn push_glide(out: &mut Vec<(u64, Input)>, at: u64, (x1, y1): (i32, i32), (x2, y2): (i32, i32), n: u64, step: u64) {
    let n = n.max(1) as i64;
    let lerp = |a: i32, b: i32, i: i64| (a as i64 + (b as i64 - a as i64) * i / n) as i32;
    for i in 0..=n {
        out.push((at + i as u64 * step, Input::MouseMove { x: lerp(x1, x2, i), y: lerp(y1, y2, i) }));
    }
}

fn push_drag_moves(out: &mut Vec<(u64, Input)>, at: u64, button: Button, (x1, y1): (i32, i32), (x2, y2): (i32, i32),
                   moves: u64, step: u64) {
    out.push((at, Input::MouseDown { button, x: x1, y: y1 }));
    let n = moves.max(1) as i64;
    // 64-bit so that extreme coordinates cannot overflow.
    let lerp = |a: i32, b: i32, i: i64| (a as i64 + (b as i64 - a as i64) * i / n) as i32;
    for i in 1..=n {
        let (px, py) = (lerp(x1, x2, i - 1), lerp(y1, y2, i - 1));
        let (x, y) = (lerp(x1, x2, i), lerp(y1, y2, i));
        out.push((at + i as u64 * step, Input::MouseDrag {
            button, x, y, dx: x.wrapping_sub(px), dy: y.wrapping_sub(py) }));
    }
    out.push((at + (n as u64 + 1) * step, Input::MouseUp { button, x: x2, y: y2 }));
}

/// The ms a scripted tap takes, and those before the next of two.
const TAP_MS: u64 = 40;
/// The ms a scripted long press rests before it moves: past
/// [`super::touch::LONG_PRESS`].
const HOLD_MS: u64 = 600;
/// How far apart the fingers of a scripted swipe are, in pels.
const FINGERS_APART: i32 = 40;

/// Append `n` fingers' swipe (see [`Action::Swipe`]), one move every `step`
/// ms.
fn push_swipe(out: &mut Vec<(u64, Input)>, at: u64, n: u8, (x1, y1): (i32, i32), (x2, y2): (i32, i32), (hold, ms, step): (u64, u64, u64), end: Phase) {
    let mut put = |at, phase, x, y| for id in 0..u64::from(n) {
        out.push((at, Input::Finger { at, id, phase, x: x + id as i32 * FINGERS_APART, y }));
    };
    put(at, Phase::Down, x1, y1);
    let (begin, moves) = (at + hold, if (x1, y1) == (x2, y2) { 0 } else { glide_moves(ms, step) });
    let way = |a: i32, b: i32, i: u64| (i64::from(a) + (i64::from(b) - i64::from(a)) * i as i64 / moves.max(1) as i64) as i32;
    for i in 1..=moves { put(begin + i * step, Phase::Move, way(x1, x2, i), way(y1, y2, i)); }
    put(begin + ms.max(moves * step), end, x2, y2);
}

impl Action {
    /// The primitive events this action consists of, starting at `at` ms,
    /// each with the time it becomes due. Times never decrease.
    pub fn expand(&self, at: u64) -> Vec<(u64, Input)> {
        let mut out = Vec::new();
        let mut press_release = |button, x, y| {
            out.push((at, Input::MouseDown { button, x, y }));
            out.push((at, Input::MouseUp { button, x, y }));
        };
        match self {
            &Action::Click { x, y } => press_release(Button::Left, x, y),
            &Action::Move { x, y } => out.push((at, Input::MouseMove { x, y })),
            &Action::ModClick { x, y, mods } => push_with_mods(&mut out, at, mods, |out| {
                out.push((at, Input::MouseDown { button: Button::Left, x, y }));
                out.push((at, Input::MouseUp { button: Button::Left, x, y }));
            }),
            &Action::RClick { x, y } => press_release(Button::Right, x, y),
            &Action::MClick { x, y } => press_release(Button::Middle, x, y),
            &Action::Chord { x, y } => out.extend([
                Input::MouseDown { button: Button::Left, x, y }, Input::MouseDown { button: Button::Right, x, y },
                Input::MouseUp { button: Button::Right, x, y }, Input::MouseUp { button: Button::Left, x, y },
            ].map(|input| (at, input))),
            &Action::ModRClick { x, y, mods } => push_with_mods(&mut out, at, mods, |out| {
                out.push((at, Input::MouseDown { button: Button::Right, x, y }));
                out.push((at, Input::MouseUp { button: Button::Right, x, y }));
            }),
            &Action::Wheel { x, y, steps, h_steps } => out.push((at, Input::Wheel { x, y, steps, h_steps })),
            &Action::Tap { x, y, taps } => for i in 0..u64::from(taps) {
                push_swipe(&mut out, at + i * TAP_MS * 2, 1, (x, y), (x, y), (0, TAP_MS, 1), Phase::Up);
            },
            &Action::Swipe { fingers, x1, y1, x2, y2, hold, ms, step, end } =>
                push_swipe(&mut out, at, fingers, (x1, y1), (x2, y2), (hold, ms, step), end),
            &Action::DblClick { button, x, y } => {
                out.push((at, Input::MouseDown { button, x, y }));
                out.push((at, Input::MouseUp { button, x, y }));
                out.push((at, Input::MouseDoubleDown { button, x, y }));
                out.push((at, Input::MouseUp { button, x, y }));
            }
            &Action::Drag { x1, y1, x2, y2 } => push_drag(&mut out, at, Button::Left, (x1, y1), (x2, y2)),
            &Action::RDrag { x1, y1, x2, y2 } => push_drag(&mut out, at, Button::Right, (x1, y1), (x2, y2)),
            &Action::MDrag { x1, y1, x2, y2 } => push_drag(&mut out, at, Button::Middle, (x1, y1), (x2, y2)),
            &Action::DragOver { button, x1, y1, x2, y2, ms, step } =>
                push_drag_moves(&mut out, at, button, (x1, y1), (x2, y2), glide_moves(ms, step), step),
            &Action::Glide { x1, y1, x2, y2, ms, step } =>
                push_glide(&mut out, at, (x1, y1), (x2, y2), glide_moves(ms, step), step),
            &Action::ModRDrag { x1, y1, x2, y2, mods } => {
                // The keys stay down until the button comes up.
                let end = at + (DRAG_MOVES + 1) * DRAG_STEP_MS;
                push_with_mods_until(&mut out, at, end, mods, |out| {
                    push_drag(out, at, Button::Right, (x1, y1), (x2, y2));
                });
            }
            Action::Drop { x, y, path } => {
                out.push((at, Input::Drop { x: *x, y: *y, path: path.to_string_lossy().into_owned() }));
            }
            &Action::Key { key, mods } | &Action::DragKey { key, mods } => push_keystroke(&mut out, at, key, mods, None),
            Action::Text(text) => {
                for (i, c) in text.chars().enumerate() {
                    let t = at + i as u64 * TEXT_CHAR_MS;
                    let typed = Input::TextInput(c.to_string());
                    match key_for_char(c) {
                        Some((key, shift)) => {
                            let mods = Mods { shift, ..Mods::default() };
                            push_keystroke(&mut out, t, key, mods, Some(typed));
                        }
                        // No key types this on a US keyboard: an input
                        // method commits it without key events.
                        None => out.push((t, typed)),
                    }
                }
            }
            Action::Compose(text) => out.push((at, Input::TextEditing(text.clone()))),
            // pdump's place is filled in from the moves before it (GuiScript::new).
            Action::Dump(path, pointer) => out.push((at, Input::Dump(path.clone(), pointer.then_some((-1, -1))))),
            &Action::Effects(ms) => out.push((at, Input::Effects(ms))),
            Action::Quit => out.push((at, Input::Quit)),
        }
        out
    }
}

/// An [`Action`] and the time, in milliseconds since the session started, at
/// which it becomes due.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub at_ms: u64,
    pub action: Action,
}

/// Split the first whitespace-delimited word off `s`; the rest is trimmed.
fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    (&s[..end], s[end..].trim())
}

/// Parse exactly `N` integer arguments.
fn coords<const N: usize>(args: &str) -> Option<[i32; N]> {
    let mut out = [0; N];
    let mut words = args.split_whitespace();
    for slot in &mut out {
        *slot = words.next()?.parse().ok()?;
    }
    words.next().is_none().then_some(out)
}

/// Parse a script. Steps are returned ordered by time; steps with equal times
/// keep their order in the file. Errors name the offending line.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    // The move interval of timed drags and glides (`step MS`).
    let mut step = DRAG_STEP_MS;
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |what: &str| format!("line {}: {what}: `{line}`", idx + 1);
        let (time, rest) = split_word(line);
        let at_ms = time.parse::<u64>().map_err(|_| err("expected a time in milliseconds"))?;
        let (name, args) = split_word(rest);
        if name == "step" {
            step = args.trim().parse::<u64>().ok().filter(|s| (MIN_STEP_MS..=MAX_STEP_MS).contains(s))
                .ok_or_else(|| err("step needs MS from 1 to 1000"))?;
            continue;
        }
        let action = match name {
            "click" => coords(args).map(|[x, y]| Action::Click { x, y })
                .ok_or_else(|| err("click needs X and Y"))?,
            "move" => coords(args).map(|[x, y]| Action::Move { x, y })
                .ok_or_else(|| err("move needs X and Y"))?,
            _ if name.ends_with("+rclick") => {
                let mods = parse_mods(&name[..name.len() - "+rclick".len()])
                    .ok_or_else(|| err("unknown modifier (expected shift, ctrl or alt)"))?;
                coords(args).map(|[x, y]| Action::ModRClick { x, y, mods })
                    .ok_or_else(|| err("rclick needs X and Y"))?
            }
            _ if name.ends_with("+click") => {
                let mods = parse_mods(&name[..name.len() - "+click".len()])
                    .ok_or_else(|| err("unknown modifier (expected shift, ctrl or alt)"))?;
                coords(args).map(|[x, y]| Action::ModClick { x, y, mods })
                    .ok_or_else(|| err("click needs X and Y"))?
            }
            "rclick" => coords(args).map(|[x, y]| Action::RClick { x, y })
                .ok_or_else(|| err("rclick needs X and Y"))?,
            "chord" => coords(args).map(|[x, y]| Action::Chord { x, y })
                .ok_or_else(|| err("chord needs X and Y"))?,
            "wheel" => {
                // Notches up (and, optionally, tilted right), each -64 to 64.
                let notches = |n: &i32| (-64..=64).contains(n);
                coords::<4>(args).filter(|[_, _, n, h]| notches(n) && notches(h))
                    .map(|[x, y, steps, h_steps]| Action::Wheel { x, y, steps, h_steps })
                    .or_else(|| coords::<3>(args).filter(|[_, _, n]| notches(n))
                        .map(|[x, y, steps]| Action::Wheel { x, y, steps, h_steps: 0 }))
                    .ok_or_else(|| err("wheel needs X Y and notches from -64 to 64 (and a tilt, likewise)"))?
            }
            "tap" => coords(args).map(|[x, y]| Action::Tap { x, y, taps: 1 })
                .ok_or_else(|| err("tap needs X and Y"))?,
            "dbltap" => coords(args).map(|[x, y]| Action::Tap { x, y, taps: 2 })
                .ok_or_else(|| err("dbltap needs X and Y"))?,
            "hold" | "holdtaken" => coords(args).and_then(|[x, y, ms]| Some(Action::Swipe {
                    fingers: 1, x1: x, y1: y, x2: x, y2: y, hold: u64::try_from(ms).ok()?, ms: 0, step,
                    end: if name == "hold" { Phase::Up } else { Phase::Cancel } }))
                .ok_or_else(|| err("hold needs X Y MS"))?,
            "swipe" | "swipe2" | "holdswipe" => coords(args).and_then(|[x1, y1, x2, y2, ms]| Some(Action::Swipe {
                    fingers: if name == "swipe2" { 2 } else { 1 }, x1, y1, x2, y2,
                    hold: if name == "holdswipe" { HOLD_MS } else { 0 }, ms: u64::try_from(ms).ok()?, step, end: Phase::Up }))
                .ok_or_else(|| err("swipe needs X1 Y1 X2 Y2 MS"))?,
            "mclick" => coords(args).map(|[x, y]| Action::MClick { x, y })
                .ok_or_else(|| err("mclick needs X Y"))?,
            "mdrag" => coords(args).map(|[x1, y1, x2, y2]| Action::MDrag { x1, y1, x2, y2 })
                .ok_or_else(|| err("mdrag needs X1 Y1 X2 Y2"))?,
            "mdblclick" => coords(args).map(|[x, y]| Action::DblClick { button: Button::Middle, x, y })
                .ok_or_else(|| err("mdblclick needs X Y"))?,
            "dblclick" => coords(args).map(|[x, y]| Action::DblClick { button: Button::Left, x, y })
                .ok_or_else(|| err("dblclick needs X and Y"))?,
            "drag" | "rdrag" if args.split_whitespace().count() == 5 => {
                let [x1, y1, x2, y2, ms] = coords(args).ok_or_else(|| err("drag needs X1 Y1 X2 Y2 [MS]"))?;
                let button = if name == "drag" { Button::Left } else { Button::Right };
                Action::DragOver { button, x1, y1, x2, y2, ms: u64::try_from(ms).map_err(|_| err("MS must not be negative"))?, step }
            }
            "drag" => coords(args).map(|[x1, y1, x2, y2]| Action::Drag { x1, y1, x2, y2 })
                .ok_or_else(|| err("drag needs X1 Y1 X2 Y2 [MS]"))?,
            "rdrag" => coords(args).map(|[x1, y1, x2, y2]| Action::RDrag { x1, y1, x2, y2 })
                .ok_or_else(|| err("rdrag needs X1 Y1 X2 Y2 [MS]"))?,
            "glide" => {
                let [x1, y1, x2, y2, ms] = coords(args).ok_or_else(|| err("glide needs X1 Y1 X2 Y2 MS"))?;
                Action::Glide { x1, y1, x2, y2, ms: u64::try_from(ms).map_err(|_| err("MS must not be negative"))?, step }
            }
            _ if name.ends_with("+rdrag") => {
                let mods = parse_mods(&name[..name.len() - "+rdrag".len()])
                    .ok_or_else(|| err("unknown modifier (expected shift, ctrl or alt)"))?;
                coords(args).map(|[x1, y1, x2, y2]| Action::ModRDrag { x1, y1, x2, y2, mods })
                    .ok_or_else(|| err("rdrag needs X1 Y1 X2 Y2"))?
            }
            // The path is the rest of the line, so it may contain spaces.
            "drop" => {
                let (x, rest) = split_word(args);
                let (y, path) = split_word(rest);
                match (x.parse(), y.parse()) {
                    (Ok(x), Ok(y)) if !path.is_empty() => Action::Drop { x, y, path: PathBuf::from(path) },
                    _ => return Err(err("drop needs X Y and a host file path")),
                }
            }
            "key" | "dragkey" => {
                if args.is_empty() || args.contains(char::is_whitespace) {
                    return Err(err("key needs one key name"));
                }
                let (key, mods) = parse_key_spec(args).ok_or_else(|| err(
                    "unknown key (expected [shift+|ctrl+|alt+]NAME, NAME a key name such as \
                     enter, esc, left, f1 or one printable ASCII character)"))?;
                if name == "key" { Action::Key { key, mods } } else { Action::DragKey { key, mods } }
            }
            // The text and the path are the rest of the line, so they may
            // contain spaces.
            "text" if args.is_empty() => return Err(err("text needs a string")),
            "text" => Action::Text(args.to_string()),
            // The rest of the line; none gives the composition up.
            "compose" => Action::Compose(args.to_string()),
            "dump" | "pdump" if args.is_empty() => return Err(err("dump needs a file path")),
            "dump" => Action::Dump(PathBuf::from(args), false),
            "pdump" => Action::Dump(PathBuf::from(args), true),
            "effects" => Action::Effects(args.parse().ok().filter(|ms| (1..=MAX_GLIDE_MS).contains(ms))
                .ok_or_else(|| err("effects needs MS from 1 to 60000"))?),
            "quit" if args.is_empty() => Action::Quit,
            "quit" => return Err(err("unexpected extra arguments")),
            _ => return Err(err(
                "unknown action (expected click, MOD+click, rclick, MOD+rclick, dblclick, drag, key, dragkey, text, compose, dump, effects, tap, dbltap, hold, swipe, swipe2, holdswipe or quit)")),
        };
        steps.push(Step { at_ms, action });
    }
    steps.sort_by_key(|s| s.at_ms);
    Ok(steps)
}

/// A script being replayed.
pub struct GuiScript {
    /// Primitive events with the time each becomes due, in order.
    pending: VecDeque<(u64, Input)>,
    /// Set on the first poll, so start-up time before the event loop runs
    /// does not eat into the script's timeline.
    started: Option<Instant>,
}

impl GuiScript {
    /// `steps` must be ordered by time, as [`parse`] returns them.
    pub fn new(steps: Vec<Step>) -> Self {
        let mut pending = VecDeque::new();
        // A multi-event step (drag, text) runs to completion before the next
        // step starts, so their events never interleave.
        // A dump changes nothing, so it keeps its own time and lands among
        // a drag's moves (the frames of an animation); the stable sort keeps
        // everything else in order.
        let mut busy_until = 0;
        for step in steps {
            if matches!(step.action, Action::Dump(..) | Action::DragKey { .. }) {
                pending.extend(step.action.expand(step.at_ms));
                continue;
            }
            let events = step.action.expand(step.at_ms.max(busy_until));
            busy_until = events.last().map_or(busy_until, |e| e.0);
            pending.extend(events);
        }
        pending.make_contiguous().sort_by_key(|e| e.0);
        // A pdump draws the pointer where the scripted pointer last was;
        // before the script has placed it, none.
        let mut at = None;
        for (_, input) in pending.iter_mut() {
            match input {
                Input::MouseDown { x, y, .. } | Input::MouseDoubleDown { x, y, .. } | Input::MouseDrag { x, y, .. }
                | Input::MouseMove { x, y } | Input::MouseUp { x, y, .. } | Input::Wheel { x, y, .. }
                | Input::Finger { x, y, .. } | Input::Drop { x, y, .. } => at = Some((*x, *y)),
                Input::Dump(_, p @ Some(_)) => *p = at,
                _ => {}
            }
        }
        GuiScript { pending, started: None }
    }

    /// Load the script named by [`SCRIPT_ENV`], if set. A script that cannot
    /// be read or parsed is a fatal configuration error for a test run, so it
    /// is reported and the process exits instead of silently running without it.
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os(SCRIPT_ENV)?;
        let loaded = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| parse(&text));
        match loaded {
            Ok(steps) => Some(GuiScript::new(steps)),
            Err(e) => {
                eprintln!("warpine: {SCRIPT_ENV}={}: {e}", Path::new(&path).display());
                std::process::exit(2);
            }
        }
    }

    /// Whether it moves the window effects' clock itself.
    pub fn steps_effects(&self) -> bool {
        self.pending.iter().any(|(_, input)| matches!(input, Input::Effects(_)))
    }

    /// How long the script has run (`None`: not begun).
    pub fn elapsed(&self) -> Option<std::time::Duration> {
        self.started.map(|s| s.elapsed())
    }

    /// Go on with a script another server began `elapsed` ago and died
    /// (ADR-0224): what was due by now is over, but for its end.
    pub fn go_on(&mut self, elapsed: std::time::Duration) {
        self.started = Instant::now().checked_sub(elapsed);
        let ms = elapsed.as_millis() as u64;
        self.pending.retain(|(at, input)| *at > ms || matches!(input, Input::Quit));
    }

    /// Events that have become due, in order, up to the next dump; a dump
    /// comes alone. What is left is due at once ([`next_due`](Self::next_due)
    /// is past), for the loop's next pass. So a loop that came late, a dump
    /// and the `quit` after it due together, still writes the dump: the
    /// session ended first and lost it, on a loaded machine only
    /// (2026-12-17).
    pub fn due(&mut self) -> Vec<Input> {
        let elapsed = self.started.get_or_insert_with(Instant::now).elapsed().as_millis() as u64;
        self.pass_at(elapsed)
    }

    /// [`due`](Self::due)'s events at `elapsed_ms`.
    fn pass_at(&mut self, elapsed_ms: u64) -> Vec<Input> {
        let due = self.pending.iter().take_while(|e| e.0 <= elapsed_ms).count();
        let first_dump = self.pending.iter().take(due).position(|e| matches!(e.1, Input::Dump(..)));
        let n = match first_dump {
            Some(0) => 1,
            Some(before) => before,
            None => due,
        };
        self.pending.drain(..n).map(|e| e.1).collect()
    }

    /// The moment `ms` of a script that has begun.
    pub fn moment(&self, ms: u64) -> Instant {
        self.started.unwrap_or_else(Instant::now) + std::time::Duration::from_millis(ms)
    }

    /// When the next event becomes due, so the GUI loop can sleep until
    /// then; `None` when the script is exhausted. Before the first
    /// [`due`](Self::due) the clock has not started, so the answer is "now".
    pub fn next_due(&self) -> Option<Instant> {
        let at_ms = self.pending.front()?.0;
        Some(match self.started {
            Some(start) => start + std::time::Duration::from_millis(at_ms),
            None => Instant::now(),
        })
    }

    /// Everything due at `elapsed_ms`, whatever it is.
    #[cfg(test)]
    fn due_at(&mut self, elapsed_ms: u64) -> Vec<Input> {
        let mut out = Vec::new();
        while self.pending.front().is_some_and(|e| e.0 <= elapsed_ms) {
            out.extend(self.pending.pop_front().map(|e| e.1));
        }
        out
    }
}

/// Encode `width` × `height` 0x00RRGGBB pixels as a binary PPM (P6) image.
pub fn encode_ppm(pixels: &[u32], width: u32, height: u32) -> Vec<u8> {
    let count = (width as usize * height as usize).min(pixels.len());
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.reserve(count * 3);
    for &p in &pixels[..count] {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    // Pad a short buffer so the file always matches its header.
    out.resize(out.len() + (width as usize * height as usize - count) * 3, 0);
    out
}

/// Beside a dump at `path`, `<path>.input`: what the host's input method
/// was told the focused control takes when it was made (`text` or
/// `password`, ADR-0197 addendum 2026-12-16), for the tests; and once an
/// engine of Warpine's answered keys (ADR-0215), how many, the middle time
/// and the longest.
pub fn write_input_record(path: &Path, kind: crate::desktop::proto::TextKind,
                          engine: Option<(usize, std::time::Duration, std::time::Duration)>) -> std::io::Result<()> {
    let mut record = path.as_os_str().to_owned();
    record.push(".input");
    let mut text = format!("{}\n", kind.name());
    if let Some((keys, middle, slowest)) = engine {
        text += &format!("{keys} keys, answered in {} µs, the slowest in {} µs\n", middle.as_micros(), slowest.as_micros());
    }
    std::fs::write(record, text)
}

/// Write a desktop buffer to `path` as a PPM image.
pub fn write_ppm(path: &Path, pixels: &[u32], width: u32, height: u32) -> std::io::Result<()> {
    std::fs::File::create(path)?.write_all(&encode_ppm(pixels, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `effects MS` moves the effects' clock, which stands in a script with
    /// such a line.
    #[test]
    fn a_script_steps_the_effects_clock() {
        let mut s = GuiScript::new(parse("5 effects 90\n9 quit\n").unwrap());
        assert!(s.steps_effects());
        assert_eq!(s.due_at(5), [Input::Effects(90)]);
        assert!(!s.steps_effects());
        for bad in ["1 effects", "1 effects 0", "1 effects -5", "1 effects 60001", "1 effects 5 5"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// A loop that comes late finds input, a dump and the `quit` due
    /// together: the dump comes in a pass of its own, after the input
    /// before it and before what follows.
    #[test]
    fn a_late_loop_gets_each_dump_in_a_pass_of_its_own() {
        let mut s = GuiScript::new(parse("0 key a\n100 dump /tmp/a.ppm\n150 dump /tmp/b.ppm\n200 key b\n300 quit\n900 key c\n").unwrap());
        let input = s.pass_at(500);
        assert!(!input.is_empty() && !input.iter().any(|e| matches!(e, Input::Dump(..) | Input::Quit)), "{input:?}");
        assert_eq!(s.pass_at(500), [Input::Dump("/tmp/a.ppm".into(), None)]);
        assert_eq!(s.pass_at(500), [Input::Dump("/tmp/b.ppm".into(), None)]);
        let rest = s.pass_at(500);
        assert!(rest.len() > 1 && rest.last() == Some(&Input::Quit), "{rest:?}");
        assert!(s.pass_at(500).is_empty() && !s.pass_at(900).is_empty(), "what is not due waits");
    }

    /// A pdump due during a drag is taken then, with the pointer where the
    /// drag has got to, not after the drag (an animation's frames).
    #[test]
    fn dumps_fall_among_a_drags_moves() {
        let steps = parse("0 drag 0 0 200 0 400\n200 pdump /tmp/mid.ppm\n").unwrap();
        let ev = GuiScript::new(steps).due_at(100_000);
        let at = ev.iter().position(|e| matches!(e, Input::Dump(..))).unwrap();
        let up = ev.iter().position(|e| matches!(e, Input::MouseUp { .. })).unwrap();
        assert!(at < up, "before the button comes up");
        assert_eq!(ev[at], Input::Dump(PathBuf::from("/tmp/mid.ppm"), Some((100, 0))), "halfway");
    }

    /// A drag or glide with a duration spreads its moves over it, one every
    /// DRAG_STEP_MS, ending where asked; the plain drag keeps its 4 moves.
    #[test]
    fn drags_and_glides_take_their_time() {
        let steps = parse("0 drag 0 0 100 0 400\n1000 glide 0 0 0 100 200\n2000 rdrag 0 0 10 10\n").unwrap();
        let ev = GuiScript::new(steps).due_at(100_000);
        let drags = ev.iter().filter(|e| matches!(e, Input::MouseDrag { button: Button::Left, .. })).count();
        assert_eq!(drags, 20, "400 ms in 20-ms moves");
        assert!(ev.contains(&Input::MouseUp { button: Button::Left, x: 100, y: 0 }));
        let glides: Vec<_> = ev.iter().filter_map(|e| match e { Input::MouseMove { x, y } => Some((*x, *y)), _ => None }).collect();
        assert_eq!((glides.len(), glides.first(), glides.last()), (11, Some(&(0, 0)), Some(&(0, 100))));
        assert_eq!(ev.iter().filter(|e| matches!(e, Input::MouseDrag { button: Button::Right, .. })).count(), DRAG_MOVES as usize);
        assert!(parse("0 glide 0 0 1 1\n").is_err() && parse("0 drag 0 0 1 1 -5\n").is_err());
        assert_eq!(glide_moves(u64::MAX, DRAG_STEP_MS), MAX_GLIDE_MS / DRAG_STEP_MS, "bounded");
        // `step` makes the moves as frequent as a real mouse's.
        let steps = parse("0 step 4\n100 glide 0 0 100 0 100\n").unwrap();
        let moves = steps[0].action.expand(100);
        assert_eq!(moves.len(), 26, "25 moves 4 ms apart, and the start");
        assert_eq!(moves[1].0 - moves[0].0, 4);
        assert!(parse("0 step 0\n").is_err() && parse("0 step 1001\n").is_err());
    }

    /// pdump draws the pointer where the scripted pointer last was; dump
    /// does not.
    #[test]
    fn pdump_takes_the_pointers_last_place() {
        let early = GuiScript::new(parse("50 pdump /tmp/z.ppm\n").unwrap()).due_at(1000);
        assert_eq!(early, [Input::Dump(PathBuf::from("/tmp/z.ppm"), None)], "no pointer placed yet: none drawn");
        let steps = parse("100 move 10 20\n200 pdump /tmp/a.ppm\n300 click 50 60\n400 pdump /tmp/b.ppm\n500 dump /tmp/c.ppm\n").unwrap();
        let mut script = GuiScript::new(steps);
        let dumps: Vec<_> = script.due_at(10_000).into_iter().filter_map(|i| match i {
            Input::Dump(p, at) => Some((p, at)),
            _ => None,
        }).collect();
        assert_eq!(dumps, [(PathBuf::from("/tmp/a.ppm"), Some((10, 20))), (PathBuf::from("/tmp/b.ppm"), Some((50, 60))),
                           (PathBuf::from("/tmp/c.ppm"), None)]);
        assert!(parse("100 pdump\n").is_err(), "a path is needed");
    }

    fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods { Mods { shift, ctrl, alt, ..Mods::default() } }

    /// `caps+` / `num+` are lock states: in every event's modifiers, no
    /// key pressed for them.
    #[test]
    fn lock_states_ride_on_every_event() {
        let steps = parse("10 caps+num+shift+click 3 4").unwrap();
        let Action::ModClick { mods, .. } = steps[0].action else { panic!("{steps:?}") };
        assert!(mods.caps && mods.num && mods.shift);
        let events = steps[0].action.expand(0);
        assert_eq!(events.len(), 4, "Shift down, press, release, Shift up");
        match events[0].1 {
            Input::KeyDown { key: Key::Shift, mods } => assert!(mods.caps && mods.num),
            ref e => panic!("{e:?}"),
        }
        match events[3].1 {
            Input::KeyUp { key: Key::Shift, mods } => assert!(mods.caps && !mods.shift),
            ref e => panic!("{e:?}"),
        }
        assert_eq!(parse_key_spec("caps+a").map(|(_, m)| m.caps), Some(true));
    }

    #[test]
    fn next_due_follows_the_script_clock() {
        let mut script = GuiScript::new(parse("100 click 1 2\n500 quit\n").unwrap());
        // Not started: due now, so the first poll runs at once.
        let before = Instant::now();
        assert!(script.next_due().unwrap() >= before);

        let start = Instant::now();
        script.started = Some(start);
        assert_eq!(script.next_due(), Some(start + std::time::Duration::from_millis(100)));
        assert_eq!(script.due_at(100).len(), 2, "press and release");
        assert_eq!(script.next_due(), Some(start + std::time::Duration::from_millis(500)));
        script.due_at(500);
        assert_eq!(script.next_due(), None, "exhausted");
    }

    /// A `key` waits for a drag before it to end; a `dragkey` comes at its
    /// own time, among the drag's moves.
    #[test]
    fn a_dragkey_lands_inside_a_drag() {
        let times = |text: &str| -> (u64, u64) {
            let mut s = GuiScript::new(parse(text).unwrap());
            let events: Vec<(u64, Input)> = s.pending.drain(..).collect();
            let up = events.iter().find(|e| matches!(e.1, Input::MouseUp { .. })).unwrap().0;
            let key = events.iter().find(|e| matches!(e.1, Input::KeyDown { .. })).unwrap().0;
            (key, up)
        };
        let (key, up) = times("0 rdrag 0 0 100 0 1000\n200 key f1\n");
        assert!(key >= up, "key after the release: {key} {up}");
        let (key, up) = times("0 rdrag 0 0 100 0 1000\n200 dragkey f1\n");
        assert!(key < up, "dragkey inside the drag: {key} {up}");
    }

    #[test]
    fn rdrag_holds_the_right_button() {
        let steps = parse("100 rdrag 10 20 50 60\n").unwrap();
        let events = steps[0].action.expand(100);
        assert_eq!(events[0].1, Input::MouseDown { button: Button::Right, x: 10, y: 20 });
        assert!(events[1..events.len() - 1].iter().all(|(_, e)| matches!(e, Input::MouseDrag { button: Button::Right, .. })));
        assert_eq!(events.last().unwrap().1, Input::MouseUp { button: Button::Right, x: 50, y: 60 });
    }

    #[test]
    fn parse_reads_steps_and_orders_them_by_time() {
        let steps = parse("\
            # comment\n\
            \n\
            2600 dump  /tmp/my shots/about.ppm \n\
            800  click 52 62\n\
            2700 quit\n\
            800  click 1 2\n").unwrap();
        assert_eq!(steps, vec![
            Step { at_ms: 800, action: Action::Click { x: 52, y: 62 } },
            Step { at_ms: 800, action: Action::Click { x: 1, y: 2 } },
            Step { at_ms: 2600, action: Action::Dump(PathBuf::from("/tmp/my shots/about.ppm"), false) },
            Step { at_ms: 2700, action: Action::Quit },
        ]);
        assert_eq!(parse("").unwrap(), vec![]);
    }

    #[test]
    fn parse_reads_the_mouse_and_keyboard_actions() {
        let actions: Vec<Action> = parse("\
            1 rclick 300 -4\n\
            2 drag 100 42 400 300\n\
            3 key enter\n\
            4 key alt+f4\n\
            5 text Hello, wörld  日本 \n\
            6   dump   /tmp/a b.ppm\n\
            7 move 12 34\n\
            8 compose にほん\n\
            9 compose\n").unwrap().into_iter().map(|s| s.action).collect();
        assert_eq!(actions, vec![
            Action::RClick { x: 300, y: -4 },
            Action::Drag { x1: 100, y1: 42, x2: 400, y2: 300 },
            Action::Key { key: Key::Enter, mods: Mods::default() },
            Action::Key { key: Key::F(4), mods: mods(false, false, true) },
            Action::Text("Hello, wörld  日本".into()),
            // Runs of blanks before the action do not leak into its argument.
            Action::Dump(PathBuf::from("/tmp/a b.ppm"), false),
            Action::Move { x: 12, y: 34 },
            Action::Compose("にほん".into()),
            Action::Compose(String::new()),
        ]);
        let chord = Action::Chord { x: 1, y: 2 }.expand(5);
        assert_eq!((chord.len(), &chord[1].1), (4, &Input::MouseDown { button: Button::Right, x: 1, y: 2 }));
        assert_eq!(chord[3].1, Input::MouseUp { button: Button::Left, x: 1, y: 2 });
        assert_eq!(parse("5 chord 1 2").unwrap()[0].action, Action::Chord { x: 1, y: 2 });
        assert_eq!(Action::Move { x: 12, y: 34 }.expand(5), vec![(5, Input::MouseMove { x: 12, y: 34 })]);
        assert_eq!(Action::Compose("か".into()).expand(7), vec![(7, Input::TextEditing("か".into()))]);
    }

    #[test]
    fn parse_rejects_malformed_lines_and_names_the_line() {
        for bad in ["soon click 1 2", "10 click 1", "10 click a b", "10 click 1 2 3", "10 move 1", "10 move a b",
                    "10 dump", "10 quit now", "10 drag 1 2", "10",
                    "10 rclick", "10 rclick 1", "10 rclick 1 2 3", "10 rclick x 2",
                    "10 drag", "10 drag 1 2 3", "10 drag 1 2 3 4 5 6", "10 drag 1 2 3 x",
                    "10 key", "10 key nosuchkey", "10 key a b", "10 key super+a",
                    "10 key shift+", "10 key f0", "10 key f13", "10 key f01", "10 key é",
                    "10 key ab", "10 key shift+ctrl",
                    "10 text", "10 text   ", "10 doubleclick 1 2", "-5 quit",
                    "10 shift+click 1", "10 super+click 1 2", "10 +click 1 2", "10 shift+rclick 1", "10 super+rclick 1 2"] {
            let err = parse(&format!("5 quit\n{bad}\n")).unwrap_err();
            assert!(err.starts_with("line 2:"), "{bad:?} → {err}");
            assert!(err.contains(bad.trim()), "the line is quoted: {err}");
        }
        // The message says what is wrong, not only where.
        assert!(parse("1 key bogus").unwrap_err().contains("unknown key"));
        assert!(parse("1 key").unwrap_err().contains("key needs one key name"));
        assert!(parse("1 drag 1 2").unwrap_err().contains("drag needs X1 Y1 X2 Y2"));
        assert!(parse("1 rclick 1").unwrap_err().contains("rclick needs X and Y"));
        assert!(parse("1 text").unwrap_err().contains("text needs a string"));
        assert!(parse("1 fly").unwrap_err().contains("rclick, dblclick, drag, key, dragkey, text"));
        assert!(parse("1 super+click 1 2").unwrap_err().contains("unknown modifier"));
    }

    /// The fingers' times are the script's, whenever they are read.
    #[test]
    fn fingers_tap_rest_and_swipe() {
        let fingers = |line: &str| -> Vec<(u64, u64, Phase, i32, i32)> {
            let steps = parse(line).unwrap_or_else(|e| panic!("{e}"));
            steps[0].action.expand(100).into_iter().map(|(due, i)| match i {
                Input::Finger { at, id, phase, x, y } => { assert_eq!(due, at); (at, id, phase, x, y) }
                other => panic!("{other:?}"),
            }).collect()
        };
        use Phase::{Cancel, Down, Move, Up};
        assert_eq!(fingers("1 tap 5 6"), [(100, 0, Down, 5, 6), (140, 0, Up, 5, 6)]);
        assert_eq!(fingers("1 dbltap 5 6")[2..], [(180, 0, Down, 5, 6), (220, 0, Up, 5, 6)]);
        assert_eq!(fingers("1 hold 5 6 700"), [(100, 0, Down, 5, 6), (800, 0, Up, 5, 6)]);
        assert_eq!(fingers("1 holdtaken 5 6 700"), [(100, 0, Down, 5, 6), (800, 0, Cancel, 5, 6)]);
        let swipe = fingers("1 swipe 0 0 100 50 200");
        assert_eq!((swipe[0], swipe[1].2, *swipe.last().unwrap()), ((100, 0, Down, 0, 0), Move, (300, 0, Up, 100, 50)));
        assert_eq!(swipe[swipe.len() - 2], (300, 0, Move, 100, 50), "there before it lifts");
        let two = fingers("1 swipe2 0 0 0 50 200");
        assert_eq!(two[..2], [(100, 0, Down, 0, 0), (100, 1, Down, FINGERS_APART, 0)]);
        let held = fingers("1 holdswipe 0 0 0 50 200");
        assert!(held[1].0 - held[0].0 > super::super::touch::LONG_PRESS.as_millis() as u64);
        for bad in ["1 tap 5", "1 hold 5 6", "1 hold 5 6 -1", "1 swipe 1 2 3 4"] { assert!(parse(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn modifier_clicks_hold_the_keys_around_the_click() {
        assert_eq!(parse("10 shift+click 3 4\n20 Ctrl+SHIFT+click 5 6").unwrap(), vec![
            Step { at_ms: 10, action: Action::ModClick { x: 3, y: 4, mods: mods(true, false, false) } },
            Step { at_ms: 20, action: Action::ModClick { x: 5, y: 6, mods: mods(true, true, false) } },
        ]);
        let (shift, none) = (mods(true, false, false), Mods::default());
        assert_eq!(Action::ModClick { x: 3, y: 4, mods: shift }.expand(50), vec![
            (50, Input::KeyDown { key: Key::Shift, mods: shift }),
            (50, Input::MouseDown { button: Button::Left, x: 3, y: 4 }),
            (50, Input::MouseUp { button: Button::Left, x: 3, y: 4 }),
            (50, Input::KeyUp { key: Key::Shift, mods: none }),
        ]);
        // The right button too (a lazy drag's pick-up and drop).
        let alt = mods(false, false, true);
        assert_eq!(parse("30 alt+rclick 7 8").unwrap(), vec![
            Step { at_ms: 30, action: Action::ModRClick { x: 7, y: 8, mods: alt } },
        ]);
        assert_eq!(Action::ModRClick { x: 7, y: 8, mods: alt }.expand(60), vec![
            (60, Input::KeyDown { key: Key::Alt, mods: alt }),
            (60, Input::MouseDown { button: Button::Right, x: 7, y: 8 }),
            (60, Input::MouseUp { button: Button::Right, x: 7, y: 8 }),
            (60, Input::KeyUp { key: Key::Alt, mods: none }),
        ]);
    }

    #[test]
    fn key_spec_combines_modifiers_with_names_and_characters() {
        let k = parse_key_spec;
        assert_eq!(k("tab"), Some((Key::Tab, Mods::default())));
        assert_eq!(k("shift+tab"), Some((Key::Tab, mods(true, false, false))));
        assert_eq!(k("Ctrl+ALT+Delete"), Some((Key::Delete, mods(false, true, true))));
        assert_eq!(k("alt+shift+ctrl+f12"), Some((Key::F(12), mods(true, true, true))));
        assert_eq!(k("a"), Some((Key::Char('a'), Mods::default())));
        assert_eq!(k("ctrl+c"), Some((Key::Char('c'), mods(false, true, false))));
        // Characters that need Shift on a US keyboard imply it.
        assert_eq!(k("A"), Some((Key::Char('a'), mods(true, false, false))));
        assert_eq!(k("?"), Some((Key::Char('/'), mods(true, false, false))));
        assert_eq!(k("alt+!"), Some((Key::Char('1'), mods(true, false, true))));
        // `+` is a key too, alone or after a modifier.
        assert_eq!(k("+"), Some((Key::Char('='), mods(true, false, false))));
        assert_eq!(k("ctrl++"), Some((Key::Char('='), mods(true, true, false))));
        assert_eq!(k("ctrl+-"), Some((Key::Char('-'), mods(false, true, false))));
        for bad in ["", "shift", "shift+", "meta+a", "a+b", "tab+shift", "ctrl+nosuch", "ctrl"] {
            assert_eq!(k(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn key_name_table_covers_every_documented_key() {
        for (name, key) in [
            ("enter", Key::Enter), ("tab", Key::Tab), ("esc", Key::Esc),
            ("backspace", Key::Backspace), ("delete", Key::Delete), ("insert", Key::Insert),
            ("left", Key::Left), ("right", Key::Right), ("up", Key::Up), ("down", Key::Down),
            ("home", Key::Home), ("end", Key::End), ("pageup", Key::PageUp),
            ("pagedown", Key::PageDown), ("space", Key::Space),
            ("return", Key::Enter), ("escape", Key::Esc), ("del", Key::Delete),
            ("pgup", Key::PageUp), ("pgdn", Key::PageDown), ("ins", Key::Insert),
            ("PageDown", Key::PageDown), ("ESC", Key::Esc), ("F5", Key::F(5)),
        ] {
            assert_eq!(key_from_name(name), Some((key, false)), "{name}");
        }
        for n in 1..=MAX_FUNCTION_KEY {
            assert_eq!(key_from_name(&format!("f{n}")), Some((Key::F(n), false)));
        }
        for bad in ["f0", "f13", "f1x", "f+1", "f01", "f256", "entr", "", "ß", "日", "shift"] {
            assert_eq!(key_from_name(bad), None, "{bad:?}");
        }
        // Table names are lowercase and unique, or lookups would miss them.
        for (i, (name, _)) in KEY_NAMES.iter().enumerate() {
            assert_eq!(*name, name.to_ascii_lowercase());
            assert!(KEY_NAMES[..i].iter().all(|(n, _)| n != name), "duplicate {name}");
        }
    }

    #[test]
    fn key_for_char_maps_all_printable_ascii_to_a_us_keystroke() {
        assert_eq!(US_SHIFTED.len(), US_UNSHIFTED.len());
        assert_eq!(key_for_char('a'), Some((Key::Char('a'), false)));
        assert_eq!(key_for_char('Z'), Some((Key::Char('z'), true)));
        assert_eq!(key_for_char('7'), Some((Key::Char('7'), false)));
        assert_eq!(key_for_char('&'), Some((Key::Char('7'), true)));
        assert_eq!(key_for_char('"'), Some((Key::Char('\''), true)));
        assert_eq!(key_for_char('\\'), Some((Key::Char('\\'), false)));
        assert_eq!(key_for_char(' '), Some((Key::Space, false)));
        for c in ' '..='~' {
            match key_for_char(c).unwrap_or_else(|| panic!("{c:?} has no keystroke")) {
                (Key::Space, false) => assert_eq!(c, ' '),
                // The key is always named by an unshifted character.
                (Key::Char(k), _) => assert_eq!(key_for_char(k), Some((Key::Char(k), false)), "{c:?}"),
                other => panic!("{c:?} → {other:?}"),
            }
        }
        for c in ['\t', '\n', '\x7f', 'é', '日'] {
            assert_eq!(key_for_char(c), None, "{c:?}");
        }
    }

    #[test]
    fn clicks_expand_to_press_and_release_of_the_right_button() {
        assert_eq!(Action::Click { x: 3, y: 4 }.expand(50), vec![
            (50, Input::MouseDown { button: Button::Left, x: 3, y: 4 }),
            (50, Input::MouseUp { button: Button::Left, x: 3, y: 4 }),
        ]);
        assert_eq!(Action::RClick { x: 3, y: 4 }.expand(50), vec![
            (50, Input::MouseDown { button: Button::Right, x: 3, y: 4 }),
            (50, Input::MouseUp { button: Button::Right, x: 3, y: 4 }),
        ]);
    }

    #[test]
    fn double_clicks_expand_to_a_click_then_a_double_press() {
        assert_eq!(parse("5 dblclick 3 4").unwrap()[0].action, Action::DblClick { button: Button::Left, x: 3, y: 4 });
        assert_eq!(parse("5 mdblclick 3 4\n6 mclick 3 4\n7 mdrag 1 2 3 4").unwrap().iter().map(|s| s.action.clone()).collect::<Vec<_>>(),
                   [Action::DblClick { button: Button::Middle, x: 3, y: 4 }, Action::MClick { x: 3, y: 4 }, Action::MDrag { x1: 1, y1: 2, x2: 3, y2: 4 }]);
        assert!(parse("5 dblclick 3").is_err());
        let button = Button::Left;
        assert_eq!(Action::DblClick { button: Button::Left, x: 3, y: 4 }.expand(50), vec![
            (50, Input::MouseDown { button, x: 3, y: 4 }),
            (50, Input::MouseUp { button, x: 3, y: 4 }),
            (50, Input::MouseDoubleDown { button, x: 3, y: 4 }),
            (50, Input::MouseUp { button, x: 3, y: 4 }),
        ]);
    }

    #[test]
    fn drag_expands_to_press_spaced_moves_and_release() {
        let events = Action::Drag { x1: 100, y1: 40, x2: 300, y2: 140 }.expand(1000);
        assert_eq!(events, vec![
            (1000, Input::MouseDown { button: Button::Left, x: 100, y: 40 }),
            (1020, Input::MouseDrag { button: Button::Left, x: 150, y: 65, dx: 50, dy: 25 }),
            (1040, Input::MouseDrag { button: Button::Left, x: 200, y: 90, dx: 50, dy: 25 }),
            (1060, Input::MouseDrag { button: Button::Left, x: 250, y: 115, dx: 50, dy: 25 }),
            (1080, Input::MouseDrag { button: Button::Left, x: 300, y: 140, dx: 50, dy: 25 }),
            (1100, Input::MouseUp { button: Button::Left, x: 300, y: 140 }),
        ]);
        // The last move always lands exactly on the target, also when the
        // distance does not divide evenly or runs backwards.
        let events = Action::Drag { x1: 10, y1: 10, x2: 3, y2: 11 }.expand(0);
        assert_eq!(events[DRAG_MOVES as usize], (DRAG_MOVES * DRAG_STEP_MS,
            Input::MouseDrag { button: Button::Left, x: 3, y: 11, dx: -2, dy: 1 }));
        // Extreme coordinates must not overflow.
        let events = Action::Drag { x1: i32::MIN, y1: 0, x2: i32::MAX, y2: 0 }.expand(0);
        assert_eq!(events.len(), DRAG_MOVES as usize + 2);
    }

    #[test]
    fn key_expands_to_modifiers_around_the_keystroke() {
        let plain = Mods::default();
        assert_eq!(Action::Key { key: Key::Enter, mods: plain }.expand(7), vec![
            (7, Input::KeyDown { key: Key::Enter, mods: plain }),
            (7, Input::KeyUp { key: Key::Enter, mods: plain }),
        ]);
        let alt = mods(false, false, true);
        assert_eq!(Action::Key { key: Key::F(4), mods: alt }.expand(7), vec![
            (7, Input::KeyDown { key: Key::Alt, mods: alt }),
            (7, Input::KeyDown { key: Key::F(4), mods: alt }),
            (7, Input::KeyUp { key: Key::F(4), mods: alt }),
            (7, Input::KeyUp { key: Key::Alt, mods: plain }),
        ]);
        // Several modifiers go down in one order and come up in the reverse,
        // each event reporting the state it leaves behind.
        let all = mods(true, true, true);
        let events: Vec<Input> = Action::Key { key: Key::Tab, mods: all }.expand(0)
            .into_iter().map(|e| e.1).collect();
        assert_eq!(events, vec![
            Input::KeyDown { key: Key::Ctrl, mods: mods(false, true, false) },
            Input::KeyDown { key: Key::Alt, mods: mods(false, true, true) },
            Input::KeyDown { key: Key::Shift, mods: all },
            Input::KeyDown { key: Key::Tab, mods: all },
            Input::KeyUp { key: Key::Tab, mods: all },
            Input::KeyUp { key: Key::Shift, mods: mods(false, true, true) },
            Input::KeyUp { key: Key::Alt, mods: mods(false, true, false) },
            Input::KeyUp { key: Key::Ctrl, mods: plain },
        ]);
    }

    #[test]
    fn text_expands_to_keystrokes_with_text_input_and_bare_text_for_non_ascii() {
        let plain = Mods::default();
        let shift = mods(true, false, false);
        assert_eq!(Action::Text("aB 日".into()).expand(100), vec![
            (100, Input::KeyDown { key: Key::Char('a'), mods: plain }),
            (100, Input::TextInput("a".into())),
            (100, Input::KeyUp { key: Key::Char('a'), mods: plain }),
            (110, Input::KeyDown { key: Key::Shift, mods: shift }),
            (110, Input::KeyDown { key: Key::Char('b'), mods: shift }),
            (110, Input::TextInput("B".into())),
            (110, Input::KeyUp { key: Key::Char('b'), mods: shift }),
            (110, Input::KeyUp { key: Key::Shift, mods: plain }),
            (120, Input::KeyDown { key: Key::Space, mods: plain }),
            (120, Input::TextInput(" ".into())),
            (120, Input::KeyUp { key: Key::Space, mods: plain }),
            // Non-ASCII: committed text only, the whole character in one event.
            (130, Input::TextInput("日".into())),
        ]);
    }

    #[test]
    fn due_releases_each_event_once_when_its_time_has_come() {
        let mut script = GuiScript::new(parse("100 rclick 1 1\n200 quit\n200 click 2 2\n").unwrap());
        assert!(script.due_at(99).is_empty());
        assert_eq!(script.due_at(100), vec![
            Input::MouseDown { button: Button::Right, x: 1, y: 1 },
            Input::MouseUp { button: Button::Right, x: 1, y: 1 },
        ]);
        assert!(script.due_at(150).is_empty());
        assert_eq!(script.due_at(5000), vec![
            Input::Quit,
            Input::MouseDown { button: Button::Left, x: 2, y: 2 },
            Input::MouseUp { button: Button::Left, x: 2, y: 2 },
        ]);
        assert!(script.due_at(9000).is_empty());
    }

    #[test]
    fn a_drag_is_released_over_several_polls_and_is_never_interleaved() {
        // The click is scheduled in the middle of the drag; it must wait.
        let mut script = GuiScript::new(parse("100 drag 0 0 40 0\n150 click 9 9\n").unwrap());
        assert_eq!(script.due_at(100), vec![Input::MouseDown { button: Button::Left, x: 0, y: 0 }]);
        assert_eq!(script.due_at(120), vec![Input::MouseDrag { button: Button::Left, x: 10, y: 0, dx: 10, dy: 0 }]);
        assert_eq!(script.due_at(165), vec![
            Input::MouseDrag { button: Button::Left, x: 20, y: 0, dx: 10, dy: 0 },
            Input::MouseDrag { button: Button::Left, x: 30, y: 0, dx: 10, dy: 0 },
        ]);
        // A late poll still delivers everything, in order.
        assert_eq!(script.due_at(10_000), vec![
            Input::MouseDrag { button: Button::Left, x: 40, y: 0, dx: 10, dy: 0 },
            Input::MouseUp { button: Button::Left, x: 40, y: 0 },
            Input::MouseDown { button: Button::Left, x: 9, y: 9 },
            Input::MouseUp { button: Button::Left, x: 9, y: 9 },
        ]);
    }

    #[test]
    fn encode_ppm_writes_header_and_rgb_triples() {
        let ppm = encode_ppm(&[0x00FF_8040, 0xFF00_0001], 2, 1);
        assert_eq!(ppm, b"P6\n2 1\n255\n\xFF\x80\x40\x00\x00\x01");
        // A buffer shorter than the header claims is padded, never over-read.
        assert_eq!(encode_ppm(&[0x0012_3456], 2, 1).len(), b"P6\n2 1\n255\n".len() + 6);
    }

    #[test]
    fn wheel_steps_are_parsed_and_expanded() {
        let s = parse("10 wheel 100 200 -2\n").unwrap();
        assert_eq!(s[0].action, Action::Wheel { x: 100, y: 200, steps: -2, h_steps: 0 });
        assert_eq!(s[0].action.expand(10), vec![(10, Input::Wheel { x: 100, y: 200, steps: -2, h_steps: 0 })]);
        assert!(parse("1 wheel 1 2").unwrap_err().contains("wheel needs X Y"));
        assert!(parse("1 wheel 1 2 65").is_err(), "at most 64 notches");
        // Round six: a tilt, right positive, within the same bound.
        let s = parse("10 wheel 100 200 0 -3\n").unwrap();
        assert_eq!(s[0].action, Action::Wheel { x: 100, y: 200, steps: 0, h_steps: -3 });
        assert!(parse("1 wheel 1 2 0 65").is_err(), "at most 64 notches of tilt");
        assert!(parse("1 wheel 1 2 0 1 2").is_err(), "nothing past the tilt");
    }

    #[test]
    fn drops_and_modified_drags_are_parsed_and_expanded() {
        let s = parse("10 drop 5 6 /tmp/a b.txt\n").unwrap();
        assert_eq!(s[0].action, Action::Drop { x: 5, y: 6, path: PathBuf::from("/tmp/a b.txt") });
        assert_eq!(s[0].action.expand(10), vec![(10, Input::Drop { x: 5, y: 6, path: "/tmp/a b.txt".into() })]);
        assert!(parse("1 drop 1 2").unwrap_err().contains("drop needs X Y"));
        assert!(parse("1 drop x 2 /a").is_err());

        let s = parse("100 ctrl+rdrag 1 2 9 2\n").unwrap();
        let ev = s[0].action.expand(100);
        assert!(matches!(ev[0], (100, Input::KeyDown { key: Key::Ctrl, .. })));
        assert!(matches!(ev[1], (100, Input::MouseDown { button: Button::Right, x: 1, y: 2 })));
        let n = ev.len();
        assert!(matches!(ev[n - 2], (_, Input::MouseUp { button: Button::Right, x: 9, y: 2 })));
        assert!(matches!(ev[n - 1], (_, Input::KeyUp { key: Key::Ctrl, .. })), "Ctrl held until the release");
        assert!(ev.windows(2).all(|w| w[0].0 <= w[1].0), "times never decrease");
        assert!(parse("1 hyper+rdrag 1 2 3 4").is_err());
    }
}
