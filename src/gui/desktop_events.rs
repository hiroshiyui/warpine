// SPDX-License-Identifier: GPL-3.0-or-later

//! SDL events ↔ desktop protocol input (ADR-0052). The desktop server turns
//! the host's (or a GUI script's) SDL input events into
//! [`proto::Input`](crate::desktop::proto::Input) for the client it routes
//! them to; the client turns them back into SDL events and handles them
//! exactly as it handles its own window's events.

use sdl3::event::Event;
use sdl3::keyboard::{Keycode, Mod, Scancode};
use sdl3::mouse::{MouseButton, MouseState};

use crate::desktop::proto::{Input, MAX_COORD};

use super::pointer::SystemPointer;
use super::touch::{Act, Button, Finger, Phase};

/// Desktop coordinates of an SDL event, as whole pels within the protocol's
/// range.
fn pel(v: f32) -> i32 {
    (v as i32).clamp(-MAX_COORD, MAX_COORD)
}

/// Who moved the mouse, for SDL's `which`: fingers (`SDL_TOUCH_MOUSEID`).
pub const TOUCH: u32 = u32::MAX;

/// Whether `event` is the mouse's, or made of fingers as if it were.
pub fn is_mouse(event: &Event) -> bool {
    matches!(event, Event::MouseMotion { .. } | Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. } | Event::MouseWheel { .. })
}

/// Whether fingers made mouse event `event`.
pub fn is_touch(event: &Event) -> bool {
    matches!(event, Event::MouseMotion { which: TOUCH, .. } | Event::MouseButtonDown { which: TOUCH, .. }
             | Event::MouseButtonUp { which: TOUCH, .. } | Event::MouseWheel { which: TOUCH, .. })
}

/// The click count of a finger's release the host took back
/// ([`Act::Release`]): what is dragged is not dropped.
pub const CANCELLED: u8 = 0;

/// What stops SDL from making mouse events of a finger's: Warpine tells its
/// gestures apart itself (`touch.rs`). A pen stays the mouse SDL makes of it,
/// and is no finger as well.
pub fn take_fingers_from_sdl() {
    for hint in ["SDL_TOUCH_MOUSE_EVENTS", "SDL_PEN_TOUCH_EVENTS"] { sdl3::hint::set(hint, "0"); }
}

/// The finger's event in SDL event `event`, on a desktop of `size` pels.
pub fn finger(event: &Event, size: (u32, u32)) -> Option<Finger> {
    let (phase, touch_id, finger_id, x, y) = match *event {
        Event::FingerDown { touch_id, finger_id, x, y, .. } => (Phase::Down, touch_id, finger_id, x, y),
        Event::FingerMotion { touch_id, finger_id, x, y, .. } => (Phase::Move, touch_id, finger_id, x, y),
        Event::FingerUp { touch_id, finger_id, x, y, .. } => (Phase::Up, touch_id, finger_id, x, y),
        Event::FingerCanceled { touch_id, finger_id, x, y, .. } => (Phase::Cancel, touch_id, finger_id, x, y),
        _ => return None,
    };
    Some(Finger { id: (touch_id, finger_id), phase, x: x * size.0 as f32, y: y * size.1 as f32 })
}

/// Lines scrolled at `(x, y)` by fingers, as a wheel event.
pub fn scrolled_lines((x, y): (i32, i32), lines: i32, h_lines: i32) -> Event {
    Event::MouseWheel {
        timestamp: 0, window_id: 0, which: TOUCH, x: h_lines as f32, y: lines as f32,
        direction: sdl3::mouse::MouseWheelDirection::Normal,
        mouse_x: x as f32, mouse_y: y as f32, integer_x: h_lines, integer_y: lines,
    }
}

/// The mouse event for what fingers did.
pub fn touch_event(act: Act) -> Event {
    let (timestamp, window_id, which, clicks) = (0, 0, TOUCH, 1);
    let sdl = |b| match b { Button::First => MouseButton::Left, Button::Second => MouseButton::Right };
    match act {
        Act::Move { x, y, dx, dy, held } => Event::MouseMotion {
            timestamp, window_id, which, mousestate: MouseState::from_sdl_state(held.map_or(0, |b| 1 << (sdl(b) as u32 - 1))),
            x: x as f32, y: y as f32, xrel: dx as f32, yrel: dy as f32,
        },
        Act::Press { button, x, y } =>
            Event::MouseButtonDown { timestamp, window_id, which, mouse_btn: sdl(button), clicks, x: x as f32, y: y as f32 },
        Act::Release { button, x, y, cancelled } => Event::MouseButtonUp {
            timestamp, window_id, which, mouse_btn: sdl(button), clicks: if cancelled { CANCELLED } else { clicks }, x: x as f32, y: y as f32,
        },
        Act::Scroll { x, y, lines, h_lines } => scrolled_lines((x, y), lines, h_lines),
    }
}

