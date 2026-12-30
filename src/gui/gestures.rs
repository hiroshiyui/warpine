// SPDX-License-Identifier: GPL-3.0-or-later
//
// What the operator does with the pointing device beyond single presses and
// releases (ADR-0249): the clicks, motions and chords of the PM Reference's
// general window messages, and what the user asks for with them (a selection,
// an object opened, a name edited, a pop-up menu, a drag). Which of them asks
// for what is in the system values (`SV_SINGLESELECT`, `SV_OPEN` ...: a mouse
// message in the low word, the `KC_*` keys held with it in the high one).
//
// Pure: it is told of presses, moves and releases, and answers with the
// messages to add to those of the buttons themselves.
//
// TODO(unverified): the pages name the messages, not their limits. Warpine's
// own: a click has as long as a double click (`SV_DBLCLKTIME`); the second
// press of a double click makes no click; a message stands for the assignment
// whose keys are held, the one with the most keys of several, other keys
// held or not; after a motion a release asks for no pop-up menu; buttons that
// made a chord make neither clicks nor motions.

use std::time::{Duration, Instant};

use crate::loader::constants::{
    KC_ALT, KC_CTRL, KC_SHIFT, SV_BEGINDRAG, SV_BEGINSELECT, SV_CHORDTIME, SV_CONTEXTMENU, SV_CXCHORD,
    SV_CXMOTIONSTART, SV_CYCHORD, SV_CYMOTIONSTART, SV_DBLCLKTIME, SV_ENDDRAG, SV_ENDSELECT, SV_OPEN, SV_SINGLESELECT,
    SV_TEXTEDIT, WM_BEGINSELECT, WM_BUTTON1CLICK, WM_BUTTON1DBLCLK, WM_BUTTON1DOWN, WM_BUTTON1MOTIONEND,
    WM_BUTTON1MOTIONSTART, WM_BUTTON1UP, WM_CHORD, WM_ENDSELECT, WM_OPEN, WM_SINGLESELECT, WM_TEXTEDIT,
};
use crate::loader::pm_drag::{WM_BEGINDRAG, WM_ENDDRAG};
use crate::loader::pm_input::WM_CONTEXTMENU;

/// The system values that name a mouse message, with what the message asks
/// for then.
const ACTIONS: [(i32, u32); 8] = [
    (SV_SINGLESELECT, WM_SINGLESELECT),
    (SV_OPEN, WM_OPEN),
    (SV_TEXTEDIT, WM_TEXTEDIT),
    (SV_BEGINSELECT, WM_BEGINSELECT),
    (SV_ENDSELECT, WM_ENDSELECT),
    (SV_BEGINDRAG, WM_BEGINDRAG),
    (SV_ENDDRAG, WM_ENDDRAG),
    (SV_CONTEXTMENU, WM_CONTEXTMENU),
];

/// The keys a system value can name with a message.
const KEYS: u32 = KC_SHIFT | KC_CTRL | KC_ALT;

/// How far apart the messages of buttons 1, 2 and 3 are: presses, releases
/// and double clicks, and clicks and motions.
const PER_BUTTON: u32 = 3;

/// The system values gestures are judged by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GestureSettings {
    click: Duration,
    chord: Duration,
    /// How far apart the presses of a chord may be, and how far the pointer
    /// moves with a button held before it is a motion: pels.
    chord_box: (i32, i32),
    motion: (i32, i32),
    /// The assignment of each of [`ACTIONS`].
    actions: [u32; ACTIONS.len()],
}

impl GestureSettings {
    /// Without limits of time, for a scripted session: its steps' times are
    /// the machine's.
    pub fn untimed(self) -> GestureSettings { GestureSettings { click: Duration::MAX, chord: Duration::MAX, ..self } }

    /// From the system values `value` gives.
    pub fn of(value: impl Fn(i32) -> i32) -> GestureSettings {
        let ms = |index| Duration::from_millis(value(index).max(0) as u64);
        GestureSettings {
            click: ms(SV_DBLCLKTIME),
            chord: ms(SV_CHORDTIME),
            chord_box: (value(SV_CXCHORD), value(SV_CYCHORD)),
            motion: (value(SV_CXMOTIONSTART), value(SV_CYMOTIONSTART)),
            actions: ACTIONS.map(|(index, _)| value(index) as u32),
        }
    }

