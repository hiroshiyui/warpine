// SPDX-License-Identifier: GPL-3.0-or-later

//! The in-process renderer's side of the window effects (ADR-0216): its
//! frames as `gui::window_effects` sees them, and the last picture of one
//! that has gone, made from its surface.

use std::collections::HashMap;
use std::time::Duration;

use super::compositor::{Closed, Posed, SceneFrame};
use super::{ChromeCache, FramePlacement};
use crate::gui::cursor::CursorMark;
use crate::gui::damage::Rect;
use crate::gui::effects::{Picture, Pose};
use crate::gui::surface::SharedSurface;
use crate::gui::window_effects::{Window, WindowEffects};
use crate::loader::MutexExt;

/// A frame as the last composite showed it.
pub(super) struct Shown {
    pub placement: FramePlacement,
    pub surface: SharedSurface,
    pub shadow: bool,
    /// Whether it may be animated.
    pub animated: bool,
    pub cursor: Option<CursorMark>,
}

impl Shown {
    fn window(&self) -> Window {
        let p = &self.placement;
        Window { hwnd: p.hwnd, frame: p.frame, shadow: self.shadow, animated: self.animated && p.opaque && p.pulldown.is_empty() }
    }

    /// Its picture at `dp`; `None` when its surface was made smaller since.
    fn picture(&self, chrome: &ChromeCache, dp: f64) -> Option<Picture> {
        let p = &self.placement;
        let whole = {
            let fb = self.surface.lock_or_recover();
            fb.width as i32 >= p.client.width() && fb.height as i32 >= p.client.height()
        };
        whole.then(|| SceneFrame { placement: p, surface: &self.surface, chrome, cursor: self.cursor, shadow: self.shadow,
                                   animated: true, pose: None }.picture(dp))
    }
}

/// The effects of an in-process desktop's windows.
pub(super) struct FrameEffects {
    windows: WindowEffects<Picture>,
    /// The frames of the last composite.
    shown: Vec<Shown>,
}

impl FrameEffects {
    /// `stepped`: the clock moves by a GUI script's `effects` lines alone.
    pub fn new(stepped: bool) -> FrameEffects {
        FrameEffects { windows: WindowEffects::new(stepped), shown: Vec::new() }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool { self.windows.due() }

    pub fn step(&mut self, by: Duration) { self.windows.step(by); }

    /// Each frame of the last composite that `is_shown` no more, destroyed or
    /// hidden, starts to fade out from a picture of it at `dp`, made here,
    /// so its surface is let go at once.
    pub fn close_gone(&mut self, is_shown: &dyn Fn(u32) -> bool, chrome: &HashMap<u32, ChromeCache>, dp: f64) {
        let shown = &self.shown;
        self.windows.close_gone(is_shown, &mut |hwnd| {
            shown.iter().find(|s| s.placement.hwnd == hwnd)?.picture(chrome.get(&hwnd)?, dp)
        });
    }

    /// The closed windows to draw among the frames at `placements` (back to
    /// front).
    pub fn closing(&self, placements: &[FramePlacement]) -> Vec<Closed<'_>> {
        let order: Vec<u32> = placements.iter().map(|p| p.hwnd).collect();
        self.windows.closing(&order).into_iter().map(|(below, c)| Closed {
            below, id: c.id, posed: Posed { picture: &c.picture, frame: c.frame, pose: c.pose, shadow: c.shadow },
        }).collect()
    }

    /// What the closed windows' pictures leave and take since last asked.
    pub fn take_damage(&mut self) -> Vec<Rect> { self.windows.take_damage() }

    /// This composite shows `shown`, back to front, on a desktop of size
    /// `desktop`; the poses of those in an effect.
    pub fn update(&mut self, shown: Vec<Shown>, desktop: (i32, i32)) -> HashMap<u32, Pose> {
        self.shown = shown;
        self.windows.update(self.shown.iter().map(Shown::window).collect(), desktop)
    }