/// The protocol input for an SDL input event (`None`: not input).
pub fn to_input(event: &Event) -> Option<Input> {
    Some(match event {
        Event::MouseMotion { mousestate, x, y, xrel, yrel, .. } => Input::Motion {
            x: pel(*x), y: pel(*y), dx: pel(*xrel), dy: pel(*yrel), buttons: mousestate.to_sdl_state(), touch: is_touch(event),
        },
        Event::MouseButtonDown { mouse_btn, clicks, x, y, .. } => Input::Button {
            down: true, button: *mouse_btn as u8, clicks: *clicks, x: pel(*x), y: pel(*y), touch: is_touch(event),
        },
        Event::MouseButtonUp { mouse_btn, clicks, x, y, .. } => Input::Button {
            down: false, button: *mouse_btn as u8, clicks: *clicks, x: pel(*x), y: pel(*y), touch: is_touch(event),
        },
        Event::KeyDown { keycode, scancode, keymod, repeat, .. } => Input::Key {
            down: true, scancode: scancode.map_or(0, |s| s as i32), keycode: keycode.map_or(0, |k| k as u32),
            mods: keymod.bits(), repeat: *repeat,
        },
        Event::KeyUp { keycode, scancode, keymod, repeat, .. } => Input::Key {
            down: false, scancode: scancode.map_or(0, |s| s as i32), keycode: keycode.map_or(0, |k| k as u32),
            mods: keymod.bits(), repeat: *repeat,
        },
        Event::TextInput { text, .. } => Input::Text(text.clone()),
        // A composition past the protocol's bound is cut at a character.
        Event::TextEditing { text, start, length, .. } => Input::Compose {
            text: cut_text(text, crate::desktop::proto::MAX_COMPOSE_TEXT), start: *start, length: *length, detail: Box::default(),
        },
        Event::MouseWheel { x, y, integer_x, integer_y, direction, mouse_x, mouse_y, .. } => Input::Wheel {
            x: pel(*mouse_x), y: pel(*mouse_y), steps: wheel_steps(*y, *integer_y, *direction),
            h_steps: wheel_steps(*x, *integer_x, *direction), touch: is_touch(event),
        },
        _ => return None,
    })
}

/// `text` cut to at most `max` bytes, at a character's start.
fn cut_text(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) { end -= 1; }
    text[..end].to_string()
}

/// The SDL event for protocol input `input`; `None` for a drop of host
/// files, which has no SDL event with a position (the client hands it to
/// the program at once, `SdlRenderer::host_drop`).
pub fn to_event(input: &Input) -> Option<Event> {
    let (timestamp, window_id) = (0, 0);
    let which = if matches!(input, Input::Motion { touch: true, .. } | Input::Button { touch: true, .. } | Input::Wheel { touch: true, .. }) { TOUCH } else { 0 };
    Some(match input {
        Input::Motion { x, y, dx, dy, buttons, .. } => Event::MouseMotion {
            timestamp, window_id, which, mousestate: MouseState::from_sdl_state(*buttons),
            x: *x as f32, y: *y as f32, xrel: *dx as f32, yrel: *dy as f32,
        },
        Input::Button { down: true, button, clicks, x, y, .. } => Event::MouseButtonDown {
            timestamp, window_id, which, mouse_btn: MouseButton::from_ll(*button), clicks: *clicks,
            x: *x as f32, y: *y as f32,
        },
        Input::Button { down: false, button, clicks, x, y, .. } => Event::MouseButtonUp {
            timestamp, window_id, which, mouse_btn: MouseButton::from_ll(*button), clicks: *clicks,
            x: *x as f32, y: *y as f32,
        },
        Input::Key { down, scancode, keycode, mods, repeat } => {
            let (keycode, scancode) = (Keycode::from_u32(*keycode), Scancode::from_i32(*scancode));
            let keymod = Mod::from_bits_truncate(*mods);
            if *down {
                Event::KeyDown { timestamp, window_id, keycode, scancode, keymod, repeat: *repeat, which, raw: 0 }
            } else {
                Event::KeyUp { timestamp, window_id, keycode, scancode, keymod, repeat: *repeat, which, raw: 0 }
            }
        }
        Input::Text(text) => Event::TextInput { timestamp, window_id, text: text.clone() },
        Input::Compose { text, start, length, .. } => Event::TextEditing {
            timestamp, window_id, text: text.clone(), start: *start, length: *length,
        },
        Input::Wheel { x, y, steps, h_steps, .. } => Event::MouseWheel {
            timestamp, window_id, which, x: *h_steps as f32, y: *steps as f32,
            direction: sdl3::mouse::MouseWheelDirection::Normal,
            mouse_x: *x as f32, mouse_y: *y as f32, integer_x: *h_steps, integer_y: *steps,
        },
        Input::Drop { .. } => return None,
    })
}

