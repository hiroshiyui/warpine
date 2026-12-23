// SPDX-License-Identifier: GPL-3.0-or-later

//! Which windows are in an effect (ADR-0216): the frames of one composite
//! compared with the last one's. How an effect looks is `gui::effects`'s.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::FramePlacement;
use crate::gui::damage::Rect;
use crate::gui::effects::{Clock, Effect, Pose};

/// A frame wider or higher than this many desktops is shown at once: its
/// picture would cost more than its effect is worth.
const MAX_DESKTOPS: i32 = 2;

/// The effects of an in-process desktop's windows.
pub(super) struct WindowEffects {
    clock: Clock,
    /// The frames of the last composite.
    shown: HashSet<u32>,
    opening: HashMap<u32, Effect>,
    /// The frames the last composite drew in an effect.
    posed: HashSet<u32>,
    /// The clock at the last composite.
    drawn_at: Duration,
}

/// Whether frame `p` can be drawn from a picture of itself: all of it
/// painted, no menu open, of a sane size for a desktop `dw` × `dh`.
fn can_pose(p: &FramePlacement, (dw, dh): (i32, i32)) -> bool {
    p.opaque && !p.frame.is_empty() && p.pulldown.is_empty()
        && p.frame.width() <= dw.saturating_mul(MAX_DESKTOPS) && p.frame.height() <= dh.saturating_mul(MAX_DESKTOPS)
}

impl WindowEffects {
    /// `stepped`: the clock moves by a GUI script's `effects` lines alone.
    pub fn new(stepped: bool) -> WindowEffects {
        WindowEffects { clock: Clock::new(stepped), shown: HashSet::new(), opening: HashMap::new(),
                        posed: HashSet::new(), drawn_at: Duration::ZERO }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool {
        !self.opening.is_empty() && self.clock.now() != self.drawn_at
    }

    pub fn step(&mut self, by: Duration) { self.clock.step(by); }

    /// The frames of this composite, each with whether it may be animated:
    /// one that was not there opens. The poses of those in an effect.
    pub fn update(&mut self, frames: &[(&FramePlacement, bool)], desktop: (i32, i32)) -> HashMap<u32, Pose> {
        let now = self.clock.now();
        self.drawn_at = now;
        let mut poses = HashMap::new();
        let mut opening = HashMap::new();
        for &(p, animated) in frames {
            let effect = match self.opening.get(&p.hwnd) {
                Some(e) => *e,
                None if !self.shown.contains(&p.hwnd) => Effect::open(now),
                None => continue,
            };
            // One that cannot be posed is shown whole, from now on.
            if animated && can_pose(p, desktop) && let Some(pose) = effect.pose(now) {
                opening.insert(p.hwnd, effect);
                poses.insert(p.hwnd, pose);
            }
        }
        self.opening = opening;
        self.shown = frames.iter().map(|(p, _)| p.hwnd).collect();
        poses
    }

    /// Whether `hwnd` must be drawn again although nothing else about it
    /// changed: it is in an effect, or was at the last composite. To be
    /// asked once a composite for each frame, then [`Self::drawn`].
    pub fn moved(&self, hwnd: u32, pose: Option<&Pose>) -> bool {
        pose.is_some() || self.posed.contains(&hwnd)
    }

    /// The frames this composite draws in an effect.
    pub fn drawn(&mut self, poses: &HashMap<u32, Pose>) {
        self.posed = poses.keys().copied().collect();
    }
}

/// Everything a frame at `frame` in `pose` paints or shades.
pub(super) fn posed_extent(frame: Rect, pose: &Pose, shadow: bool) -> Rect {
    let r = pose.rect(frame);
    if shadow { crate::gui::shadow::grown(r) } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::sdl_renderer::place_frame;

    const DESKTOP: (i32, i32) = (640, 480);

    fn frame(hwnd: u32, cx: i32, cy: i32) -> FramePlacement {
        place_frame(hwnd, 10, 10, cx, cy, (0, 0), (0, None), None, (cx as u32, cy as u32), DESKTOP.1)
    }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// A new frame opens, once; when its effect is over it is drawn once
    /// more, whole, and then nothing is due.
    #[test]
    fn a_new_frame_opens_and_comes_to_rest() {
        let mut e = WindowEffects::new(true);
        let a = frame(1, 200, 100);
        let first = e.update(&[(&a, true)], DESKTOP);
        assert_eq!(first[&1].opacity(), 0);
        e.drawn(&first);
        assert!(!e.due(), "the clock stands");
        e.step(ms(90));
        assert!(e.due());
        let half = e.update(&[(&a, true)], DESKTOP);
        assert!((1..255).contains(&half[&1].opacity()));
        assert!(e.moved(1, half.get(&1)) && !e.moved(2, None));
        e.drawn(&half);
        e.step(ms(90));
        assert!(e.due());
        let over = e.update(&[(&a, true)], DESKTOP);
        assert!(over.is_empty());
        assert!(e.moved(1, None), "drawn whole once more");
        e.drawn(&over);
        e.step(ms(90));
        assert!(!e.moved(1, None) && !e.due(), "at rest");
        assert!(e.update(&[(&a, true)], DESKTOP).is_empty(), "it opens once");
        // Gone and back: it opens again.
        e.update(&[], DESKTOP);
        assert_eq!(e.update(&[(&a, true)], DESKTOP).len(), 1);
    }

    /// The desktop, the Task Bar and minimized frames (not animated), a
    /// frame with an open menu, one not all painted and one far larger
    /// than the desktop are shown at once, and stay so.
    #[test]
    fn some_frames_are_shown_at_once() {
        let mut open_menu = frame(2, 200, 100);
        open_menu.pulldown = Rect::at(0, 0, 10, 10);
        let mut holes = frame(3, 200, 100);
        holes.opaque = false;
        let huge = frame(4, 1281, 100);
        let plain = frame(5, 1280, 100);
        let desk = frame(1, 200, 100);
        let mut e = WindowEffects::new(true);
        let now = [(&desk, false), (&open_menu, true), (&holes, true), (&huge, true), (&plain, true)];
        assert_eq!(e.update(&now, DESKTOP).keys().collect::<Vec<_>>(), [&5]);
        let healed = frame(3, 200, 100);
        assert_eq!(e.update(&[(&healed, true), (&plain, true)], DESKTOP).len(), 1, "no effect later");
    }
}