    /// What mouse message `msg` asks for with the keys `held`.
    fn asked_for(&self, msg: u32, held: u32) -> Option<u32> {
        let keys = |spec: u32| (spec >> 16) & KEYS;
        self.actions.iter().zip(ACTIONS)
            .filter(|&(&spec, _)| spec & 0xFFFF == msg && held & keys(spec) == keys(spec))
            .max_by_key(|&(&spec, _)| keys(spec).count_ones())
            .map(|(_, (_, asks))| asks)
    }
}

/// A button held: where and when it went down, in the desktop's coordinates,
/// and the window it was pressed over with the point in it.
#[derive(Clone, Copy, Debug)]
struct Held {
    at: Instant,
    x: i32,
    y: i32,
    over: Option<(u32, i32, i32)>,
    /// The second press of a double click.
    double: bool,
    /// The pointer has moved (`WM_BUTTONnMOTIONSTART` was made).
    moved: bool,
    /// It is part of a chord, or went to something else: no gesture.
    spent: bool,
}

/// Where a made message goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// To the window the button was pressed over, at that point.
    Pressed { hwnd: u32, x: i32, y: i32 },
    /// To the window under the pointer when it is read.
    Pointer,
}

/// A message to post after the button's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Made {
    pub msg: u32,
    /// The button it is made by, 1 to 3.
    pub button: u8,
    pub place: Place,
}

/// The buttons held now, 1 to 3.
#[derive(Debug, Default)]
pub struct Gestures {
    held: [Option<Held>; 3],
}

/// Message `first` (button 1's) for button `number` of 1 to 3.
fn of_button(first: u32, number: u8) -> u32 { first + (u32::from(number) - 1) * PER_BUTTON }

/// `msg`, and what it asks for with the keys `held`.
fn with_asked(made: &mut Vec<Made>, s: &GestureSettings, msg: u32, (button, place): (u8, Place), held: u32) {
    made.push(Made { msg, button, place });
    if let Some(msg) = s.asked_for(msg, held) { made.push(Made { msg, button, place }); }
}

impl Gestures {
    /// Button `number` went down at `(x, y)` over window `over`: `double`
    /// for the second press of a double click, `keys` the `KC_*` held.
    #[allow(clippy::too_many_arguments)]
    pub fn press(&mut self, number: u8, at: Instant, (x, y): (i32, i32), over: Option<(u32, i32, i32)>, double: bool,
                 keys: u32, s: &GestureSettings) -> Vec<Made> {
        let mut made = Vec::new();
        let Some(slot) = self.slot(number) else { return made };
        *slot = Some(Held { at, x, y, over, double, moved: false, spent: false });
        let pressed = of_button(if double { WM_BUTTON1DBLCLK } else { WM_BUTTON1DOWN }, number);
        if let Some(msg) = s.asked_for(pressed, keys) { made.push(Made { msg, button: number, place: Place::Pointer }); }
        // Buttons 1 and 2 down together.
        let [Some(one), Some(two), _] = &mut self.held else { return made };
        let apart = if one.at > two.at { one.at - two.at } else { two.at - one.at };
        if number <= 2 && ![&*one, &*two].iter().any(|h| h.moved || h.spent) && apart <= s.chord
            && (one.x - two.x).abs() <= s.chord_box.0 && (one.y - two.y).abs() <= s.chord_box.1 {
            (one.spent, two.spent) = (true, true);
            with_asked(&mut made, s, WM_CHORD, (number, Place::Pointer), keys);
        }
        made
    }

    /// The pointer moved to `(x, y)`: a held button that has now moved far
    /// enough starts a motion.
    pub fn moved(&mut self, (x, y): (i32, i32), keys: u32, s: &GestureSettings) -> Vec<Made> {
        let mut made = Vec::new();
        for (held, number) in self.held.iter_mut().zip(1u8..) {
            let Some(h) = held.as_mut().filter(|h| !h.moved && !h.spent) else { continue };
            if (x - h.x).abs() < s.motion.0.max(1) && (y - h.y).abs() < s.motion.1.max(1) { continue; }
            h.moved = true;
            if let Some((hwnd, x, y)) = h.over {
                with_asked(&mut made, s, of_button(WM_BUTTON1MOTIONSTART, number), (number, Place::Pressed { hwnd, x, y }), keys);
            }
        }
        made
    }

