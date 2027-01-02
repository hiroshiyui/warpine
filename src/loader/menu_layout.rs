// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the items of a menu lie (ADR-0249): one place that both the
//! drawing and the hit test ask, for menu bars, their pull-downs and
//! cascades, and pop-up menus (`gui/popup_menu.rs` gives its own cells).
//!
//! - All items of a menu have one height, "greater than or equal to the
//!   height of the current font" (PM Reference, `WM_MEASUREITEM`): the
//!   tallest of its text, its pictures and what its owner measured.
//!   A separator of a pop-up menu is lower.
//! - `MIS_BREAK`: "the item begins a new row or column": a column in a
//!   submenu and a pop-up menu, a row in a menu bar. `MIS_BREAKSEPARATOR`
//!   "draws a separator between rows or columns of a pull-down menu" and is
//!   for submenus; in a bar it is taken as `MIS_BREAK`.
//! - `MIS_BUTTONSEPARATOR`: "zero, one, or two items of this type. These
//!   are the last items in a menu and are automatically displayed after a
//!   separator bar. The user cannot move the cursor to these items". Warpine
//!   draws a horizontal line above them in a submenu, and a vertical one
//!   before them in a menu bar; the style elsewhere than at the end does
//!   nothing but keep the cursor away.
//!
//! The sizes of lines and the room around pictures are Warpine's own
//! (`doc/unverified.md`).

use super::constants::{
    menu_bar_height_for, MENU_BAR_ITEM_INSET, MENU_BAR_ITEM_PAD, MENU_BOTTOM_PAD, MENU_DROPDOWN_W, MIS_BITMAP, MIS_BREAK,
    MIS_BREAKSEPARATOR, MIS_BUTTONSEPARATOR, MIS_OWNERDRAW, MIS_SEPARATOR,
};
use super::pm_types::{
    menu_bar_item_width, menu_label, pulldown_row_h, pulldown_text, MenuItem, PULLDOWN_ACCEL_GAP, PULLDOWN_CHECK_X, PULLDOWN_LABEL_GAP, PULLDOWN_TEXT_X,
};
use crate::gui::damage::Rect;
use crate::gui::font::{text_width, FontSpec};
use crate::gui::surface::MAX_SURFACE_DIM;

/// Pels above and below an item's picture.
pub const PICTURE_PAD: i32 = 2;
/// Width of the place a line between columns (or before the last items of a
/// bar) takes, the line in its middle.
const COLUMN_RULE_W: i32 = 5;
/// Height of the place a line above a submenu's last items takes.
const BUTTON_RULE_H: i32 = 8;
/// Between the widest text and the place of the check mark.
const CHECK_GAP: i32 = 6;
/// How far a bar's vertical line keeps from the row's ends.
const BAR_RULE_INSET: i32 = 3;
/// The line below a bar.
pub const BAR_LINE_H: i32 = 1;
/// How many items of `MIS_BUTTONSEPARATOR` a menu can have.
const MAX_BUTTONS: usize = 2;
/// The tallest row of a menu, in pels (Warpine's own bound: an owner or a
/// bitmap can ask for any).
pub const MAX_MENU_ROW_H: i32 = 256;
/// The tallest menu bar, in rows of every kind, so that a program's bar
/// leaves its surface within bounds.
const MAX_BAR_H: i32 = 1024;

/// How an item begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Begins {
    /// Below (in a bar: beside) the one before it.
    #[default]
    Next,
    /// A new column or row.
    Column,
    /// A new column with a line before it.
    LinedColumn,
}

/// What an item asks of its menu's layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub w: i32,
    pub h: i32,
    pub begins: Begins,
    /// `MIS_BUTTONSEPARATOR`.
    pub button: bool,
}

impl Cell {
    /// An item of `style`, `w` × `h` pels.
    pub fn new(style: u16, w: i32, h: i32) -> Cell {
        Cell { w, h, begins: begins(style), button: style & MIS_BUTTONSEPARATOR != 0 }
    }
}

