// SPDX-License-Identifier: GPL-3.0-or-later

//! Fingers as PM's pointer (ADR-0240): taps, long presses, drags and
//! two-finger scrolling told apart, and given as what a mouse would do.
//! Nothing here is SDL's or a program's: points and times go in, the
//! pointer's acts come out.
//!
//! Points are desktop pels from the top left, as the host's events have
//! them.

use std::time::{Duration, Instant};

/// Pels a finger may move and still count as resting.
pub const SLOP: f32 = 10.0;
/// How long a finger rests for button 2.
pub const LONG_PRESS: Duration = Duration::from_millis(500);
/// Pels of movement for one line scrolled.
pub const LINE_PELS: f32 = 16.0;
/// A second tap this soon and this near is put where the first was.
pub const DOUBLE_TAP_TIME: Duration = Duration::from_millis(400);
const DOUBLE_TAP_PELS: i32 = 16;
/// Fingers followed at once; more are no hand's.
const MAX_FINGERS: usize = 10;

/// What a finger did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    /// The host took the finger away (a gesture of its own).
    Cancel,
}

/// A finger's event. `id` is the finger's as long as it is down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finger {
    pub id: (u64, u64),
    pub phase: Phase,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Button 1: chooses.
    First,
    /// Button 2: the context menu, and drag and drop.
    Second,
}

/// What the pointer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Move { x: i32, y: i32, dx: i32, dy: i32, held: Option<Button> },
    Press { button: Button, x: i32, y: i32 },
    /// `cancelled`: the host took the finger away, so what it dragged is
    /// not to be dropped.
    Release { button: Button, x: i32, y: i32, cancelled: bool },
    /// The window at `(x, y)` scrolled by lines: up and to the right
    /// positive, as a wheel's notches.
    Scroll { x: i32, y: i32, lines: i32, h_lines: i32 },
}

type Point = (f32, f32);

fn pels((x, y): Point) -> (i32, i32) { (x as i32, y as i32) }

fn apart(a: Point, b: Point) -> f32 { (a.0 - b.0).hypot(a.1 - b.1) }

/// Lines out of the pels in `carry`, the rest left there.
pub fn whole_lines(carry: &mut f32) -> i32 {
    let lines = (*carry / LINE_PELS).trunc();
    *carry -= lines * LINE_PELS;
    lines as i32
}

/// What the fingers that are down are doing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Doing {
    Nothing,
    /// One finger, down since then, not known yet what for.
    Waiting(Instant),
    /// A button is held by the finger; `still`: it has not moved since.
    Held { button: Button, still: bool },
    /// Two fingers or more: their middle was at `from`, and the window
    /// where they began scrolls.
    Scrolling { from: Point, over: (i32, i32), carry: Point },
    /// Over; the fingers left mean nothing.
    Spent,
}

/// The fingers on the screen.
#[derive(Debug)]
pub struct Touch {
    /// Those that are down, the first one first, and where they are.
    down: Vec<((u64, u64), Point)>,
    doing: Doing,
    /// Where the first finger came down, which its moving is measured from.
    landed: Point,
    /// Where its press is put: there, or where the tap just before was.
    start: Point,
    last_tap: Option<(Instant, Point)>,
    /// Where the pointer was put last.
    at: (i32, i32),
}

impl Default for Touch {
    fn default() -> Self {
        Touch { down: Vec::new(), doing: Doing::Nothing, landed: (0.0, 0.0), start: (0.0, 0.0), last_tap: None, at: (0, 0) }
    }
}

impl Touch {
    /// Whether a finger is down.
    pub fn is_touched(&self) -> bool { !self.down.is_empty() }

    /// When [`Self::tick`] has something to do, if nothing happens before.
    pub fn deadline(&self) -> Option<Instant> {
        match self.doing { Doing::Waiting(since) => Some(since + LONG_PRESS), _ => None }
    }

