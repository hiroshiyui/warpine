// SPDX-License-Identifier: GPL-3.0-or-later

//! What of a list box is seen (PM Programming Reference, *List Box Control
//! Window Processing*; ADR-0249): its rows, and with `LS_HORZSCROLL` the
//! part of its items a scroll bar at its bottom chooses.
//!
//! * How wide the items are says `LM_SETITEMWIDTH`, the owner of an
//!   `LS_OWNERDRAW` list in the high word of `WM_MEASUREITEM`'s answer, or
//!   else the widest text.
//! * `LN_SCROLL` tells the owner that the items moved sideways.
//! * With `LS_NOADJUSTPOS` the part of an item that fits below the last
//!   whole one is drawn.
//!
//! Warpine's own choices, where the pages are silent (unverified):
//! * the scroll bar is always there, with nothing to scroll when every item
//!   fits;
//! * without `LS_NOADJUSTPOS` a list box keeps its size, too, and only draws
//!   whole items;
//! * a line is [`LINE_STEP`] pels, a page the width of the view;
//! * the arrow keys do not scroll: the page names none that would;
//! * the list of a combination box tells `LN_SCROLL` also when it scrolls
//!   up or down, as `CBN_LBSCROLL`'s page names no direction.

use super::constants::*;
use super::pm_controls::{list_row_h, rows_of, CLASS_LISTBOX, CONTROL_ROWS_TOP_INSET};
use super::pm_types::{OS2Window, WindowManager};
use super::{ApiResult, Loader, MutexExt, CONTROL_TEXT_INSET};
use crate::gui::font::{self, FontSpec};

/// Pels a line command of the scroll bar moves the items.
const LINE_STEP: i32 = 8;
/// The width of the border around the list and its scroll bar.
const BORDER: i32 = 2;
/// The widest item, a limit of `LM_SETITEMWIDTH` (a scroll bar counts in
/// SHORTs).
const MAX_ITEM_WIDTH: i32 = i16::MAX as i32;

/// The sideways view of a list box with `LS_HORZSCROLL`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListView {
    /// Its scroll bar; 0 = the list does not scroll sideways.
    pub bar: u32,
    /// The first pel of the items that is seen.
    pub offset: i32,
    /// The items' width as the program gave it; 0 = by their texts.
    pub item_width: i32,
    /// The widest text and the face it was measured in, until an item
    /// changes.
    pub widest: Option<(FontSpec, i32)>,
}

/// The height the scroll bar of list box `w` takes.
fn bar_h(w: &OS2Window) -> i32 { if w.list_view.bar != 0 { super::pm_mle::MLE_SCROLLBAR_W } else { 0 } }

/// The rows of list box `w` as `(whole, drawn)` for rows `h` high: the
/// second counts a part of a row below them, with `LS_NOADJUSTPOS`.
fn rows(w: &OS2Window, h: i32) -> (usize, usize) {
    let cy = w.cy.saturating_sub(bar_h(w));
    let whole = rows_of(cy, h);
    let left = (cy - CONTROL_ROWS_TOP_INSET - 1).max(0) % h.max(1);
    (whole, whole + usize::from(w.style & LS_NOADJUSTPOS != 0 && left > 0))
}

impl WindowManager {
    /// How many whole items list box `w` shows.
    pub(super) fn list_rows(&self, w: &OS2Window) -> usize { rows(w, list_row_h(self, w)).0 }

    /// How many items list box `w` draws, a part of the last one included.
    pub(super) fn list_rows_drawn(&self, w: &OS2Window) -> usize { rows(w, list_row_h(self, w)).1 }

    /// The rectangle `(x, y, cx, cy)` inside list box `w` its items are
    /// drawn in.
    pub(super) fn list_area(&self, w: &OS2Window) -> (i32, i32, i32, i32) {
        let below = BORDER + bar_h(w);
        (BORDER, below, (w.cx - 2 * BORDER).max(0), (w.cy - below - BORDER).max(0))
    }

    /// Create the scroll bar of new list box `hwnd` with `LS_HORZSCROLL`.
    pub(super) fn build_list_bar(&mut self, hwnd: u32) {
        let Some(hmq) = self.get_window(hwnd)
            .filter(|w| w.class_name == CLASS_LISTBOX && w.style & LS_HORZSCROLL != 0 && w.list_view.bar == 0)
            .map(|w| w.hmq) else { return };
        let bar = self.create_window(super::pm_scrollbar::CLASS_SCROLLBAR.to_string(), hwnd, hmq);
        if let Some(b) = self.get_window_mut(bar) {
            (b.id, b.style, b.owner, b.visible) = (FID_HORZSCROLL, SBS_HORZ | WS_VISIBLE, hwnd, true);
        }
        if let Some(w) = self.get_window_mut(hwnd) { w.list_view.bar = bar; }
        self.layout_list_bar(hwnd);
    }

