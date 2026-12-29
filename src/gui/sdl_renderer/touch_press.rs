// SPDX-License-Identifier: GPL-3.0-or-later

//! A finger's press of button 1, on its way to the program (ADR-0240). It is
//! held back until the finger moves or lifts: only then is it known whether
//! it scrolls, sizes the frame, drags or clicks. Everything else passes.

use super::*;
use crate::gui::desktop_events::{is_touch, scrolled_lines, CANCELLED};
use crate::gui::touch::{whole_lines, SLOP};
use crate::loader::pm_touch::Scrolls;
use sdl3::mouse::MouseButton;

/// How far inside a sizing border a finger still takes hold of it.
const EDGE_REACH: i32 = 12;

/// What the finger that pressed button 1 is doing.
#[derive(Default, Debug, PartialEq)]
pub(super) enum TouchPress {
    #[default]
    None,
    /// Down, the press (an SDL event) not handed on yet.
    Held(Event),
    /// It scrolls what lies at `over`, `up_down` or along the lines; it was
    /// at `last`, and `carry` pels are not a line yet.
    Scrolling { over: (f32, f32), up_down: bool, last: (f32, f32), carry: f32 },
    /// The program has the press, and all that follows moved by this much.
    Given(f32, f32),
}

fn position(event: &Event) -> Option<(f32, f32)> {
    match *event {
        Event::MouseMotion { x, y, .. } | Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } => Some((x, y)),
        _ => None,
    }
}

fn moved(mut event: Event, (dx, dy): (f32, f32)) -> Event {
    if let Event::MouseMotion { x, y, .. } | Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } = &mut event {
        *x += dx;
        *y += dy;
    }
    event
}

/// Where the frame `(x, y, cx, cy)` with the flags `flags` (bottom-left
/// origin) is taken hold of by a finger that came down at `at` and moves by
/// `(dx, dy)` (up positive): a place on its sizing border, when that is near
/// and the finger moves across it.
fn border_grasped((x, y, cx, cy): (i32, i32, i32, i32), flags: u32, at: (i32, i32), (dx, dy): (i32, i32)) -> Option<(i32, i32)> {
    let (left, right, bottom) = (at.0.saturating_sub(x), x.saturating_add(cx - 1).saturating_sub(at.0), at.1.saturating_sub(y));
    let near = |d: i32| (0..EDGE_REACH).contains(&d);
    let across = (dx < 0 && near(left) || dx > 0 && near(right)) && dx.abs() >= dy.abs()
        || dy < 0 && near(bottom) && dy.abs() >= dx.abs();
    if !across { return None; }
    let to = (if near(left) { x } else if near(right) { x + cx - 1 } else { at.0 }, if near(bottom) { y } else { at.1 });
    resize_hit_test(x, y, cx, cy, flags, to.0, to.1).map(|_| to)
}

/// What lies under the finger, at desktop points with a bottom-left origin.
trait Under {
    /// A menu, a drag or a window with the capture has the press at once.
    fn takes_all(&self) -> bool;
    /// The place on a frame's sizing border the finger means ([`border_grasped`]).
    fn border(&self, at: (i32, i32), way: (i32, i32)) -> Option<(i32, i32)>;
    fn scrolls(&self, at: (i32, i32)) -> Scrolls;
    /// Where a tap there is meant.
    fn meant(&self, at: (i32, i32)) -> (i32, i32);
}

struct Windows<'a> {
    shared: &'a SharedState,
    /// The program's own menu is open, or it moves a frame.
    busy: bool,
}

impl Under for Windows<'_> {
    fn takes_all(&self) -> bool {
        self.busy || self.shared.drag_channel.active() || self.shared.window_mgr.lock_or_recover().capture.hwnd() != 0
    }

    fn border(&self, at: (i32, i32), way: (i32, i32)) -> Option<(i32, i32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(wm.z_hit_test(at.0, at.1)?).filter(|w| w.style & (WS_MINIMIZED | WS_MAXIMIZED) == 0)?;
        border_grasped((w.x, w.y, w.cx, w.cy), w.frame_flags, at, way)
    }

    fn scrolls(&self, at: (i32, i32)) -> Scrolls { self.shared.window_mgr.lock_or_recover().scrolls_at(at.0, at.1) }
    fn meant(&self, at: (i32, i32)) -> (i32, i32) { self.shared.window_mgr.lock_or_recover().meant_by_tap(at.0, at.1) }
}

impl TouchPress {
    /// Forget a press the program has not heard of; whether there was one.
    pub(super) fn forget_unheard(&mut self) -> bool {
        let unheard = matches!(self, TouchPress::Held(_) | TouchPress::Scrolling { .. });
        if unheard { *self = TouchPress::None; }
        unheard
    }