    /// A finger that rests long enough by `now` presses button 2.
    pub fn tick(&mut self, now: Instant) -> Vec<Act> {
        if self.deadline().is_none_or(|at| now < at) { return Vec::new(); }
        self.doing = Doing::Held { button: Button::Second, still: true };
        let (x, y) = pels(self.start);
        vec![self.moved((x, y), None), Act::Press { button: Button::Second, x, y }]
    }

    /// What `f` at `now` makes the pointer do.
    pub fn finger(&mut self, f: Finger, now: Instant) -> Vec<Act> {
        if !f.x.is_finite() || !f.y.is_finite() { return Vec::new(); }
        // A long press that was due before this event was one.
        let mut acts = self.tick(now);
        acts.extend(match f.phase {
            Phase::Down => self.pressed(f, now),
            Phase::Move => self.went(f),
            Phase::Up | Phase::Cancel => self.lifted(f, now),
        });
        acts
    }

    /// Nothing more may be heard of the fingers that are down: the host has
    /// taken them.
    pub fn forget(&mut self, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        while let Some(&(id, (x, y))) = self.down.first() { acts.extend(self.lifted(Finger { id, phase: Phase::Cancel, x, y }, now)); }
        acts
    }

    fn moved(&mut self, (x, y): (i32, i32), held: Option<Button>) -> Act {
        let (dx, dy) = (x.saturating_sub(self.at.0), y.saturating_sub(self.at.1));
        self.at = (x, y);
        Act::Move { x, y, dx, dy, held }
    }

    fn middle(&self) -> Point {
        let n = self.down.len().max(1) as f32;
        let (x, y) = self.down.iter().fold((0.0, 0.0), |(x, y), (_, p)| (x + p.0, y + p.1));
        (x / n, y / n)
    }

    fn pressed(&mut self, f: Finger, now: Instant) -> Vec<Act> {
        if self.down.len() >= MAX_FINGERS || self.down.iter().any(|(id, _)| *id == f.id) { return Vec::new(); }
        self.down.push((f.id, (f.x, f.y)));
        match self.doing {
            Doing::Nothing => {
                self.landed = (f.x, f.y);
                self.start = match self.last_tap.take() {
                    Some((at, p)) if now.saturating_duration_since(at) <= DOUBLE_TAP_TIME
                        && apart(p, (f.x, f.y)) <= DOUBLE_TAP_PELS as f32 => p,
                    _ => (f.x, f.y),
                };
                self.doing = Doing::Waiting(now);
            }
            Doing::Waiting(_) => {
                let from = self.middle();
                self.doing = Doing::Scrolling { from, over: pels(from), carry: (0.0, 0.0) };
            }
            Doing::Scrolling { over, carry, .. } => self.doing = Doing::Scrolling { from: self.middle(), over, carry },
            Doing::Held { .. } | Doing::Spent => {}
        }
        Vec::new()
    }

    fn went(&mut self, f: Finger) -> Vec<Act> {
        let Some(i) = self.down.iter().position(|(id, _)| *id == f.id) else { return Vec::new() };
        let to = (f.x, f.y);
        self.down[i].1 = to;
        match self.doing {
            Doing::Waiting(_) if apart(self.landed, to) > SLOP => {
                self.doing = Doing::Held { button: Button::First, still: false };
                let (x, y) = pels(self.start);
                vec![self.moved((x, y), None), Act::Press { button: Button::First, x, y }, self.moved(pels(to), Some(Button::First))]
            }
            Doing::Held { still: true, .. } if apart(self.landed, to) <= SLOP => Vec::new(),
            Doing::Held { button, .. } if i == 0 => {
                self.doing = Doing::Held { button, still: false };
                vec![self.moved(pels(to), Some(button))]
            }
            Doing::Scrolling { from, over, mut carry } => {
                let now = self.middle();
                // What is under the fingers goes with them: down shows
                // earlier lines, and to the right what is further left.
                carry.0 -= now.0 - from.0;
                carry.1 += now.1 - from.1;
                let (h_lines, lines) = (whole_lines(&mut carry.0), whole_lines(&mut carry.1));
                self.doing = Doing::Scrolling { from: now, over, carry };
                if (lines, h_lines) == (0, 0) { return Vec::new(); }
                vec![Act::Scroll { x: over.0, y: over.1, lines, h_lines }]
            }
            _ => Vec::new(),
        }
    }