/// The drop of host files `paths` at desktop point `(x, y)`, within the
/// protocol's limits: paths longer than `MAX_DROP_PATH` are left out (a cut
/// path would name another file), at most `MAX_DROP_FILES` are kept;
/// `None` when none is left.
pub fn drop_input(x: i32, y: i32, paths: Vec<String>) -> Option<Input> {
    use crate::desktop::proto::{MAX_DROP_FILES, MAX_DROP_PATH};
    let paths: Vec<String> = paths.into_iter().filter(|p| !p.is_empty() && p.len() <= MAX_DROP_PATH)
        .take(MAX_DROP_FILES).collect();
    (!paths.is_empty()).then_some(Input::Drop { x: pel(x as f32), y: pel(y as f32), paths })
}

/// The notches of an SDL wheel event, up positive (a flipped wheel turned
/// back), within `MAX_WHEEL_STEPS`; a fractional turn counts as one notch.
/// The same for its horizontal tilt (`x`, `integer_x`): right positive,
/// SDL3's convention, a flipped wheel turned back as well.
pub fn wheel_steps(y: f32, integer_y: i32, direction: sdl3::mouse::MouseWheelDirection) -> i32 {
    let n = if integer_y != 0 { integer_y } else if y > 0.0 { 1 } else if y < 0.0 { -1 } else { 0 };
    let n = if matches!(direction, sdl3::mouse::MouseWheelDirection::Flipped) { -n } else { n };
    n.clamp(-crate::desktop::proto::MAX_WHEEL_STEPS, crate::desktop::proto::MAX_WHEEL_STEPS)
}

/// The system pointers by protocol index.
pub const SYSTEM_POINTERS: [SystemPointer; 9] = [
    SystemPointer::Arrow, SystemPointer::Text, SystemPointer::Wait, SystemPointer::Move,
    SystemPointer::SizeNwse, SystemPointer::SizeNesw, SystemPointer::SizeWe, SystemPointer::SizeNs,
    SystemPointer::Illegal,
];