/// How an item of `style` begins.
pub fn begins(style: u16) -> Begins {
    if style & MIS_BREAKSEPARATOR != 0 { Begins::LinedColumn }
    else if style & MIS_BREAK != 0 { Begins::Column }
    else { Begins::Next }
}

/// Where the items of one menu lie, from its top-left corner, y down.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
    /// Each item's rectangle, in order.
    pub items: Vec<Rect>,
    /// The lines between columns and before the last items, one pel wide.
    pub rules: Vec<Rect>,
}

impl Layout {
    /// The item at `(x, y)`.
    pub fn at(&self, x: i32, y: i32) -> Option<usize> {
        self.items.iter().position(|r| r.contains_point(x, y))
    }

    /// The layout moved by `(x, y)` in a menu `w` and `h` pels larger.
    pub fn grown(mut self, (x, y): (i32, i32), (w, h): (i32, i32)) -> Layout {
        for r in self.items.iter_mut().chain(&mut self.rules) { *r = r.offset(x, y); }
        (self.w, self.h) = (self.w.saturating_add(w), self.h.saturating_add(h));
        self
    }
}

/// How many of the last of `buttons` are a menu's buttons.
fn buttons_at_end(buttons: impl DoubleEndedIterator<Item = bool>) -> usize {
    buttons.rev().take(MAX_BUTTONS).take_while(|&b| b).count()
}

/// The items of a submenu or pop-up menu in columns, at least `least` wide.
pub fn columns(cells: &[Cell], least: i32) -> Layout {
    let body = cells.len() - buttons_at_end(cells.iter().map(|c| c.button));
    // The first and the width of each column, and whether a line stands
    // before it.
    let mut cols: Vec<(usize, i32, bool)> = Vec::new();
    for (i, c) in cells[..body].iter().enumerate() {
        match cols.last_mut() {
            Some(col) if c.begins == Begins::Next => col.1 = col.1.max(c.w),
            _ => cols.push((i, c.w, i > 0 && c.begins == Begins::LinedColumn)),
        }
    }
    let wide = |w: i32| w.clamp(0, MAX_SURFACE_DIM as i32);
    let least = wide(cells[body..].iter().map(|c| c.w).fold(least, i32::max));
    let lines = cols.iter().filter(|c| c.2).count() as i32 * COLUMN_RULE_W;
    let natural = cols.iter().fold(lines, |w, c| w.saturating_add(wide(c.1)));
    if let Some(last) = cols.last_mut() { last.1 = wide(last.1) + (least - natural).max(0); }
    let mut out = Layout { w: wide(natural.max(least)), items: Vec::with_capacity(cells.len()), ..Layout::default() };
    let (mut x, mut lined) = (0i32, Vec::new());
    for (k, &(first, w, line)) in cols.iter().enumerate() {
        if line {
            lined.push(x + COLUMN_RULE_W / 2);
            x = x.saturating_add(COLUMN_RULE_W);
        }
        let end = cols.get(k + 1).map_or(body, |c| c.0);
        let mut y = 0i32;
        let x1 = x.saturating_add(wide(w));
        for c in &cells[first..end] {
            out.items.push(Rect::new(x, y, x1, y.saturating_add(c.h)));
            y = y.saturating_add(c.h);
        }
        out.h = out.h.max(y);
        x = x1;
    }
    out.rules = lined.into_iter().map(|x| Rect::new(x, 0, x + 1, out.h)).collect();
    if body < cells.len() {
        if body > 0 {
            let y = out.h.saturating_add(BUTTON_RULE_H / 2);
            out.rules.push(Rect::new(0, y, out.w, y.saturating_add(1)));
            out.h = out.h.saturating_add(BUTTON_RULE_H);
        }
        for c in &cells[body..] {
            out.items.push(Rect::new(0, out.h, out.w, out.h.saturating_add(c.h)));
            out.h = out.h.saturating_add(c.h);
        }
    }
    out
}

