// SPDX-License-Identifier: GPL-3.0-or-later
//
// PM's double clicks and swapped buttons, from the system values rather than
// the host's settings.
//
// SDL counts clicks with the host's double-click time and distance; PM's are
// its own system values (`WinQuerySysValue`): `SV_DBLCLKTIME`, the
// "pointing device double-click time", and the "double-click sensitive area"
// `SV_CXDBLCLK` × `SV_CYDBLCLK`. `SV_SWAPBUTTON` is TRUE "if pointing device
// buttons are swapped": the left and right buttons trade places.
// TODO(unverified): the area is centred on the first press; a press after
// a double click starts again (a third quick press is a single click).

use std::time::{Duration, Instant};

use sdl3::mouse::MouseButton;

/// The system values a press is judged by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickSettings {
    /// `SV_DBLCLKTIME`, milliseconds.
    pub time_ms: u32,
    /// `SV_CXDBLCLK` and `SV_CYDBLCLK`, pels.
    pub cx: i32,
    pub cy: i32,
    /// `SV_SWAPBUTTON`.
    pub swap: bool,
}

/// The last press, to judge the next one by.
#[derive(Clone, Copy, Debug)]
struct Press {
    button: MouseButton,
    at: Instant,
    x: i32,
    y: i32,
    /// Whether it was the second press of a double click.
    double: bool,
}

/// Counts presses into single and double clicks.
#[derive(Debug, Default)]
pub struct ClickTracker {
    last: Option<Press>,
}

impl ClickTracker {
    /// The last press was none: it scrolls (ADR-0240).
    pub fn forget(&mut self) { self.last = None; }

    /// A press of `button` at `(x, y)` at time `at`: 2 when it is the second
    /// press of a double click (the same button, within the time and the
    /// area of the first), else 1.
    pub fn press(&mut self, button: MouseButton, at: Instant, x: i32, y: i32, s: &ClickSettings) -> u8 {
        let double = self.last.is_some_and(|p| {
            !p.double && p.button == button
                && at.saturating_duration_since(p.at) <= Duration::from_millis(s.time_ms as u64)
                && (x - p.x).abs() * 2 <= s.cx && (y - p.y).abs() * 2 <= s.cy
        });
        self.last = Some(Press { button, at, x, y, double });
        if double { 2 } else { 1 }
    }
}

/// `button` as PM sees it: left and right traded when `swap`.
pub fn swapped(button: MouseButton, swap: bool) -> MouseButton {
    match (button, swap) {
        (MouseButton::Left, true) => MouseButton::Right,
        (MouseButton::Right, true) => MouseButton::Left,
        (b, _) => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: ClickSettings = ClickSettings { time_ms: 500, cx: 8, cy: 8, swap: false };

    /// Two presses of one button close in time and place make a double
    /// click; a third starts again.
    #[test]
    fn presses_pair_into_double_clicks() {
        let mut t = ClickTracker::default();
        let t0 = Instant::now();
        assert_eq!(t.press(MouseButton::Left, t0, 10, 10, &S), 1);
        assert_eq!(t.press(MouseButton::Left, t0 + Duration::from_millis(200), 13, 7, &S), 2);
        assert_eq!(t.press(MouseButton::Left, t0 + Duration::from_millis(300), 13, 7, &S), 1, "a third press");
        assert_eq!(t.press(MouseButton::Left, t0 + Duration::from_millis(400), 13, 7, &S), 2);
    }

    /// Too late, too far or another button: a single click.
    #[test]
    fn time_area_and_button_must_match() {
        let t0 = Instant::now();
        let second = |b: MouseButton, ms: u64, x: i32, y: i32, s: &ClickSettings| {
            let mut t = ClickTracker::default();
            t.press(MouseButton::Left, t0, 10, 10, s);
            t.press(b, t0 + Duration::from_millis(ms), x, y, s)
        };
        assert_eq!(second(MouseButton::Left, 500, 10, 10, &S), 2, "at the limit");
        assert_eq!(second(MouseButton::Left, 501, 10, 10, &S), 1, "too late");
        assert_eq!(second(MouseButton::Left, 100, 15, 10, &S), 1, "outside the width");
        assert_eq!(second(MouseButton::Left, 100, 10, 5, &S), 1, "outside the height");
        assert_eq!(second(MouseButton::Right, 100, 10, 10, &S), 1, "another button");
        let slow = ClickSettings { time_ms: 900, cx: 40, cy: 40, ..S };
        assert_eq!(second(MouseButton::Left, 800, 25, 25, &slow), 2, "the system values decide");
    }

    #[test]
    fn swapping_trades_left_and_right() {
        assert_eq!(swapped(MouseButton::Left, true), MouseButton::Right);
        assert_eq!(swapped(MouseButton::Right, true), MouseButton::Left);
        assert_eq!(swapped(MouseButton::Middle, true), MouseButton::Middle);
        assert_eq!(swapped(MouseButton::Left, false), MouseButton::Left);
    }
}