    /// Button `number` came up. (`WM_BUTTONnUP` itself is posted before.)
    pub fn release(&mut self, number: u8, at: Instant, keys: u32, s: &GestureSettings) -> Vec<Made> {
        let mut made = Vec::new();
        let Some(h) = self.slot(number).and_then(Option::take).filter(|h| !h.spent) else { return made };
        let up = s.asked_for(of_button(WM_BUTTON1UP, number), keys);
        if h.moved {
            // (Pressed over no window, nothing was told of its start.)
            if h.over.is_some() { with_asked(&mut made, s, of_button(WM_BUTTON1MOTIONEND, number), (number, Place::Pointer), keys); }
            if let Some(msg) = up.filter(|&m| m != WM_CONTEXTMENU) { made.push(Made { msg, button: number, place: Place::Pointer }); }
            return made;
        }
        if let Some(msg) = up { made.push(Made { msg, button: number, place: Place::Pointer }); }
        if !h.double && at.saturating_duration_since(h.at) <= s.click {
            with_asked(&mut made, s, of_button(WM_BUTTON1CLICK, number), (number, Place::Pointer), keys);
        }
        made
    }

    /// Whether a button is held.
    pub fn any_held(&self) -> bool { self.held.iter().any(Option::is_some) }

    /// The press of button `number` went to something else: a menu, the
    /// frame's borders, a drag.
    pub fn forget(&mut self, number: u8) {
        if let Some(slot) = self.slot(number) { *slot = None; }
    }

