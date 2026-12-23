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
use crate::gui::menu_fade::{Fade, POP_UP};
use crate::gui::popup_menu::PopupMenu;
use crate::gui::surface::SharedSurface;
use crate::gui::window_effects::{Fate, Homes, State, Window, WindowEffects};
use crate::loader::MutexExt;

/// A frame as the last composite showed it.
pub(super) struct Shown {
    pub placement: FramePlacement,
    pub surface: SharedSurface,
    pub shadow: bool,
    /// Whether it may be animated.
    pub animated: bool,
    pub state: State,
    pub cursor: Option<CursorMark>,
}

/// What a frame minimized since the last composite was shown from: its
/// surface as it was then, and its title and menu bars.
pub(super) struct Before {
    pub surface: SharedSurface,
    pub chrome: ChromeCache,
}

impl Shown {
    fn window(&self) -> Window {
        let p = &self.placement;
        Window { hwnd: p.hwnd, frame: p.frame, shadow: self.shadow, state: self.state, animated: self.animated && p.opaque && p.pulldown.is_empty() }
    }

    /// Its picture at `dp` from `surface`; `None` when that was made smaller
    /// since.
    fn picture(&self, surface: &SharedSurface, chrome: &ChromeCache, dp: f64) -> Option<Picture> {
        let p = &self.placement;
        let whole = {
            let fb = surface.lock_or_recover();
            fb.width as i32 >= p.client.width() && fb.height as i32 >= p.client.height()
        };
        whole.then(|| SceneFrame { placement: p, surface, chrome, cursor: self.cursor, shadow: self.shadow,
                                   animated: true, state: self.state, pose: None }.picture(dp))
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

    /// Frame `hwnd` is on the desktop already: it does not open.
    pub fn settle(&mut self, hwnd: u32) { self.windows.settle(hwnd); }

    /// So is the menu of frame `hwnd`, with `levels` levels.
    pub fn settle_menu(&mut self, hwnd: u32, levels: usize) { self.windows.settle_menu(hwnd, levels); }

    /// Each frame of the last composite not shown any more by its `fate`,
    /// destroyed or hidden, or only as its icon, starts to go from a picture
    /// of it at `dp`, made here, so its surface is let go at once. That of
    /// a `minimized` one is made of what it was.
    pub fn leave(&mut self, fate: &dyn Fn(u32) -> Fate, minimized: &HashMap<u32, Before>, chrome: &HashMap<u32, ChromeCache>, dp: f64) {
        let shown = &self.shown;
        self.windows.leave(fate, &mut |hwnd| {
            let s = shown.iter().find(|s| s.placement.hwnd == hwnd)?;
            match minimized.get(&hwnd) {
                Some(b) => s.picture(&b.surface, &b.chrome, dp),
                None => s.picture(&s.surface, chrome.get(&hwnd)?, dp),
            }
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

    /// What the windows in effects leave and take since last asked.
    pub fn take_damage(&mut self) -> Vec<Rect> { self.windows.take_damage() }

    /// This composite shows `shown`, back to front, on a desktop of size
    /// `desktop`, minimized ones coming from `homes`; the poses of those in
    /// an effect.
    pub fn update(&mut self, shown: Vec<Shown>, desktop: (i32, i32), homes: &Homes) -> HashMap<u32, Pose> {
        self.shown = shown;
        self.windows.update(self.shown.iter().map(Shown::window).collect(), desktop, homes)
    }

    /// The menus of the frames at `placements`, those last given to
    /// [`Self::update`], and the pop-up menu `popup` as they fade in: put
    /// into `placements`, the pop-up menu's returned.
    pub fn fade_menus(&mut self, placements: &mut [FramePlacement], popup: Option<&PopupMenu>) -> Fade {
        let mut open: Vec<(u32, Vec<Rect>)> = placements.iter().map(|p| {
            (p.hwnd, std::iter::once(p.pulldown).chain(p.cascades).take_while(|r| !r.is_empty()).collect())
        }).collect();
        if let Some(m) = popup {
            let at = m.rect();
            open.push((POP_UP, m.parts().iter().map(|r| r.offset(at.x0, at.y0)).collect()));
        }
        self.windows.update_menus(&open);
        for p in placements { p.fade = self.windows.menu(p.hwnd); }
        self.windows.menu(POP_UP)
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
            placement: p.clone(), shadow: true, animated, state: State::Normal, cursor: None,
            surface: Arc::new(Mutex::new(Surface::new(p.client.width() as u32, p.client.height() as u32))),
        }).collect();
        composite_of(e, shown)
    }

    fn composite_of(e: &mut FrameEffects, shown: Vec<Shown>) -> HashMap<u32, Pose> {
        let chrome: HashMap<_, _> = e.shown.iter().map(|s| (s.placement.hwnd, ChromeCache::new())).collect();
        let fate = |h| match shown.iter().find(|s| s.placement.hwnd == h) {
            None => Fate::Gone,
            Some(s) if s.state == State::Icon => Fate::Icon(s.placement.frame),
            Some(_) => Fate::Shown,
        };
        e.leave(&fate, &HashMap::new(), &chrome, 1.0);
        e.update(shown, DESKTOP, &Homes::default())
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
        let of = |p: &FramePlacement, s: &SharedSurface| Shown { placement: p.clone(), surface: s.clone(), shadow: true, animated: true, state: State::Normal, cursor: None };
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

    /// A window that is sized in the middle of an effect goes on from where
    /// its picture is, and ends when it would have; one only moved takes
    /// its picture along.
    #[test]
    fn a_frame_sized_in_an_effect_does_not_jump() {
        let as_state = |p: &FramePlacement, state| Shown {
            placement: p.clone(), shadow: true, animated: true, state, cursor: None,
            surface: Arc::new(Mutex::new(Surface::new(p.client.width() as u32, p.client.height() as u32))),
        };
        let (max, own, sized) = (frame(1, 640, 480), frame(1, 200, 100), frame(1, 300, 60));
        let mut e = FrameEffects::new(true);
        composite_of(&mut e, vec![as_state(&max, State::Maximized)]);
        e.step(ms(500));
        composite_of(&mut e, vec![as_state(&max, State::Maximized)]);
        composite_of(&mut e, vec![as_state(&own, State::Normal)]);
        e.step(ms(40));
        let was = composite_of(&mut e, vec![as_state(&own, State::Normal)])[&1].rect(own.frame);
        let now = composite_of(&mut e, vec![as_state(&sized, State::Normal)])[&1].rect(sized.frame);
        assert_eq!(now, was);
        e.step(ms(140));
        assert!(composite_of(&mut e, vec![as_state(&sized, State::Normal)]).is_empty(), "180 ms in all");
    }

    /// Minimized while it opens, restored on its way to its icon, and
    /// maximized on its way back: each effect goes on from where the last
    /// was, and an icon closed goes at once.
    #[test]
    fn a_frame_minimized_and_restored_does_not_jump() {
        let as_state = |p: &FramePlacement, state| Shown {
            placement: p.clone(), shadow: true, animated: state != State::Icon, state, cursor: None,
            surface: Arc::new(Mutex::new(Surface::new(p.client.width() as u32, p.client.height() as u32))),
        };
        let (a, icon, max) = (frame(1, 200, 100), frame(1, 96, 57), frame(1, 640, 480));
        let mut e = FrameEffects::new(true);
        composite_of(&mut e, vec![as_state(&a, State::Normal)]);
        e.step(ms(40));
        let opening = composite_of(&mut e, vec![as_state(&a, State::Normal)])[&1];
        assert!(composite_of(&mut e, vec![as_state(&icon, State::Icon)]).is_empty(), "the icon is shown at once");
        assert_eq!(e.closing(&[])[0].posed.pose, opening);
        e.step(ms(60));
        composite_of(&mut e, vec![as_state(&icon, State::Icon)]);
        let away = e.closing(&[])[0].posed.pose;
        assert!(away.rect(a.frame).width() < opening.rect(a.frame).width() && away.opacity() < opening.opacity());
        let back = composite_of(&mut e, vec![as_state(&a, State::Normal)]);
        assert_eq!(back[&1], away);
        assert!(e.closing(&[]).is_empty());
        e.step(ms(100));
        let back = composite_of(&mut e, vec![as_state(&a, State::Normal)])[&1].rect(a.frame);
        let larger = composite_of(&mut e, vec![as_state(&max, State::Maximized)])[&1];
        assert_eq!(larger.rect(max.frame), back);
        e.step(ms(500));
        assert!(composite_of(&mut e, vec![as_state(&max, State::Maximized)]).is_empty());
        // From the icon's own place without a Task Bar.
        composite_of(&mut e, vec![as_state(&icon, State::Icon)]);
        e.step(ms(500));
        composite_of(&mut e, vec![as_state(&icon, State::Icon)]);
        assert!(e.closing(&[]).is_empty(), "the picture is let go");
        let out = composite_of(&mut e, vec![as_state(&a, State::Normal)])[&1];
        assert_eq!((out.rect(a.frame), out.opacity()), (icon.frame, 0));
        composite_of(&mut e, vec![as_state(&icon, State::Icon)]);
        e.step(ms(500));
        composite_of(&mut e, vec![as_state(&icon, State::Icon)]);
        composite_of(&mut e, vec![]);
        assert!(e.closing(&[]).is_empty(), "an icon closes at once");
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