    /// Whether `hwnd` must be drawn again although nothing else about it
    /// changed ([`WindowEffects::moved`]).
    pub fn moved(&self, hwnd: u32) -> bool { self.windows.moved(hwnd) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::sdl_renderer::place_frame;
    use crate::gui::surface::Surface;
    use crate::gui::window_effects::{posed_extent, MAX_AREA_DESKTOPS, MAX_CLOSING};
    use std::sync::{Arc, Mutex};

    const DESKTOP: (i32, i32) = (640, 480);

    fn frame(hwnd: u32, cx: i32, cy: i32) -> FramePlacement {
        place_frame(hwnd, 10, 10, cx, cy, (0, 0), (0, None), None, (cx as u32, cy as u32), DESKTOP.1)
    }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// A composite of `frames` (back to front), as the renderer makes one:
    /// the poses it draws.
    fn composite(e: &mut FrameEffects, frames: &[(&FramePlacement, bool)]) -> HashMap<u32, Pose> {
        let shown = frames.iter().map(|&(p, animated)| Shown {
            placement: p.clone(), shadow: true, animated, cursor: None,
            surface: Arc::new(Mutex::new(Surface::new(p.client.width() as u32, p.client.height() as u32))),
        }).collect();
        composite_of(e, shown)
    }

    fn composite_of(e: &mut FrameEffects, shown: Vec<Shown>) -> HashMap<u32, Pose> {
        let chrome: HashMap<_, _> = e.shown.iter().map(|s| (s.placement.hwnd, ChromeCache::new())).collect();
        e.close_gone(&|h| shown.iter().any(|s| s.placement.hwnd == h), &chrome, 1.0);
        e.update(shown, DESKTOP)
    }

    /// A new frame opens, once; when its effect is over it is drawn once
    /// more, whole, and then nothing is due.
    #[test]
    fn a_new_frame_opens_and_comes_to_rest() {
        let mut e = FrameEffects::new(true);
        let a = frame(1, 200, 100);
        let first = composite(&mut e, &[(&a, true)]);
        assert_eq!(first[&1].opacity(), 0);
        assert!(!e.due(), "the clock stands");
        e.step(ms(90));
        assert!(e.due());
        let half = composite(&mut e, &[(&a, true)]);
        assert!((1..255).contains(&half[&1].opacity()));
        assert!(e.moved(1) && !e.moved(2));
        e.step(ms(90));
        assert!(e.due());
        assert!(composite(&mut e, &[(&a, true)]).is_empty());
        assert!(e.moved(1), "drawn whole once more");
        e.step(ms(90));
        assert!(!e.due(), "at rest");
        assert!(composite(&mut e, &[(&a, true)]).is_empty(), "it opens once");
        assert!(!e.moved(1));
    }

    /// The desktop, the Task Bar and minimized frames (not animated), a
    /// frame with an open menu, one not all painted and one far larger
    /// than the desktop or off it are shown at once, and stay so; none of
    /// them fades out either.
    #[test]
    fn some_frames_are_shown_at_once() {
        let mut open_menu = frame(2, 200, 100);
        open_menu.pulldown = Rect::at(0, 0, 10, 10);
        let mut holes = frame(3, 200, 100);
        holes.opaque = false;
        let huge = frame(4, 1281, 100);
        let plain = frame(5, 1280, 100);
        let desk = frame(1, 200, 100);
        let mut away = frame(6, 200, 100);
        away.frame = away.frame.offset(5000, 0);
        let mut e = FrameEffects::new(true);
        let now = [(&desk, false), (&open_menu, true), (&holes, true), (&huge, true), (&away, true), (&plain, true)];
        assert_eq!(composite(&mut e, &now).keys().collect::<Vec<_>>(), [&5]);
        composite(&mut e, &[(&plain, true)]);
        assert!(e.closing(&[]).is_empty());
        let mut e = FrameEffects::new(true);
        composite(&mut e, &[(&holes, true)]);
        let healed = frame(3, 200, 100);
        assert!(composite(&mut e, &[(&healed, true)]).is_empty(), "no effect later");
    }

    /// A frame that goes fades out from a picture of its own, above the
    /// nearest frame that was beneath it; its surface is let go at once,
    /// the picture when the effect ends, its place drawn again each time.
    #[test]
    fn a_closed_frame_fades_out_and_is_let_go() {
        let (a, b, c, d) = (frame(1, 300, 300), frame(2, 200, 100), frame(3, 100, 100), frame(4, 50, 50));
        let surface: SharedSurface = Arc::new(Mutex::new(Surface::new(100, 100)));
        surface.lock().unwrap().buffer.fill(0x12_3456);
        let mut e = FrameEffects::new(true);
        let of = |p: &FramePlacement, s: &SharedSurface| Shown { placement: p.clone(), surface: s.clone(), shadow: true, animated: true, cursor: None };
        let other = || Arc::new(Mutex::new(Surface::new(300, 300)));
        composite_of(&mut e, vec![of(&a, &other()), of(&b, &other()), of(&c, &surface), of(&d, &other())]);
        e.step(ms(200));
        composite_of(&mut e, vec![of(&a, &other()), of(&b, &other()), of(&c, &surface), of(&d, &other())]);
        assert!(!e.due());
        // It and the frame right beneath it go; a new one comes on top.
        let new = frame(5, 60, 60);
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        assert_eq!(Arc::strong_count(&surface), 1, "the surface is let go");
        let places = [a.clone(), d.clone(), new.clone()];
        let drawn = e.closing(&places);
        assert_eq!(drawn.iter().map(|c| (c.below, c.posed.frame, c.posed.pose)).collect::<Vec<_>>(),
                   [(1, b.frame, Pose::WHOLE), (1, c.frame, Pose::WHOLE)], "right above the lowest, in their order");
        assert_eq!(drawn[1].posed.picture.pixels[50 * 100 + 50], 0x12_3456);
        drop(drawn);
        assert_eq!(e.closing(&[]).iter().map(|c| c.below).collect::<Vec<_>>(), [0, 0]);
        let whole = crate::gui::shadow::grown(c.frame);
        assert!(e.take_damage().contains(&whole));
        e.step(ms(75));
        assert!(e.due());
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        let half = e.closing(&places)[1].posed.pose;
        assert!((1..255).contains(&half.opacity()));
        let damage = e.take_damage();
        assert!(damage.contains(&whole) && damage.contains(&posed_extent(c.frame, &half, true)), "where it was and is");
        e.step(ms(75));
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        assert!(e.closing(&[]).is_empty(), "the picture is let go");
        assert!(e.take_damage().contains(&posed_extent(c.frame, &half, true)), "its last place is drawn again");
    }

    /// Closed while opening it goes from where it was, and shown again
    /// while closing it comes back from there: nothing jumps.
    #[test]
    fn an_effect_cut_short_goes_on_from_there() {
        let a = frame(1, 200, 100);
        let mut e = FrameEffects::new(true);
        composite(&mut e, &[(&a, true)]);
        e.step(ms(40));
        let opening = composite(&mut e, &[(&a, true)])[&1];
        composite(&mut e, &[]);
        assert_eq!(e.closing(&[])[0].posed.pose, opening);
        e.step(ms(20));
        composite(&mut e, &[]);
        let closing = e.closing(&[])[0].posed.pose;
        assert!(closing.opacity() < opening.opacity());
        let back = composite(&mut e, &[(&a, true)]);
        assert_eq!(back[&1], closing);
        assert!(e.closing(&[]).is_empty());
    }

    /// A dialog closed first and its owner a moment later: the dialog's
    /// picture stays above the owner's (review of round fifty-three b).
    #[test]
    fn windows_closed_one_after_another_keep_their_order() {
        let (base, owner, dialog) = (frame(1, 300, 300), frame(2, 200, 200), frame(3, 100, 100));
        let mut e = FrameEffects::new(true);
        composite(&mut e, &[(&base, true), (&owner, true), (&dialog, true)]);
        e.step(ms(200));
        composite(&mut e, &[(&base, true), (&owner, true), (&dialog, true)]);
        composite(&mut e, &[(&base, true), (&owner, true)]);
        e.step(ms(20));
        composite(&mut e, &[(&base, true)]);
        let drawn = e.closing(std::slice::from_ref(&base));
        assert_eq!(drawn.iter().map(|c| (c.below, c.posed.frame)).collect::<Vec<_>>(), [(1, owner.frame), (1, dialog.frame)]);
    }

    /// However large the windows, their pictures have a bounded area.
    #[test]
    fn the_pictures_area_is_bounded() {
        let many: Vec<_> = (1..=9).map(|h| frame(h, DESKTOP.0, DESKTOP.1)).collect();
        let shown: Vec<_> = many.iter().map(|p| (p, true)).collect();
        let mut e = FrameEffects::new(true);
        assert_eq!(composite(&mut e, &shown).len(), MAX_AREA_DESKTOPS as usize);
        composite(&mut e, &[]);
        assert_eq!(e.closing(&[]).len(), MAX_AREA_DESKTOPS as usize);
    }

    /// However many windows go at once, only so many pictures are kept.
    #[test]
    fn the_pictures_kept_are_bounded() {
        let many: Vec<_> = (1..=40).map(|h| frame(h, 20, 20)).collect();
        let mut e = FrameEffects::new(true);
        composite(&mut e, &many.iter().map(|p| (p, true)).collect::<Vec<_>>());
        composite(&mut e, &[]);
        assert_eq!(e.closing(&[]).len(), MAX_CLOSING);
    }
}