    fn slot(&mut self, number: u8) -> Option<&mut Option<Held>> {
        self.held.get_mut(usize::from(number).checked_sub(1)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::*;

    /// The values with which a program is started.
    fn settings() -> GestureSettings { GestureSettings::of(sys_value) }

    fn names(made: &[Made]) -> Vec<u32> { made.iter().map(|m| m.msg).collect() }

    const OVER: Option<(u32, i32, i32)> = Some((0x55, 7, 8));

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// A press and release in time and place is a click, which selects;
    /// one that took longer is none, and still asks for the pop-up menu.
    #[test]
    fn a_click_selects_and_button_2_asks_for_a_menu() {
        let (mut g, s, t) = (Gestures::default(), settings(), Instant::now());
        assert!(g.press(1, t, (100, 100), OVER, false, 0, &s).is_empty());
        assert_eq!(names(&g.release(1, t + ms(80), 0, &s)), [WM_BUTTON1CLICK, WM_SINGLESELECT]);
        g.press(1, t, (100, 100), OVER, false, 0, &s);
        assert_eq!(names(&g.release(1, t + ms(5000), 0, &s)), [0u32; 0]);
        g.press(2, t, (100, 100), OVER, false, 0, &s);
        assert_eq!(names(&g.release(2, t + ms(80), 0, &s)), [WM_CONTEXTMENU, WM_BUTTON2CLICK]);
        g.press(2, t, (100, 100), OVER, false, 0, &s);
        assert_eq!(names(&g.release(2, t + ms(5000), 0, &s)), [WM_CONTEXTMENU]);
        g.press(3, t, (100, 100), OVER, false, 0, &s);
        assert_eq!(names(&g.release(3, t + ms(80), 0, &s)), [WM_BUTTON3CLICK]);
    }

    /// The second press of a double click opens, and its release is no
    /// click; with Alt a click edits the name instead of selecting.
    #[test]
    fn a_double_click_opens_and_alt_edits_the_name() {
        let (mut g, s, t) = (Gestures::default(), settings(), Instant::now());
        assert_eq!(names(&g.press(1, t, (1, 1), OVER, true, 0, &s)), [WM_OPEN]);
        assert!(g.release(1, t + ms(10), 0, &s).is_empty());
        g.press(1, t, (1, 1), OVER, false, KC_ALT, &s);
        assert_eq!(names(&g.release(1, t + ms(10), KC_ALT, &s)), [WM_BUTTON1CLICK, WM_TEXTEDIT]);
        // Another key takes nothing away from it.
        g.press(1, t, (1, 1), OVER, false, KC_SHIFT, &s);
        assert_eq!(names(&g.release(1, t + ms(10), KC_SHIFT, &s)), [WM_BUTTON1CLICK, WM_SINGLESELECT]);
    }

    /// Far enough with a button held is a motion, told once, from where the
    /// button was pressed; its end is at the release, which is no click and
    /// asks for no menu.
    #[test]
    fn a_motion_starts_once_and_ends_with_the_button() {
        let (mut g, s, t) = (Gestures::default(), settings(), Instant::now());
        let far = 100 + sys_value(SV_CXMOTIONSTART);
        g.press(1, t, (100, 100), OVER, false, 0, &s);
        assert!(g.moved((far - 1, 100), 0, &s).is_empty(), "not far enough");
        let made = g.moved((far, 100), 0, &s);
        assert_eq!(names(&made), [WM_BUTTON1MOTIONSTART, WM_BEGINSELECT]);
        assert!(made.iter().all(|m| m.place == Place::Pressed { hwnd: 0x55, x: 7, y: 8 }));
        assert!(g.moved((far + 50, 100), 0, &s).is_empty(), "once");
        assert_eq!(names(&g.release(1, t + ms(10), 0, &s)), [WM_BUTTON1MOTIONEND, WM_ENDSELECT]);
        g.press(2, t, (100, 100), OVER, false, KC_CTRL, &s);
        assert_eq!(names(&g.moved((100, 200), KC_CTRL, &s)), [WM_BUTTON2MOTIONSTART, WM_BEGINDRAG]);
        assert_eq!(names(&g.release(2, t + ms(10), KC_CTRL, &s)), [WM_BUTTON2MOTIONEND, WM_ENDDRAG]);
        // Pressed over no window, nobody is told.
        g.press(1, t, (100, 100), None, false, 0, &s);
        assert!(g.moved((300, 300), 0, &s).is_empty());
        assert!(g.release(1, t, 0, &s).is_empty());
    }

    /// Buttons 1 and 2 pressed within the chord's time and area are a chord,
    /// and no clicks; later or farther apart they are two buttons.
    #[test]
    fn two_buttons_together_are_a_chord() {
        let (mut g, s, t) = (Gestures::default(), settings(), Instant::now());
        g.press(2, t, (100, 100), OVER, false, 0, &s);
        assert_eq!(names(&g.press(1, t + ms(20), (101, 100), OVER, false, 0, &s)), [WM_CHORD]);
        assert!(g.moved((300, 300), 0, &s).is_empty());
        assert!(g.release(1, t + ms(30), 0, &s).is_empty() && g.release(2, t + ms(30), 0, &s).is_empty());
        g.press(1, t, (100, 100), OVER, false, 0, &s);
        assert!(g.press(2, t + ms(3000), (100, 100), OVER, false, 0, &s).is_empty(), "too late");
        g.forget(1);
        g.press(2, t, (100, 100), OVER, false, 0, &s);
        assert!(g.press(1, t, (400, 100), OVER, false, 0, &s).is_empty(), "too far");
        // Buttons 1 and 3 are none.
        g.forget(2);
        assert!(g.press(3, t, (400, 100), OVER, false, 0, &s).is_empty());
    }

    /// The assignments are the system values', none for 0, and a press that
    /// went to something else makes nothing.
    #[test]
    fn the_assignments_can_be_changed() {
        let t = Instant::now();
        let s = GestureSettings::of(|i| match i {
            SV_OPEN => (WM_CHORD | KC_CTRL << 16) as i32,
            SV_CONTEXTMENU => WM_BUTTON3CLICK as i32,
            SV_SINGLESELECT => 0,
            _ => sys_value(i),
        });
        let mut g = Gestures::default();
        g.press(1, t, (1, 1), OVER, false, 0, &s);
        assert_eq!(names(&g.release(1, t, 0, &s)), [WM_BUTTON1CLICK]);
        g.press(3, t, (1, 1), OVER, false, 0, &s);
        assert_eq!(names(&g.release(3, t, 0, &s)), [WM_BUTTON3CLICK, WM_CONTEXTMENU]);
        g.press(1, t, (1, 1), OVER, false, 0, &s);
        assert_eq!(names(&g.press(2, t, (1, 1), OVER, false, KC_CTRL, &s)), [WM_CHORD, WM_OPEN]);
        g.press(1, t, (1, 1), OVER, false, 0, &s);
        g.forget(1);
        assert!(g.moved((90, 90), 0, &s).is_empty() && g.release(1, t, 0, &s).is_empty());
        assert!(g.press(9, t, (1, 1), OVER, false, 0, &s).is_empty(), "no such button");
    }

    use crate::loader::pm_sysvalue::sys_value;
}