    /// Place the scroll bar of list box `hwnd` for its size.
    pub(super) fn layout_list_bar(&mut self, hwnd: u32) {
        let Some((bar, cx)) = self.get_window(hwnd).map(|w| (w.list_view.bar, w.cx)).filter(|b| b.0 != 0) else { return };
        if let Some(b) = self.get_window_mut(bar) {
            (b.x, b.y, b.cx, b.cy) = (BORDER, BORDER, (cx - 2 * BORDER).max(0), super::pm_mle::MLE_SCROLLBAR_W);
        }
    }

    /// The items' width of list box `hwnd` and the width that is seen.
    fn list_widths(&mut self, hwnd: u32) -> (i32, i32) {
        let face = self.pres_font(hwnd).unwrap_or_else(FontSpec::system);
        let Some(w) = self.get_window_mut(hwnd) else { return (0, 0) };
        let view = (w.cx - 2 * CONTROL_TEXT_INSET).max(0);
        if w.list_view.item_width > 0 { return (w.list_view.item_width, view); }
        let widest = match w.list_view.widest {
            Some((of, widest)) if of == face => widest,
            _ => w.listbox_items.iter().map(|t| font::text_width(t, face)).max().unwrap_or(0),
        };
        w.list_view.widest = Some((face, widest));
        (widest, view)
    }

    /// Bring list box `hwnd` `offset` pels to the left, as far as its items
    /// go, and its scroll bar with it. Whether it moved.
    fn list_view_to(&mut self, hwnd: u32, offset: i32) -> bool {
        let (items, view) = self.list_widths(hwnd);
        let last = (items - view).max(0);
        let Some(w) = self.get_window_mut(hwnd).filter(|w| w.list_view.bar != 0) else { return false };
        let now = offset.clamp(0, last);
        let moved = std::mem::replace(&mut w.list_view.offset, now) != now;
        let bar = w.list_view.bar;
        self.sync_mle_bar(bar, now, last, (view, items.max(view)));
        moved
    }

    /// The scroll bar of list box `hwnd` follows its items and size (when it
    /// is painted).
    pub(super) fn sync_list_bar(&mut self, hwnd: u32) {
        let Some(offset) = self.get_window(hwnd).filter(|w| w.list_view.bar != 0).map(|w| w.list_view.offset) else { return };
        self.list_view_to(hwnd, offset);
    }

    /// List box `hwnd` was seen to begin with item `before`: when it now
    /// begins with another, the owner of a combination box is told.
    pub(super) fn list_turned(&mut self, hwnd: u32, before: usize) {
        let now = self.get_window(hwnd).map(|w| super::pm_controls::listbox_top(w.top_row, w.listbox_items.len(), self.list_rows(w)));
        if now.is_some_and(|now| now != before) && self.combo_of(hwnd).is_some() {
            self.notify_owner(hwnd, LN_SCROLL, hwnd);
        }
    }
}

