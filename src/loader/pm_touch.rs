// SPDX-License-Identifier: GPL-3.0-or-later

//! What lies under a finger (ADR-0240): whether it scrolls, and the control
//! a tap beside it was meant for. The gestures themselves are told apart in
//! `gui/touch.rs`, and carried out in `gui/sdl_renderer/touch_press.rs`.

use crate::gui::sdl_renderer::resize_hit_test;

use super::constants::{FID_HORZSCROLL, FID_VERTSCROLL, SBS_VERT, WM_BUTTON1DOWN, WS_DISABLED, WS_MINIMIZED};
use super::pm_helpview::HELP_VIEW_CLASS;
use super::pm_types::{OS2Window, WindowManager};
use super::{pm_combo, pm_container, pm_controls, pm_scrollbar, pm_slider, pm_spin, pm_valueset};

/// How far beside a control a tap still means it, in pels.
pub const NEAR_MISS: i32 = 12;
/// The controls of a dialog a tap beside them means.
const TAPPED: [&str; 8] = ["WC_BUTTON", pm_controls::CLASS_ENTRYFIELD, pm_controls::CLASS_LISTBOX, pm_combo::CLASS_COMBOBOX,
                           pm_spin::CLASS_SPINBUTTON, pm_scrollbar::CLASS_SCROLLBAR, pm_slider::CLASS_SLIDER, pm_valueset::CLASS_VALUESET];

/// The directions something scrolls in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scrolls {
    pub up_down: bool,
    pub left_right: bool,
}

/// How far from a window's edge a scroll bar still belongs to it, in pels.
const EDGE: i32 = 2;

fn is_vertical(bar: &OS2Window) -> bool { bar.style & SBS_VERT != 0 }

/// Whether `bar` lies along an edge of the window of size `(cx, cy)` it is
/// in, over half of it at least.
fn along_an_edge(bar: &OS2Window, (cx, cy): (i32, i32)) -> bool {
    let (from, wide, all, long, most) = if is_vertical(bar) { (bar.x, bar.cx, cx, bar.cy, cy) } else { (bar.y, bar.cy, cy, bar.cx, cx) };
    (from <= EDGE || from.saturating_add(wide) >= all.saturating_sub(EDGE)) && long >= most / 2
}

impl WindowManager {
    /// Whether, and which way, a finger moving from desktop point `(x, y)`
    /// (bottom-left origin) scrolls what is there.
    pub fn scrolls_at(&self, x: i32, y: i32) -> Scrolls {
        let Some(at) = self.pointer_target(WM_BUTTON1DOWN, x, y).filter(|t| !t.held) else { return Scrolls::default() };
        if self.pulldown_open(at.frame) || self.is_vio_window(at.frame) { return Scrolls::default(); }
        // A frame stands for its client; what is beside that does not scroll.
        if at.hwnd == at.frame {
            let beside = self.client_view(at.frame).is_some_and(|(_, _, cx, cy)| !(0..cx).contains(&at.x) || !(0..cy).contains(&at.y));
            if beside || self.on_chrome(at.frame, x, y) { return Scrolls::default(); }
        }
        let bars = self.bars_of(at.hwnd);
        let has = |vertical| bars.iter().any(|b| is_vertical(b) == vertical);
        let found = Scrolls { up_down: has(true), left_right: has(false) };
        match self.get_window(at.hwnd) {
            Some(w) if w.class_name == pm_controls::CLASS_LISTBOX => Scrolls { up_down: self.list_rows_hidden(w) > 0, ..found },
            // Along its lines a finger selects.
            Some(w) if w.class_name == pm_controls::CLASS_MLE => Scrolls { left_right: false, ..found },
            _ => found,
        }
    }

    /// Whether desktop point `(x, y)`, on frame `frame`, is on its title
    /// bar, its menu bar or its sizing border.
    fn on_chrome(&self, frame: u32, x: i32, y: i32) -> bool {
        let (Some(w), Some(shape)) = (self.get_window(frame), self.frame_shape(frame)) else { return false };
        w.style & WS_MINIMIZED != 0
            || y >= w.y.saturating_add(w.cy).saturating_sub(shape.title_h + shape.menu_h)
            || resize_hit_test(w.x, w.y, w.cx, w.cy, w.frame_flags, x, y).is_some()
    }