/// The items of a menu bar in rows, each from `inset`.
fn rows(cells: &[Cell], inset: i32) -> Layout {
    let body = cells.len() - buttons_at_end(cells.iter().map(|c| c.button));
    let mut out = Layout::default();
    let (mut x, mut y, mut row_h) = (inset, 0i32, 0);
    for (i, c) in cells.iter().enumerate() {
        if c.begins != Begins::Next && i > 0 && i < body && row_h > 0 {
            y = y.saturating_add(row_h);
            (x, row_h) = (inset, 0);
        }
        if i == body && i > 0 {
            let at = x.saturating_add(COLUMN_RULE_W / 2);
            out.rules.push(Rect::new(at, y.saturating_add(BAR_RULE_INSET), at.saturating_add(1), y.saturating_add(c.h - BAR_RULE_INSET)));
            x = x.saturating_add(COLUMN_RULE_W);
        }
        let x1 = x.saturating_add(c.w);
        out.items.push(Rect::new(x, y, x1, y.saturating_add(c.h)));
        x = x1;
        (row_h, out.w) = (row_h.max(c.h), out.w.max(x1));
    }
    out.h = y.saturating_add(row_h);
    out
}

/// The height of the rows of a menu of `items` whose text rows are `text`
/// high, `line` pels of each not the owner's.
fn row_h(items: &[MenuItem], text: i32, line: i32) -> i32 {
    items.iter().map(|i| {
        let picture = i.picture.as_ref().filter(|_| i.style & MIS_BITMAP != 0).map_or(0, |p| p.h as i32 + 2 * PICTURE_PAD);
        let measured = i.measured.filter(|_| i.style & MIS_OWNERDRAW != 0).map_or(0, |(_, h)| h.saturating_add(line));
        picture.max(measured)
    }).fold(text, i32::max).min(MAX_MENU_ROW_H.max(text))
}

/// The width of `item`'s picture, or what its owner measured; `None` for
/// one that is text.
fn drawn_w(item: &MenuItem) -> Option<i32> {
    if item.style & MIS_OWNERDRAW != 0 { return item.measured.map(|(w, _)| w).filter(|&w| w > 0); }
    item.picture.as_ref().filter(|_| item.style & MIS_BITMAP != 0).map(|p| p.w as i32)
}

/// Where the rows of `parent`'s pull-down or cascade lie, in `face`.
pub fn pulldown_layout(parent: &MenuItem, face: FontSpec) -> Layout {
    let h = row_h(&parent.children, pulldown_row_h(face), 0);
    let cells: Vec<Cell> = parent.children.iter().map(|c| {
        let w = if c.style & MIS_SEPARATOR != 0 { 0 } else {
            match drawn_w(c) {
                // (The two edges of the pull-down.)
                Some(w) if c.style & MIS_OWNERDRAW != 0 => w.saturating_add(2),
                Some(w) => w.saturating_add(PULLDOWN_TEXT_X + PULLDOWN_CHECK_X),
                None => {
                    let (label, accel) = pulldown_text(&c.text);
                    // (The check mark's place, beside the text.)
                    let accel_w = if accel.is_empty() { CHECK_GAP } else { PULLDOWN_LABEL_GAP + text_width(accel, face) + PULLDOWN_ACCEL_GAP };
                    PULLDOWN_TEXT_X + text_width(&menu_label(label), face) + accel_w + PULLDOWN_CHECK_X
                }
            }
        };
        Cell::new(c.style, w, h)
    }).collect();
    if cells.is_empty() { return Layout { w: MENU_DROPDOWN_W, ..Layout::default() }; }
    columns(&cells, MENU_DROPDOWN_W).grown((0, 0), (0, MENU_BOTTOM_PAD + 1))
}