    /// What the finger does after `event`, one of its own, on a desktop
    /// `desk_h` high, and what the program gets for it.
    fn next(self, event: Event, desk_h: i32, under: &impl Under) -> (TouchPress, Vec<Event>) {
        let up = |(x, y): (f32, f32)| (x as i32, desk_h - 1 - y as i32);
        match (&event, self) {
            (&Event::MouseButtonDown { mouse_btn: MouseButton::Left, .. }, _) =>
                if under.takes_all() { (TouchPress::None, vec![event]) } else { (TouchPress::Held(event), Vec::new()) },
            // Moving without a button, it is another: the release of the one
            // before went elsewhere.
            (&Event::MouseMotion { mousestate, .. }, _) if !mousestate.left() => (TouchPress::None, vec![event]),
            (&Event::MouseMotion { x, y, .. }, TouchPress::Held(press)) => {
                let Some(from) = position(&press) else { return (TouchPress::None, vec![event]) };
                let way = (x - from.0, y - from.1);
                // (A finger that trembles.)
                if way.0.abs().max(way.1.abs()) < SLOP / 2.0 { return (TouchPress::Held(press), Vec::new()); }
                let at = up(from);
                if let Some(border) = under.border(at, (way.0 as i32, -way.1 as i32)) {
                    let by = ((border.0 - at.0) as f32, (at.1 - border.1) as f32);
                    return (TouchPress::Given(by.0, by.1), vec![moved(press, by), moved(event, by)]);
                }
                let (scrolls, up_down) = (under.scrolls(at), way.1.abs() >= way.0.abs());
                if if up_down { scrolls.up_down } else { scrolls.left_right } {
                    return TouchPress::Scrolling { over: from, up_down, last: from, carry: 0.0 }.next(event, desk_h, under);
                }
                (TouchPress::Given(0.0, 0.0), vec![press, event])
            }
            (&Event::MouseMotion { x, y, .. }, TouchPress::Scrolling { over, up_down, last, mut carry }) => {
                // What is under the finger goes with it.
                carry += if up_down { y - last.1 } else { last.0 - x };
                let lines = whole_lines(&mut carry);
                let (v, h) = if up_down { (lines, 0) } else { (0, lines) };
                let out = if lines == 0 { Vec::new() } else { vec![scrolled_lines((over.0 as i32, over.1 as i32), v, h)] };
                (TouchPress::Scrolling { over, up_down, last: (x, y), carry }, out)
            }
            (&Event::MouseMotion { .. }, TouchPress::Given(dx, dy)) => (TouchPress::Given(dx, dy), vec![moved(event, (dx, dy))]),
            (&Event::MouseButtonUp { mouse_btn: MouseButton::Left, clicks, .. }, before) => (TouchPress::None, match before {
                TouchPress::Held(_) if clicks == CANCELLED => Vec::new(),
                TouchPress::Held(press) => {
                    let at = position(&press).map_or((0, 0), up);
                    let to = under.meant(at);
                    let by = ((to.0 - at.0) as f32, (at.1 - to.1) as f32);
                    vec![moved(press, by), moved(event, by)]
                }
                TouchPress::Scrolling { .. } => Vec::new(),
                TouchPress::Given(dx, dy) => vec![moved(event, (dx, dy))],
                TouchPress::None => vec![event],
            }),
            (_, before) => (before, vec![event]),
        }
    }
}