/// The protocol index of system pointer `p`.
pub fn pointer_index(p: SystemPointer) -> u8 {
    SYSTEM_POINTERS.iter().position(|&q| q == p).unwrap_or(0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_events_survive_the_trip_through_the_protocol() {
        let events = [
            Input::Motion { x: 10, y: 20, dx: -1, dy: 2, buttons: 1, touch: true },
            Input::Button { down: true, button: MouseButton::Right as u8, clicks: 2, x: 3, y: 4, touch: true },
            Input::Button { down: false, button: MouseButton::Left as u8, clicks: 1, x: 3, y: 4, touch: false },
            Input::Key { down: true, scancode: Scancode::A as i32, keycode: Keycode::A as u32,
                         mods: Mod::LSHIFTMOD.bits(), repeat: false },
            Input::Key { down: false, scancode: Scancode::F10 as i32, keycode: Keycode::F10 as u32,
                         mods: 0, repeat: true },
            Input::Text("é日".into()),
            Input::Compose { text: "かな".into(), start: 2, length: 0, detail: Box::default() },
            Input::Wheel { x: 5, y: 6, steps: -2, h_steps: 3, touch: false },
            Input::Wheel { x: 5, y: 6, steps: 1, h_steps: 0, touch: true },
        ];
        for input in events {
            assert_eq!(to_event(&input).and_then(|e| to_input(&e)), Some(input.clone()), "{input:?}");
        }
        assert_eq!(to_event(&Input::Drop { x: 0, y: 0, paths: vec!["/a".into()] }), None);
        assert_eq!(to_input(&Event::Quit { timestamp: 0 }), None);
        // A composition past the protocol's bound is cut at a character.
        let long = "あ".repeat(crate::desktop::proto::MAX_COMPOSE_TEXT);
        match to_input(&Event::TextEditing { timestamp: 0, window_id: 0, text: long, start: 0, length: 0 }) {
            Some(Input::Compose { text, .. }) => assert!(text.len() <= crate::desktop::proto::MAX_COMPOSE_TEXT
                                                         && text.chars().all(|c| c == 'あ')),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fingers_are_a_marked_mouse() {
        let down = Event::FingerDown { timestamp: 0, touch_id: 3, finger_id: 4, x: 0.5, y: 0.25, dx: 0.0, dy: 0.0, pressure: 1.0, window_id: 1 };
        assert_eq!(finger(&down, (800, 600)), Some(Finger { id: (3, 4), phase: Phase::Down, x: 400.0, y: 150.0 }));
        assert_eq!(finger(&Event::Quit { timestamp: 0 }, (800, 600)), None);
        let input = |act| to_input(&touch_event(act)).unwrap();
        assert_eq!(input(Act::Press { button: Button::Second, x: 1, y: 2 }),
                   Input::Button { down: true, button: MouseButton::Right as u8, clicks: 1, x: 1, y: 2, touch: true });
        assert_eq!(input(Act::Move { x: 5, y: 6, dx: 4, dy: 3, held: Some(Button::Second) }), Input::Motion { x: 5, y: 6, dx: 4, dy: 3, buttons: 4, touch: true });
        assert_eq!(input(Act::Scroll { x: 1, y: 2, lines: -3, h_lines: 0 }), Input::Wheel { x: 1, y: 2, steps: -3, h_steps: 0, touch: true });
    }

    #[test]
    fn drops_keep_to_the_protocol_limits() {
        use crate::desktop::proto::{MAX_DROP_FILES, MAX_DROP_PATH};
        assert_eq!(drop_input(1, 2, vec![]), None);
        assert_eq!(drop_input(1, 2, vec!["x".repeat(MAX_DROP_PATH + 1)]), None, "a cut path would name another file");
        let Some(Input::Drop { x: 1, y: 2, paths }) = drop_input(1, 2, vec!["/a".into(); MAX_DROP_FILES + 3]) else { panic!() };
        assert_eq!(paths.len(), MAX_DROP_FILES);
    }

    #[test]
    fn system_pointers_have_stable_indices() {
        for (i, p) in SYSTEM_POINTERS.iter().enumerate() {
            assert_eq!(pointer_index(*p) as usize, i);
        }
    }

    #[test]
    fn wheel_notches_count_up_positive() {
        use sdl3::mouse::MouseWheelDirection::{Flipped, Normal};
        assert_eq!(wheel_steps(2.0, 2, Normal), 2);
        assert_eq!(wheel_steps(-1.0, -1, Flipped), 1, "a flipped wheel turned back");
        assert_eq!(wheel_steps(0.25, 0, Normal), 1, "a fractional turn is a notch");
        assert_eq!(wheel_steps(0.0, 0, Normal), 0);
        assert_eq!(wheel_steps(500.0, 500, Normal), crate::desktop::proto::MAX_WHEEL_STEPS);
    }

    /// Round six: the tilt goes through the protocol with the turn, right
    /// positive; a flipped wheel turns its tilt back too.
    #[test]
    fn a_wheels_tilt_crosses_the_protocol() {
        use sdl3::mouse::MouseWheelDirection::Flipped;
        let ev = sdl3::event::Event::MouseWheel {
            timestamp: 0, window_id: 1, which: 0, x: -2.0, y: 0.0, direction: Flipped,
            mouse_x: 7.0, mouse_y: 8.0, integer_x: -2, integer_y: 0,
        };
        match to_input(&ev) {
            Some(crate::desktop::proto::Input::Wheel { steps: 0, h_steps: 2, .. }) => {}
            other => panic!("expected a tilt of 2 right, got {other:?}"),
        }
    }
}