/// The width of `parent`'s pull-down or cascade.
pub fn pulldown_w(parent: &MenuItem, face: FontSpec) -> i32 { pulldown_layout(parent, face).w }

/// Where the items of a menu bar lie, in `face`. The bar is `h` high, its
/// last pel row the line below it.
pub fn bar_layout(items: &[MenuItem], face: FontSpec) -> Layout {
    let text = menu_bar_height_for(face.px);
    let h = row_h(items, text, BAR_LINE_H);
    let cells: Vec<Cell> = items.iter().map(|i| {
        let w = if i.style & MIS_SEPARATOR != 0 { 0 } else {
            drawn_w(i).map_or_else(|| menu_bar_item_width(&i.text, face), |w| w.saturating_add(MENU_BAR_ITEM_PAD))
        };
        Cell::new(i.style, w, h)
    }).collect();
    let mut out = rows(&cells, MENU_BAR_ITEM_INSET);
    out.h = out.h.clamp(text, MAX_BAR_H);
    out
}

/// [`next_column`] in a menu of `items`.
pub fn in_next_column(items: &[MenuItem], from: usize, back: bool, goes: impl Fn(&MenuItem) -> bool) -> Option<usize> {
    next_column(items.len(), |i| begins(items[i].style), from, back, |i| goes(&items[i]))
}