    /// The scroll bars window `hwnd` (a frame stands for its client) scrolls
    /// by, those with nothing to scroll left out: its frame's, those of a
    /// control that has its own, and else those along its edges. A scroll
    /// bar elsewhere in a window chooses a value.
    fn bars_of(&self, hwnd: u32) -> Vec<&OS2Window> {
        let hwnd = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
        let Some(w) = self.get_window(hwnd) else { return Vec::new() };
        let children = |w: &OS2Window| w.children.clone();
        let mut bars = Vec::new();
        if self.frame_to_client.get(&w.parent) == Some(&hwnd) {
            bars.extend([FID_VERTSCROLL, FID_HORZSCROLL].into_iter().filter_map(|id| self.find_child_by_id(w.parent, id)));
        }
        match w.class_name.as_str() {
            pm_controls::CLASS_MLE | pm_container::CLASS_CONTAINER => bars.extend(children(w)),
            // (Its scroll bar stands beside it.)
            HELP_VIEW_CLASS => bars.extend(self.get_window(w.parent).map(children).unwrap_or_default()),
            _ => bars.extend(children(w).into_iter().filter(|&b| self.get_window(b).is_some_and(|b| along_an_edge(b, (w.cx, w.cy))))),
        }
        bars.into_iter().filter_map(|b| self.get_window(b))
            .filter(|b| b.class_name == pm_scrollbar::CLASS_SCROLLBAR && b.visible && b.style & WS_DISABLED == 0 && b.scrollbar.first < b.scrollbar.last)
            .collect()
    }

    /// The id of the scroll bar by which window `hwnd` scrolls what is at
    /// `at` in it, 0 without one: of two (a split container's) the one
    /// along the part that is there.
    pub(super) fn bar_of(&self, hwnd: u32, vertical: bool, at: (i32, i32)) -> u32 {
        let bars: Vec<_> = self.bars_of(hwnd).into_iter().filter(|b| is_vertical(b) == vertical).collect();
        let along = |b: &&&OS2Window| {
            let (from, long, p) = if vertical { (b.y, b.cy, at.1) } else { (b.x, b.cx, at.0) };
            (from..from.saturating_add(long)).contains(&p)
        };
        bars.iter().find(along).or(bars.first()).map_or(0, |b| b.id)
    }

    /// The rows of list box `w` that its box has no room for.
    pub(super) fn list_rows_hidden(&self, w: &OS2Window) -> usize {
        w.listbox_items.len().saturating_sub(pm_controls::rows_of(w.cy, pm_controls::list_row_h(self, w)))
    }