    fn lifted(&mut self, f: Finger, now: Instant) -> Vec<Act> {
        let Some(i) = self.down.iter().position(|(id, _)| *id == f.id) else { return Vec::new() };
        self.down.remove(i);
        let mut acts = Vec::new();
        let mut next = if self.down.is_empty() { Doing::Nothing } else { Doing::Spent };
        match self.doing {
            Doing::Waiting(_) if f.phase == Phase::Up => {
                let (button, (x, y)) = (Button::First, pels(self.start));
                acts = vec![self.moved((x, y), None), Act::Press { button, x, y }, Act::Release { button, x, y, cancelled: false }];
                self.last_tap = Some((now, self.start));
            }
            // (The finger that holds the button is the first.)
            Doing::Held { button, still } if i == 0 => {
                let (x, y) = if still { pels(self.start) } else { self.at };
                acts.push(Act::Release { button, x, y, cancelled: f.phase == Phase::Cancel });
            }
            Doing::Held { .. } => next = self.doing,
            // One finger left of two goes on scrolling.
            Doing::Scrolling { over, carry, .. } if !self.down.is_empty() =>
                next = Doing::Scrolling { from: self.middle(), over, carry },
            _ => {}
        }
        self.doing = next;
        acts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::{First, Second};

    #[test]
    fn fingers_the_host_keeps_to_itself_are_taken_back() {
        let (mut t, now) = (Touch::default(), Instant::now());
        for (id, x) in [(1, 10.0), (2, 90.0)] { t.finger(Finger { id: (1, id), phase: Phase::Down, x, y: 10.0 }, now); }
        assert!(t.forget(now).is_empty() && !t.is_touched(), "two scroll");
        t.finger(Finger { id: (1, 1), phase: Phase::Down, x: 10.0, y: 10.0 }, now);
        t.finger(Finger { id: (1, 1), phase: Phase::Move, x: 60.0, y: 10.0 }, now);
        assert_eq!(t.forget(now), [Act::Release { button: First, x: 60, y: 10, cancelled: true }]);
        assert!(!t.is_touched() && t.deadline().is_none());
    }

    /// Fingers `(ms, finger, phase, x, y)` one after another, and all they
    /// made; the clock runs on to `end`.
    fn run(end: u64, events: &[(u64, u64, Phase, f32, f32)]) -> Vec<Act> {
        let (mut t, start) = (Touch::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        let mut out = Vec::new();
        for &(ms, id, phase, x, y) in events { out.extend(t.finger(Finger { id: (1, id), phase, x, y }, at(ms))); }
        out.extend(t.tick(at(end)));
        out
    }

    /// Without the moves of the pointer nothing held.
    fn acts(end: u64, events: &[(u64, u64, Phase, f32, f32)]) -> Vec<Act> {
        run(end, events).into_iter().filter(|a| !matches!(a, Act::Move { held: None, .. })).collect()
    }

    use Phase::{Cancel, Down, Move, Up};

    #[test]
    fn a_tap_is_a_click_where_the_finger_came_down() {
        assert_eq!(run(900, &[(0, 1, Down, 50.6, 60.0), (30, 1, Move, 55.0, 63.0), (80, 1, Up, 55.0, 63.0)]),
                   [Act::Move { x: 50, y: 60, dx: 50, dy: 60, held: None }, Act::Press { button: First, x: 50, y: 60 },
                    Act::Release { button: First, x: 50, y: 60, cancelled: false }]);
        assert!(run(900, &[(0, 1, Down, 50.0, 60.0), (80, 1, Cancel, 50.0, 60.0)]).is_empty(), "taken away by the host");
    }

    #[test]
    fn a_second_tap_nearby_is_put_on_the_first() {
        let click = |x, y| [Act::Press { button: First, x, y }, Act::Release { button: First, x, y, cancelled: false }];
        let taps = |ms, x| acts(5000, &[(0, 1, Down, 50.0, 60.0), (50, 1, Up, 50.0, 60.0), (ms, 2, Down, x, 66.0), (ms + 50, 2, Up, x, 66.0)]);
        assert_eq!(taps(200, 60.0), [click(50, 60), click(50, 60)].concat());
        assert_eq!(taps(200, 70.0), [click(50, 60), click(70, 66)].concat(), "too far");
        assert_eq!(taps(700, 60.0), [click(50, 60), click(60, 66)].concat(), "too late");
        // One that trembles, or stays: it is measured from where it is.
        let second = |end, more: &[(u64, u64, Phase, f32, f32)]| acts(end, &[&[(0, 1, Down, 50.0, 60.0), (50, 1, Up, 50.0, 60.0), (200, 2, Down, 64.0, 60.0)], more].concat());
        assert_eq!(second(400, &[(220, 2, Move, 64.5, 61.0), (250, 2, Up, 64.5, 61.0)]), [click(50, 60), click(50, 60)].concat());
        assert_eq!(second(900, &[(800, 2, Move, 65.0, 60.0)])[2..], [Act::Press { button: Second, x: 50, y: 60 }]);
        assert_eq!(second(400, &[(220, 2, Move, 76.0, 60.0)])[2..],
                   [Act::Press { button: First, x: 50, y: 60 }, Act::Move { x: 76, y: 60, dx: 26, dy: 0, held: Some(First) }]);
    }

    #[test]
    fn a_drag_the_host_takes_away_is_no_drop() {
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (20, 1, Move, 30.0, 10.0), (40, 1, Phase::Cancel, 30.0, 10.0)]).last(),
                   Some(&Act::Release { button: First, x: 30, y: 10, cancelled: true }));
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (20, 1, Phase::Cancel, 10.0, 10.0)]), []);
    }

    #[test]
    fn a_moving_finger_drags_from_where_it_came_down() {
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (20, 1, Move, 18.0, 10.0), (40, 1, Move, 30.0, 10.0),
                               (900, 1, Move, 40.0, 12.0), (950, 1, Up, 40.0, 12.0)]),
                   [Act::Press { button: First, x: 10, y: 10 }, Act::Move { x: 30, y: 10, dx: 20, dy: 0, held: Some(First) },
                    Act::Move { x: 40, y: 12, dx: 10, dy: 2, held: Some(First) }, Act::Release { button: First, x: 40, y: 12, cancelled: false }]);
    }

    /// Button 2, pressed while the finger still rests; lifted it is a
    /// click whatever the finger trembled, moved it is a drag.
    #[test]
    fn a_long_press_is_button_two() {
        let press = Act::Press { button: Second, x: 10, y: 10 };
        assert_eq!(acts(499, &[(0, 1, Down, 10.0, 10.0)]), []);
        assert_eq!(acts(500, &[(0, 1, Down, 10.0, 10.0)]), [press]);
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (600, 1, Move, 14.0, 12.0), (700, 1, Up, 14.0, 12.0)]),
                   [press, Act::Release { button: Second, x: 10, y: 10, cancelled: false }]);
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (600, 1, Move, 40.0, 10.0), (700, 1, Up, 41.0, 10.0)]),
                   [press, Act::Move { x: 40, y: 10, dx: 30, dy: 0, held: Some(Second) }, Act::Release { button: Second, x: 40, y: 10, cancelled: false }]);
        // The clock was not looked at in between: the same.
        assert_eq!(acts(900, &[(0, 1, Down, 10.0, 10.0), (700, 1, Up, 10.0, 10.0)]), [press, Act::Release { button: Second, x: 10, y: 10, cancelled: false }]);
    }

    #[test]
    fn two_fingers_scroll_what_they_began_on() {
        let scroll = |lines, h_lines| Act::Scroll { x: 120, y: 100, lines, h_lines };
        let two = [(0, 1, Down, 100.0, 100.0), (30, 2, Down, 140.0, 100.0)];
        // Both 40 pels down: 2 lines up, 8 pels kept for later.
        let events = [&two[..], &[(50, 1, Move, 100.0, 140.0), (51, 2, Move, 140.0, 140.0), (60, 1, Move, 100.0, 148.0), (61, 2, Move, 140.0, 148.0)]].concat();
        assert_eq!(acts(5000, &events), [scroll(1, 0), scroll(1, 0), scroll(1, 0)]);
        // To the left: what lies further right.
        let events = [&two[..], &[(50, 1, Move, 60.0, 100.0), (51, 2, Move, 100.0, 100.0)]].concat();
        assert_eq!(acts(5000, &events), [scroll(0, 1), scroll(0, 1)]);
        // One lifted: no jump, the other goes on; then nothing is left.
        let events = [&two[..], &[(50, 2, Up, 140.0, 100.0), (60, 1, Move, 100.0, 84.0), (70, 1, Up, 100.0, 84.0),
                                  (80, 1, Down, 5.0, 5.0), (90, 1, Up, 5.0, 5.0)]].concat();
        assert_eq!(acts(5000, &events), [scroll(-1, 0), Act::Press { button: First, x: 5, y: 5 }, Act::Release { button: First, x: 5, y: 5, cancelled: false }]);
    }

    /// A second finger does not disturb a drag, and what is left of a hand
    /// when it is over does nothing.
    #[test]
    fn other_fingers_leave_a_drag_alone() {
        assert_eq!(acts(5000, &[(0, 1, Down, 10.0, 10.0), (20, 1, Move, 40.0, 10.0), (30, 2, Down, 200.0, 10.0), (40, 2, Move, 300.0, 10.0),
                                (50, 2, Up, 300.0, 10.0), (60, 1, Move, 50.0, 10.0), (65, 2, Down, 200.0, 10.0), (70, 1, Up, 50.0, 10.0),
                                (80, 2, Move, 250.0, 10.0), (900, 2, Up, 250.0, 10.0)]),
                   [Act::Press { button: First, x: 10, y: 10 }, Act::Move { x: 40, y: 10, dx: 30, dy: 0, held: Some(First) },
                    Act::Move { x: 50, y: 10, dx: 10, dy: 0, held: Some(First) }, Act::Release { button: First, x: 50, y: 10, cancelled: false }]);
    }

    /// Whatever comes, each press has its release once no finger is down.
    #[test]
    fn no_button_stays_down() {
        let mut seed = 7u32;
        let mut next = |n: u32| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345); (seed >> 16) % n };
        let (mut t, start) = (Touch::default(), Instant::now());
        let (mut held, mut ms) = (0i32, 0);
        let mut count = |acts: Vec<Act>| for a in acts {
            match a { Act::Press { .. } => held += 1, Act::Release { .. } => held -= 1, _ => {} }
            assert!((0..=1).contains(&held));
        };
        for _ in 0..20_000 {
            ms += u64::from(next(300));
            let phase = [Down, Move, Move, Up, Cancel][next(5) as usize];
            let f = Finger { id: (0, u64::from(next(3))), phase, x: next(60) as f32, y: next(60) as f32 };
            count(t.finger(f, start + Duration::from_millis(ms)));
        }
        for id in 0..3 { count(t.finger(Finger { id: (0, id), phase: Up, x: 0.0, y: 0.0 }, start + Duration::from_millis(ms))); }
        assert_eq!((held, t.down.len(), t.doing), (0, 0, Doing::Nothing));
        assert!(t.finger(Finger { id: (0, 1), phase: Down, x: f32::NAN, y: 0.0 }, start).is_empty());
    }
}