/// The item beside item `from` of `n` in the next column (or the one
/// before, `back`), as far down as `from` is, among those the cursor `goes`
/// to: where Right (Left) goes in a menu of several columns. A column
/// without one is passed over. `None` past the last.
pub fn next_column(n: usize, begins: impl Fn(usize) -> Begins, from: usize, back: bool, goes: impl Fn(usize) -> bool) -> Option<usize> {
    let starts: Vec<usize> = (0..n).filter(|&i| i == 0 || begins(i) != Begins::Next).collect();
    let column = starts.iter().rposition(|&s| s <= from)?;
    let nearest = |to: usize| {
        let (first, end) = (starts[to], starts.get(to + 1).copied().unwrap_or(n));
        let wanted = first + (from - starts[column]);
        (first..end).filter(|&i| goes(i)).min_by_key(|&i| i.abs_diff(wanted))
    };
    if back { (0..column).rev().find_map(nearest) } else { (column + 1..starts.len()).find_map(nearest) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::constants::MIS_TEXT;
    use super::super::pm_types::MenuPicture;

    fn cell(w: i32, style: u16) -> Cell { Cell::new(style, w, 10) }

    fn item(text: &str, style: u16) -> MenuItem {
        MenuItem { id: 1, style, text: text.into(), ..MenuItem::default() }
    }

    #[test]
    fn a_menu_without_breaks_is_one_column() {
        let l = columns(&[cell(30, 0), cell(50, 0)], 0);
        assert_eq!((l.w, l.h, l.rules.len()), (50, 20, 0));
        assert_eq!(l.items, [Rect::new(0, 0, 50, 10), Rect::new(0, 10, 50, 20)]);
        assert_eq!((l.at(49, 15), l.at(50, 15), l.at(0, 20)), (Some(1), None, None));
        assert_eq!(columns(&[], 7), Layout { w: 7, ..Layout::default() });
    }

    #[test]
    fn a_break_begins_a_column_and_a_break_separator_draws_a_line() {
        let l = columns(&[cell(30, MIS_BREAK), cell(20, 0), cell(40, MIS_BREAK), cell(25, MIS_BREAKSEPARATOR)], 0);
        assert_eq!(l.items, [Rect::new(0, 0, 30, 10), Rect::new(0, 10, 30, 20), Rect::new(30, 0, 70, 10),
                             Rect::new(70 + COLUMN_RULE_W, 0, 95 + COLUMN_RULE_W, 10)], "the first item begins the first column");
        assert_eq!(l.rules, [Rect::new(72, 0, 73, 20)]);
        // The last column takes what is missing to the least width.
        let l = columns(&[cell(30, 0), cell(30, MIS_BREAK)], 100);
        assert_eq!((l.w, l.items[1]), (100, Rect::new(30, 0, 100, 10)));
    }

    #[test]
    fn the_last_two_buttons_stand_below_a_line() {
        let b = MIS_BUTTONSEPARATOR;
        let l = columns(&[cell(30, b), cell(30, 0), cell(30, MIS_BREAK), cell(90, b), cell(20, b)], 0);
        assert_eq!(l.w, 90, "as wide as the widest button");
        assert_eq!(l.items[3..], [Rect::new(0, 20 + BUTTON_RULE_H, 90, 30 + BUTTON_RULE_H), Rect::new(0, 30 + BUTTON_RULE_H, 90, 40 + BUTTON_RULE_H)]);
        assert_eq!(l.rules, [Rect::new(0, 20 + BUTTON_RULE_H / 2, 90, 21 + BUTTON_RULE_H / 2)]);
        assert_eq!(columns(&[cell(5, b), cell(5, b), cell(5, b)], 0).items[1].y0, 10 + BUTTON_RULE_H, "two at most");
        assert!(columns(&[cell(5, b)], 0).rules.is_empty(), "nothing above it to part from");
    }

    #[test]
    fn a_bar_has_rows_and_its_button_stands_after_a_line() {
        let face = FontSpec::system();
        let h = menu_bar_height_for(face.px);
        let one = bar_layout(&[item("File", MIS_TEXT), item("", MIS_SEPARATOR), item("Help", MIS_TEXT | MIS_BUTTONSEPARATOR)], face);
        assert_eq!((one.h, one.items[0].x0, one.items[1].width()), (h, MENU_BAR_ITEM_INSET, 0));
        assert_eq!(one.items[2].x0, one.items[1].x1 + COLUMN_RULE_W);
        assert_eq!((one.rules.len(), one.rules[0].y0), (1, BAR_RULE_INSET));
        let two = bar_layout(&[item("File", MIS_TEXT), item("Edit", MIS_TEXT | MIS_BREAK)], face);
        assert_eq!((two.h, two.items[1].x0, two.items[1].y0), (2 * h, MENU_BAR_ITEM_INSET, h));
        assert_eq!(bar_layout(&[], face).h, h, "an empty bar is a row high");
        let drawn = MenuItem { measured: Some((20, h + 4)), ..item("", MIS_OWNERDRAW) };
        assert_eq!(bar_layout(&[drawn], face).h, h + 4 + BAR_LINE_H, "the owner gets the height it asked for");
    }

    #[test]
    fn pictures_and_measures_make_every_row_as_high() {
        let face = FontSpec::system();
        let text = pulldown_row_h(face);
        let mut picture = item("", MIS_BITMAP);
        picture.picture = Some(MenuPicture::new(200, 40, vec![0; 8000]));
        let parent = MenuItem { children: vec![item("One", MIS_TEXT), picture], ..item("P", MIS_TEXT) };
        let l = pulldown_layout(&parent, face);
        assert_eq!((l.items[0].height(), l.items[1].height()), (44, 44));
        assert_eq!(l.w, 200 + PULLDOWN_TEXT_X + PULLDOWN_CHECK_X);
        let mut drawn = item("", MIS_OWNERDRAW);
        drawn.measured = Some((300, 3));
        let parent = MenuItem { children: vec![drawn.clone()], ..item("P", MIS_TEXT) };
        let l = pulldown_layout(&parent, face);
        assert_eq!((l.w, l.items[0].height(), l.h), (302, text, text + MENU_BOTTOM_PAD + 1), "never lower than its text");
        drawn.measured = Some((i32::MAX, i32::MAX));
        let parent = MenuItem { children: vec![drawn.clone(); 3], ..item("P", MIS_TEXT) };
        let l = pulldown_layout(&parent, face);
        assert_eq!((l.w, l.items[2].y1), (MAX_SURFACE_DIM as i32, 3 * MAX_MENU_ROW_H));
        drawn.style |= MIS_BREAK;
        assert!(bar_layout(&vec![drawn; 5000], face).h <= MAX_BAR_H);
    }

    #[test]
    fn right_and_left_go_to_the_same_row_of_the_next_column() {
        let items = [item("a", 0), item("b", 0), item("c", MIS_BREAK), item("", MIS_SEPARATOR), item("e", MIS_BREAKSEPARATOR)];
        let goes = |i: &MenuItem| i.style & MIS_SEPARATOR == 0;
        let next = |from, back| in_next_column(&items, from, back, goes);
        assert_eq!((next(0, false), next(1, false), next(2, false)), (Some(2), Some(2), Some(4)), "the nearest the cursor goes to");
        assert_eq!((next(4, false), next(4, true), next(0, true)), (None, Some(2), None));
        assert_eq!(in_next_column(&[], 0, false, goes), None);
        // A column of separators alone lies between two others.
        let items = [item("a", 0), item("", MIS_BREAK | MIS_SEPARATOR), item("c", MIS_BREAK)];
        assert_eq!((in_next_column(&items, 0, false, goes), in_next_column(&items, 2, true, goes)), (Some(2), Some(0)));
    }

    #[test]
    fn pulldowns_are_as_wide_as_their_items() {
        let item = |text: &str, style| MenuItem { id: 1, style, attr: 0, text: text.into(), children: vec![], ..Default::default() };
        let parent = |children| MenuItem { children, ..item("P", 0) };
        let face = FontSpec::system();
        assert_eq!(pulldown_w(&parent(vec![item("~New", 0)]), face), MENU_DROPDOWN_W, "short items: the least width");
        let long = "~Replace a long piece of text\tCtrl+Shift+H";
        let want = PULLDOWN_TEXT_X + text_width("Replace a long piece of text", face) + PULLDOWN_LABEL_GAP
            + text_width("Ctrl+Shift+H", face) + PULLDOWN_ACCEL_GAP + PULLDOWN_CHECK_X;
        assert!(want > MENU_DROPDOWN_W);
        assert_eq!(pulldown_w(&parent(vec![item("~New", 0), item(long, 0)]), face), want);
        let mut owner = parent(vec![item("", MIS_OWNERDRAW)]);
        owner.children[0].measured = Some((300, 0));
        assert_eq!(pulldown_w(&owner, face), 302, "the owner's width and the two edges");
        let sep = parent(vec![item("", MIS_SEPARATOR)]);
        assert_eq!(pulldown_w(&sep, face), MENU_DROPDOWN_W);
    }

    #[test]
    fn a_pull_downs_rows_take_the_tallest_measure() {
        let face = FontSpec::system();
        let item = |measured| MenuItem { id: 1, style: MIS_OWNERDRAW, measured, ..MenuItem::default() };
        let row = |heights: &[i32], face| {
            let children: Vec<MenuItem> = heights.iter().map(|&h| item(Some((10, h)))).chain([item(None)]).collect();
            let rows = pulldown_layout(&MenuItem { children, ..MenuItem::default() }, face).items;
            assert!(rows.iter().all(|r| r.height() == rows[0].height()), "one height");
            rows[0].height()
        };
        assert_eq!(row(&[], face), pulldown_row_h(face), "not measured yet");
        assert_eq!(row(&[30, 24], face), 30);
        assert_eq!(row(&[4], face), pulldown_row_h(face), "never below the font's");
        assert_eq!(row(&[10_000], face), MAX_MENU_ROW_H);
        // A measure below a large font's row does not cut the text beside it.
        let large = FontSpec { px: 48, ..face };
        assert_eq!(row(&[pulldown_row_h(face) + 1], large), pulldown_row_h(large));
    }
}