    /// The point a tap at desktop point `(x, y)` means: on the nearest
    /// control within [`NEAR_MISS`] when it hit only a dialog's background,
    /// else where it is.
    pub fn meant_by_tap(&self, x: i32, y: i32) -> (i32, i32) {
        let missed = self.pointer_target(WM_BUTTON1DOWN, x, y)
            .filter(|t| !t.held && t.hwnd == t.frame && !self.frame_to_client.contains_key(&t.frame));
        let Some(dialog) = missed.map(|t| t.frame).filter(|&d| !self.on_chrome(d, x, y)) else { return (x, y) };
        let Some(w) = self.get_window(dialog) else { return (x, y) };
        let at = self.pointer_local(dialog, x, y);
        let (sx, sy) = self.frame_surface_point(dialog, at.0, at.1);
        // The ways from the point to each control's nearest pel.
        let ways = w.children.iter().filter_map(|&h| {
            let c = self.get_window(h).filter(|c| c.visible && TAPPED.contains(&c.class_name.as_str()))?;
            let (ax, ay, cx, cy) = self.get_abs_rect_in_frame(h);
            let (ay, cy) = match c.combo { Some(_) => (ay.saturating_add(cy).saturating_sub(pm_combo::COMBO_ENTRY_H), pm_combo::COMBO_ENTRY_H), None => (ay, cy) };
            if cx <= 0 || cy <= 0 { return None; }
            // (A program may have put a control anywhere.)
            let way = |p: i32, from: i32, long: i32| p.clamp(from, from.saturating_add(long - 1)).saturating_sub(p);
            Some((way(sx, ax, cx), way(sy, ay, cy), h, c.style & WS_DISABLED != 0))
        });
        let Some((dx, dy, h, disabled)) = ways.min_by_key(|&(dx, dy, ..)| i64::from(dx).pow(2) + i64::from(dy).pow(2)) else { return (x, y) };
        // (A disabled one that was hit is the nearest: nothing else is meant.)
        if disabled || dx.unsigned_abs().max(dy.unsigned_abs()) > NEAR_MISS as u32 { return (x, y); }
        let there = (x + dx, y + dy);
        // Not where something lies over it.
        let hits = self.pointer_target(WM_BUTTON1DOWN, there.0, there.1)
            .is_some_and(|t| t.hwnd == h || self.get_window(t.hwnd).is_some_and(|w| w.parent == h));
        if hits { there } else { (x, y) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{FCF_SIZEBORDER, FCF_TITLEBAR, SBS_HORZ};

    /// A window of `class` in `parent` at `(x, y, cx, cy)`.
    fn add(wm: &mut WindowManager, class: &str, parent: u32, (x, y, cx, cy): (i32, i32, i32, i32)) -> u32 {
        let hmq = wm.get_window(parent).map_or(1, |w| w.hmq);
        let h = wm.create_window(class.into(), parent, hmq);
        let w = wm.get_window_mut(h).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (x, y, cx, cy, true);
        h
    }

    /// A standard frame at `(0, 0)`, 300 pels each way, its client below a
    /// title bar of 20.
    fn frame() -> (WindowManager, u32, u32) {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let f = wm.create_window("App".into(), 0, hmq);
        let c = add(&mut wm, "App", f, (0, 0, 300, 280));
        let w = wm.get_window_mut(f).unwrap();
        (w.cx, w.cy, w.visible) = (300, 300, true);
        wm.frame_to_client.insert(f, c);
        wm.z_push_top(f);
        (wm, f, c)
    }

    fn bar(wm: &mut WindowManager, parent: u32, id: u32, style: u32, at: (i32, i32, i32, i32), last: i16) -> u32 {
        let b = add(wm, "WC_SCROLLBAR", parent, at);
        let w = wm.get_window_mut(b).unwrap();
        (w.id, w.style) = (id, style);
        w.scrollbar.set_range(0, 0, last);
        b
    }

    /// `frame`'s flags and room for a title bar.
    fn give_title_bar(wm: &mut WindowManager, frame: u32) -> i32 {
        wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_SIZEBORDER;
        wm.frame_shape(frame).unwrap().title_h
    }

    const UP_DOWN: Scrolls = Scrolls { up_down: true, left_right: false };
    const NEITHER: Scrolls = Scrolls { up_down: false, left_right: false };

    #[test]
    fn a_client_scrolls_by_its_frames_bars_that_have_a_range() {
        let (mut wm, f, _) = frame();
        assert_eq!(wm.scrolls_at(100, 100), NEITHER);
        let v = bar(&mut wm, f, FID_VERTSCROLL, SBS_VERT, (284, 0, 16, 280), 9);
        let h = bar(&mut wm, f, FID_HORZSCROLL, SBS_HORZ, (0, 0, 284, 16), 0);
        assert_eq!(wm.scrolls_at(100, 100), UP_DOWN, "nothing to scroll sideways");
        assert_eq!(wm.scrolls_at(290, 100), NEITHER, "the bar itself is dragged");
        assert_eq!(wm.scrolls_at(100, 290), NEITHER, "the title bar");
        assert_eq!(wm.scrolls_at(500, 100), NEITHER, "no window");
        wm.get_window_mut(h).unwrap().scrollbar.set_range(0, 0, 5);
        wm.get_window_mut(v).unwrap().style |= WS_DISABLED;
        assert_eq!(wm.scrolls_at(100, 100), Scrolls { up_down: false, left_right: true });
    }

    #[test]
    fn a_text_scrolls_up_and_down_only_and_a_list_when_it_is_long() {
        let (mut wm, f, c) = frame();
        let mle = add(&mut wm, "WC_MLE", c, (0, 0, 100, 100));
        bar(&mut wm, mle, FID_VERTSCROLL, SBS_VERT, (84, 0, 16, 100), 9);
        bar(&mut wm, mle, FID_HORZSCROLL, SBS_HORZ, (0, 0, 84, 16), 9);
        assert_eq!(wm.scrolls_at(40, 50), UP_DOWN, "a finger along a line selects");
        let list = add(&mut wm, "WC_LISTBOX", c, (120, 0, 100, 50));
        wm.get_window_mut(list).unwrap().listbox_items = vec!["a".into(); 2];
        assert_eq!(wm.scrolls_at(150, 20), NEITHER);
        wm.get_window_mut(list).unwrap().listbox_items = vec!["a".into(); 20];
        assert_eq!(wm.scrolls_at(150, 20), UP_DOWN);
        // The help viewer, whose bar stands beside it.
        add(&mut wm, HELP_VIEW_CLASS, c, (0, 120, 100, 100));
        assert_eq!(wm.scrolls_at(50, 150), NEITHER);
        bar(&mut wm, c, 7, SBS_VERT, (100, 120, 16, 100), 9);
        assert_eq!(wm.scrolls_at(50, 150), UP_DOWN);
        // What has the capture has the finger.
        wm.capture_hwnd = f;
        assert_eq!(wm.scrolls_at(150, 20), NEITHER);
    }

    #[test]
    fn only_a_scroll_bar_along_an_edge_scrolls_a_programs_window() {
        let (mut wm, _, c) = frame();
        bar(&mut wm, c, 5, SBS_VERT, (100, 0, 16, 280), 9);
        bar(&mut wm, c, 6, SBS_HORZ, (0, 0, 60, 16), 9);
        assert_eq!(wm.scrolls_at(200, 100), NEITHER, "a value's, and a short one");
        assert_eq!(wm.bar_of(c, true, (200, 100)), 0);
        bar(&mut wm, c, 7, SBS_VERT, (284, 0, 16, 280), 9);
        assert_eq!(wm.scrolls_at(200, 100), UP_DOWN);
        assert_eq!((wm.bar_of(c, true, (200, 100)), wm.bar_of(c, false, (200, 100))), (7, 0));
    }

    #[test]
    fn a_split_container_scrolls_the_part_under_the_finger() {
        let (mut wm, _, c) = frame();
        let cnr = add(&mut wm, pm_container::CLASS_CONTAINER, c, (0, 0, 300, 200));
        for (id, x) in [(pm_container::CID_HSCROLL, 0), (pm_container::CID_RIGHTHSCROLL, 104)] { bar(&mut wm, cnr, id, SBS_HORZ, (x, 0, 100, 16), 9); }
        assert_eq!([50, 150, 250].map(|x| wm.bar_of(cnr, false, (x, 100))),
                   [pm_container::CID_HSCROLL, pm_container::CID_RIGHTHSCROLL, pm_container::CID_HSCROLL], "beside both: the first");
        assert!(wm.scrolls_at(150, 100).left_right);
    }

    /// The help window's build: a dialog with a title bar, and the scroll
    /// bar its own child.
    #[test]
    fn a_dialogs_title_bar_and_border_neither_scroll_nor_miss_a_control() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let d = wm.create_window(WindowManager::DIALOG_CLASS.into(), 0, hmq);
        let w = wm.get_window_mut(d).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (100, 100, 300, 200, true);
        wm.z_push_top(d);
        bar(&mut wm, d, 2, SBS_VERT, (284, 0, 16, 180), 9);
        assert_eq!(wm.scrolls_at(200, 295), UP_DOWN, "no title bar there");
        let title = give_title_bar(&mut wm, d);
        assert!(title > 0);
        add(&mut wm, "WC_BUTTON", d, (20, 200 - title - 20, 80, 20));
        assert_eq!((wm.scrolls_at(200, 299 - title / 2), wm.scrolls_at(200, 200)), (NEITHER, UP_DOWN));
        let above = 300 - title;
        assert_eq!(wm.meant_by_tap(150, above), (150, above), "the title bar's");
        assert_ne!(wm.meant_by_tap(150, above - 24), (150, above - 24), "below the button");
        assert_eq!(wm.meant_by_tap(100, 200), (100, 200), "the border's");
    }

    #[test]
    fn a_control_put_far_away_is_no_harm() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let d = wm.create_window(WindowManager::DIALOG_CLASS.into(), 0, hmq);
        let w = wm.get_window_mut(d).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (100, 100, 300, 200, true);
        wm.z_push_top(d);
        const FAR: i32 = crate::loader::constants::MAX_WINDOW_COORD;
        for at in [(FAR, FAR, FAR, 20), (-FAR, -FAR, 20, FAR)] { add(&mut wm, "WC_BUTTON", d, at); }
        assert_eq!(wm.meant_by_tap(200, 200), (200, 200));
    }