impl SdlRenderer {
    /// What the program gets for `event`, in its place.
    pub(super) fn touched(&mut self, shared: &SharedState, event: Event) -> Vec<Event> {
        // (A mouse may be used as well.)
        if !is_touch(&event) { return vec![event]; }
        // The host took the finger: what it drags is not dropped, as by Esc.
        if matches!(event, Event::MouseButtonUp { clicks: CANCELLED, .. }) { shared.drag_channel.cancel(); }
        let before = std::mem::take(&mut self.touch_press);
        let held = matches!(before, TouchPress::Held(_));
        let under = Windows { shared, busy: self.popup.is_some() || self.frame_track.is_some() };
        let (after, out) = before.next(event, self.desktop_size().1 as i32, &under);
        // A press that scrolls is no first click of two.
        if held && matches!(after, TouchPress::Scrolling { .. }) { self.clicks.forget(); }
        self.touch_press = after;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::desktop_events::{touch_event, TOUCH};
    use crate::gui::touch::{Act, Button::First};
    use crate::loader::constants::FCF_SIZEBORDER;

    #[test]
    fn a_border_is_grasped_from_inside_by_moving_across_it() {
        let frame = (100, 200, 300, 150);
        let grasp = |at, way| border_grasped(frame, FCF_SIZEBORDER, at, way);
        assert_eq!(grasp((110, 270), (-12, 3)), Some((100, 270)), "the left one");
        assert_eq!(grasp((390, 270), (12, 3)), Some((399, 270)));
        assert_eq!(grasp((250, 208), (3, -12)), Some((250, 200)));
        assert_eq!(grasp((392, 209), (9, -12)), Some((399, 200)), "the corner");
        assert_eq!(grasp((110, 270), (12, 3)), None, "away from it");
        assert_eq!(grasp((110, 270), (-3, 12)), None, "along it");
        assert_eq!(grasp((112, 270), (-12, 3)), None, "too far inside");
        assert_eq!(border_grasped(frame, 0, (110, 270), (-12, 3)), None, "no such border");
    }

    #[test]
    fn a_moved_event_keeps_the_rest() {
        let e = Event::MouseButtonUp { timestamp: 1, window_id: 2, which: TOUCH, mouse_btn: MouseButton::Left, clicks: 2, x: 5.0, y: 6.0 };
        assert_eq!(moved(e, (3.0, -4.0)), Event::MouseButtonUp { timestamp: 1, window_id: 2, which: TOUCH, mouse_btn: MouseButton::Left, clicks: 2, x: 8.0, y: 2.0 });
        assert_eq!(position(&Event::Quit { timestamp: 0 }), None);
    }

    /// A desktop 100 pels high: its left half scrolls up and down, a tap at
    /// its lower edge means one higher, its right edge is a border.
    struct Desk { takes_all: bool }

    impl Under for Desk {
        fn takes_all(&self) -> bool { self.takes_all }
        fn border(&self, at: (i32, i32), way: (i32, i32)) -> Option<(i32, i32)> { (at.0 >= 90 && way.0 > 0).then_some((99, at.1)) }
        fn scrolls(&self, at: (i32, i32)) -> Scrolls { Scrolls { up_down: at.0 < 50, left_right: false } }
        fn meant(&self, at: (i32, i32)) -> (i32, i32) { (at.0, at.1.max(10)) }
    }

    /// What the program gets for `acts`, and what the finger does after.
    fn after(desk: &Desk, acts: &[Act]) -> (TouchPress, Vec<Event>) {
        acts.iter().fold((TouchPress::None, Vec::new()), |(press, mut got), &a| {
            let (press, out) = press.next(touch_event(a), 100, desk);
            got.extend(out);
            (press, got)
        })
    }

    fn press(x: i32, y: i32) -> Act { Act::Press { button: First, x, y } }
    fn drag(x: i32, y: i32) -> Act { Act::Move { x, y, dx: 0, dy: 0, held: Some(First) } }
    fn hover(x: i32, y: i32) -> Act { Act::Move { x, y, dx: 0, dy: 0, held: None } }
    fn release(x: i32, y: i32, cancelled: bool) -> Act { Act::Release { button: First, x, y, cancelled } }
    fn events(acts: &[Act]) -> Vec<Event> { acts.iter().map(|&a| touch_event(a)).collect() }

    #[test]
    fn a_press_waits_until_the_finger_moves_or_lifts() {
        let desk = Desk { takes_all: false };
        assert_eq!(after(&desk, &[hover(60, 20), press(60, 20)]).1, events(&[hover(60, 20)]));
        assert_eq!(after(&desk, &[press(60, 20), drag(62, 21)]).1, [], "it trembles");
        assert_eq!(after(&desk, &[press(60, 20), release(60, 20, false)]), (TouchPress::None, events(&[press(60, 20), release(60, 20, false)])));
        assert_eq!(after(&desk, &[press(60, 95), release(60, 95, false)]).1, events(&[press(60, 89), release(60, 89, false)]), "what it means");
        let dragged = [press(60, 20), drag(70, 20), drag(80, 20), release(80, 20, false)];
        assert_eq!(after(&desk, &dragged), (TouchPress::None, events(&dragged)));
        assert_eq!(after(&desk, &[press(95, 20), drag(105, 20), release(110, 20, false)]).1, events(&[press(99, 20), drag(109, 20), release(114, 20, false)]));
        // Nothing waits for what has the pointer anyway.
        assert_eq!(after(&Desk { takes_all: true }, &[press(10, 20)]), (TouchPress::None, events(&[press(10, 20)])));
    }

    #[test]
    fn a_press_that_scrolls_never_comes() {
        let scroll = |lines| scrolled_lines((10, 20), lines, 0);
        assert_eq!(after(&Desk { takes_all: false }, &[press(10, 20), drag(12, 40), drag(12, 60), drag(12, 20), release(12, 20, false)]),
                   (TouchPress::None, vec![scroll(1), scroll(1), scroll(-2)]));
        // Along the lines it is a drag.
        let along = [press(10, 20), drag(30, 22)];
        assert_eq!(after(&Desk { takes_all: false }, &along).1, events(&along));
    }

    /// The release went to another program's menu: the press is over, and
    /// no pointer that comes by later presses.
    #[test]
    fn a_press_whose_release_got_lost_is_forgotten() {
        let desk = Desk { takes_all: false };
        assert_eq!(after(&desk, &[press(60, 20), hover(90, 50), drag(95, 50)]), (TouchPress::None, events(&[hover(90, 50), drag(95, 50)])));
        assert_eq!(after(&desk, &[press(60, 20), release(60, 20, true)]), (TouchPress::None, vec![]), "taken back by the host");
        let (mut held, _) = after(&desk, &[press(60, 20)]);
        assert!(held.forget_unheard() && held == TouchPress::None);
        let (mut given, _) = after(&desk, &[press(60, 20), drag(80, 20)]);
        assert!(!given.forget_unheard() && given == TouchPress::Given(0.0, 0.0));
    }
}