impl Loader {
    /// `WM_HSCROLL` to list box `hwnd`, from its scroll bar or the wheel.
    pub(super) fn list_hscroll(&self, hwnd: u32, mp2: u32) -> ApiResult {
        let moved = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let view = wm.list_widths(hwnd).1.max(1);
            let Some(now) = wm.get_window(hwnd).map(|w| w.list_view.offset) else { return ApiResult::Normal(0) };
            let to = match mp2 >> 16 {
                SB_LINELEFT => now - LINE_STEP,
                SB_LINERIGHT => now + LINE_STEP,
                SB_PAGELEFT => now.saturating_sub(view),
                SB_PAGERIGHT => now.saturating_add(view),
                SB_SLIDERTRACK | SB_SLIDERPOSITION => i32::from(mp2 as u16 as i16),
                _ => now,
            };
            let moved = wm.list_view_to(hwnd, to);
            if moved { wm.notify_owner(hwnd, LN_SCROLL, hwnd); }
            moved
        };
        if moved { self.repaint_control(hwnd); }
        ApiResult::Normal(0)
    }

    /// `LM_SETITEMWIDTH`: the items' width in pels; FALSE for a list box
    /// without `LS_HORZSCROLL` and for a width that is none.
    pub(super) fn list_set_item_width(&self, hwnd: u32, width: u32) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let width = i32::try_from(width).unwrap_or(0);
            let Some(w) = wm.get_window_mut(hwnd).filter(|w| w.list_view.bar != 0 && (1..=MAX_ITEM_WIDTH).contains(&width))
            else { return ApiResult::Normal(0) };
            w.list_view.item_width = width;
            wm.sync_list_bar(hwnd);
        }
        self.repaint_control(hwnd);
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::super::CONTROL_LINE_H;
    use super::*;

    const RECT: (i32, i32, i32, i32) = (10, 10, 100, 100);
    const LIST: u32 = 40;

    /// A list box of `style` with a short and a long item.
    fn list(f: &Fixture, style: u32) -> u32 {
        let list = f.add(CLASS_LISTBOX, LIST, RECT, "");
        f.with(list, |w| (w.style, w.listbox_items) = (w.style | style, vec!["short".into(), "an item that is much wider than its list box".into()]));
        let mut wm = f.loader.shared.window_mgr.lock_or_recover();
        wm.build_list_bar(list);
        wm.sync_list_bar(list);
        drop(wm);
        list
    }

    /// What the owner was told.
    fn told(f: &Fixture) -> Vec<(u32, u32, u32, u32)> { f.posted().into_iter().filter(|m| m.1 == WM_CONTROL).collect() }

    fn bar(f: &Fixture, list: u32) -> (i16, i16) {
        let bar = f.with(list, |w| w.list_view.bar);
        f.with(bar, |w| (w.scrollbar.pos, w.scrollbar.last))
    }

    /// What an owner draws of an item, and the selection, ends at the border
    /// and above the scroll bar.
    #[test]
    fn of_an_item_only_what_is_seen_is_drawn() {
        let f = fixture();
        let h = list(&f, LS_HORZSCROLL | LS_NOADJUSTPOS);
        f.with(h, |w| (w.cy, w.listbox_items, w.list_view.item_width, w.list_view.offset) = (RECT.3 - 5, vec!["x".into(); 30], 400, 50));
        let (area, drawn) = {
            let wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(h).unwrap();
            (wm.list_area(w), wm.list_rows_drawn(w))
        };
        let whole = f.loader.list_item_rect(h, drawn - 1).unwrap();
        assert!(whole.0 < 0 && whole.2 > RECT.2 && whole.1 < area.1, "{whole:?}");
        assert_eq!(f.loader.list_item_shown(h, drawn - 1), Some((1, area.1, RECT.2 - 1, whole.3)));
        assert_eq!(f.loader.list_item_shown(h, 0).map(|r| (r.0, r.2)), Some((1, RECT.2 - 1)));
        assert_eq!(f.loader.list_item_shown(h, 29), None);
    }

    #[test]
    fn a_list_box_scrolls_sideways_as_far_as_its_items_go() {
        let f = fixture();
        let l = list(&f, LS_HORZSCROLL);
        let last = bar(&f, l).1;
        assert!(last > 0, "the long item does not fit");
        f.send(l, WM_HSCROLL, FID_HORZSCROLL, SB_LINERIGHT << 16);
        assert_eq!(bar(&f, l).0, LINE_STEP as i16);
        assert_eq!(told(&f), vec![(f.client, WM_CONTROL, LN_SCROLL << 16 | LIST, l)]);
        for _ in 0..20 { f.send(l, WM_HSCROLL, FID_HORZSCROLL, SB_PAGERIGHT << 16); }
        assert_eq!(bar(&f, l).0, last, "not past the end");
        told(&f);
        f.send(l, WM_HSCROLL, FID_HORZSCROLL, SB_PAGERIGHT << 16);
        assert!(told(&f).is_empty(), "nothing moved");
        f.send(l, WM_HSCROLL, FID_HORZSCROLL, SB_SLIDERPOSITION << 16 | 3);
        assert_eq!(bar(&f, l).0, 3);
        // Without the long item there is nothing to scroll to.
        f.send(l, LM_DELETEITEM, 1, 0);
        f.loader.shared.window_mgr.lock_or_recover().sync_list_bar(l);
        assert_eq!(bar(&f, l), (0, 0));
    }

    #[test]
    fn only_a_list_box_with_the_style_has_an_item_width() {
        let f = fixture();
        let (with, without) = (list(&f, LS_HORZSCROLL), list(&f, 0));
        assert_eq!(f.send(without, LM_SETITEMWIDTH, 500, 0), 0);
        assert_eq!((f.send(with, LM_SETITEMWIDTH, 0, 0), f.send(with, LM_SETITEMWIDTH, 0x8000, 0)), (0, 0));
        assert_eq!(f.send(with, LM_SETITEMWIDTH, 500, 0), 1);
        let view = RECT.2 - 2 * CONTROL_TEXT_INSET;
        assert_eq!(bar(&f, with).1, (500 - view) as i16);
        f.send(without, WM_HSCROLL, FID_HORZSCROLL, SB_LINERIGHT << 16);
        assert_eq!(f.with(without, |w| w.list_view.clone()), ListView { widest: f.with(without, |w| w.list_view.widest), ..ListView::default() });
    }

    #[test]
    fn the_scroll_bar_takes_rows_and_noadjustpos_shows_a_part_of_one() {
        let f = fixture();
        let (plain, scrolls, parts) = (list(&f, 0), list(&f, LS_HORZSCROLL), list(&f, LS_NOADJUSTPOS));
        for l in [plain, scrolls, parts] { f.with(l, |w| w.cy = 3 * CONTROL_LINE_H + CONTROL_ROWS_TOP_INSET + 1 + CONTROL_LINE_H / 2); }
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let rows = |l: u32| { let w = wm.get_window(l).unwrap(); (wm.list_rows(w), wm.list_rows_drawn(w)) };
        assert_eq!(rows(plain), (3, 3));
        assert!(rows(scrolls).0 < 3);
        assert_eq!(rows(parts), (3, 4));
    }
}