    #[test]
    fn a_tap_beside_a_dialogs_control_means_it() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let d = wm.create_window(WindowManager::DIALOG_CLASS.into(), 0, hmq);
        let w = wm.get_window_mut(d).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (1000, 500, 300, 200, true);
        wm.z_push_top(d);
        assert!(wm.is_top_dialog(d));
        let button = add(&mut wm, "WC_BUTTON", d, (50, 50, 80, 20));
        let other = add(&mut wm, "WC_BUTTON", d, (50, 90, 80, 20));
        let at = |wm: &WindowManager, x, y| { let (x, y) = wm.meant_by_tap(1000 + x, 500 + y); (x - 1000, y - 500) };
        assert_eq!(at(&wm, 60, 60), (60, 60), "on it");
        assert_eq!(at(&wm, 40, 60), (50, 60));
        assert_eq!(at(&wm, 135, 45), (129, 50), "its corner");
        assert_eq!(at(&wm, 60, 78), (60, 69), "the nearer of two");
        assert_eq!(at(&wm, 60, 82), (60, 90));
        assert_eq!(at(&wm, 37, 60), (37, 60), "too far");
        wm.get_window_mut(other).unwrap().style |= WS_DISABLED;
        assert_eq!(at(&wm, 60, 92), (60, 92), "a disabled one that was hit");
        wm.get_window_mut(button).unwrap().visible = false;
        assert_eq!(at(&wm, 40, 60), (40, 60));
        let (wm, ..) = frame();
        assert_eq!(wm.meant_by_tap(100, 100), (100, 100), "a program's own window");
    }
}
