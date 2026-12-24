// SPDX-License-Identifier: GPL-3.0-or-later

//! What the desktop server draws of an input method (ADR-0215 stage 2). It is
//! no window of any program, so it covers whatever is there and takes the
//! pointer itself (`typing.rs`). How it looks is Warpine's choice
//! (unverified).
//!
//! **The list of candidates** is beside the text cursor: an engine says what
//! it offers and which keys take them, and where the cursor is the program does.
//! Each is labelled with its key, `1` to `9` where the engine names none, and a
//! page has as many as there are keys; the page of the chosen one shows. A candidate with a character the
//! program's code page lacks is greyed and cannot be clicked.
//!
//! **The mode indicator** shows what the engine calls its mode, such as `あ`,
//! or [`OFF`]: in the place the Workplace Shell's Task Bar keeps for it, or in
//! the desktop's lower right corner where there is no Task Bar.
//! Without an engine there is none.

use std::collections::HashMap;

use super::typing::{Offer, Place};
use crate::desktop::model::item_damage;
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::proto::{Area, Item, SHADOW_MENU, SHADOW_NONE};
use crate::gui::canvas::Canvas;
use crate::gui::damage::Rect;
use crate::gui::font::{self, CjkRegion, FontSpec};
use crate::gui::popup_menu::{selection_parts, MenuColors, POPUP_ITEM_H};
use crate::gui::sdl_renderer::compositor::{PixmapKey, Placed, OVERLAY_SLOT};

/// The list's border, and the space beside a row's text.
const BORDER: i32 = 1;
const MARGIN: i32 = 8;

/// The rows of a list as it is drawn, from its own top-left.
struct Layout {
    w: i32,
    h: i32,
    row_h: i32,
    /// The candidates to a page.
    rows: usize,
    /// Where the candidates' text begins, behind their keys.
    text_x: i32,
    /// The first of the page, and the page as `2/3`, if there are several.
    first: usize,
    page: Option<String>,
}

fn layout(offer: &Offer, face: FontSpec, widest: i32) -> Layout {
    let rows = offer.page();
    let first = offer.selected / rows * rows;
    let pages = offer.candidates.len().div_ceil(rows);
    let page = (pages > 1).then(|| format!("{}/{pages}", first / rows + 1));
    let row_h = font::metrics(face).line_height.max(POPUP_ITEM_H);
    let text_x = BORDER + MARGIN + offer.keys.chars().map(|k| font::text_width(k.encode_utf8(&mut [0; 4]), face)).max().unwrap_or(0) + MARGIN;
    // As wide on every page, so that the pages do not jump.
    let text = offer.candidates.iter().map(|c| font::text_width(c, face)).max().unwrap_or(0);
    let foot = page.as_deref().map_or(0, |p| font::text_width(p, face) + 2 * (MARGIN + BORDER));
    let w = (text_x + text + MARGIN + BORDER).max(foot).min(widest.max(1));
    let shown = offer.candidates.len().min(rows) + usize::from(page.is_some());
    Layout { w, h: 2 * BORDER + shown as i32 * row_h, row_h, rows, text_x, first, page }
}

impl Layout {
    fn row(&self, i: usize) -> Rect { Rect::at(BORDER, BORDER + i as i32 * self.row_h, self.w - 2 * BORDER, self.row_h) }

    fn draw(&self, offer: &Offer, usable: &[bool], cv: &mut Canvas, colors: &MenuColors, face: FontSpec) {
        cv.fill_rect(0, 0, self.w, self.h, colors.sunken_dark);
        cv.fill_rect(BORDER, BORDER, self.w - BORDER, self.h - BORDER, colors.bg);
        let down = (self.row_h - font::metrics(face).line_height) / 2;
        for ((i, c), key) in offer.candidates.iter().enumerate().skip(self.first).zip(offer.keys.chars()) {
            let r = self.row(i - self.first);
            let usable = usable.get(i).copied().unwrap_or(false);
            let mut color = if usable { colors.text } else { colors.disabled };
            if i == offer.selected {
                for (part, color) in selection_parts(r, colors) { cv.fill(part, r, color); }
                if usable { color = colors.hilite_text; }
            }
            cv.text(BORDER + MARGIN, r.y0 + down, key.encode_utf8(&mut [0; 4]), color, face);
            cv.text(self.text_x, r.y0 + down, font::fit_text(c, self.w - self.text_x - BORDER, face), color, face);
        }
        if let Some(page) = &self.page {
            let x = self.w - BORDER - MARGIN - font::text_width(page, face);
            cv.text(x, self.h - BORDER - self.row_h + down, page, colors.text, face);
        }
    }
}

/// Where a list of `size` goes on a `screen`: under the text cursor, above
/// it where there is no room below, and always on the desktop.
fn place(size: (i32, i32), cursor: &Area, screen: (i32, i32)) -> (i32, i32) {
    let below = cursor.y.saturating_add(cursor.h);
    let above = cursor.y.saturating_sub(size.1);
    let y = if below.saturating_add(size.1) > screen.1 && above >= 0 { above } else { below };
    (cursor.x.min(screen.0 - size.0).max(0), y.min(screen.1 - size.1).max(0))
}

/// Whether the program can get `text` in its code page.
fn has(codepage: u32, text: &str) -> bool {
    use crate::loader::codepage::{cp_encode_counted, CP_UTF8};
    codepage == CP_UTF8 || cp_encode_counted(text, codepage).1 == 0
}

/// The indicator while the engine is off, and for an engine that does not
/// name its mode.
pub const OFF: &str = "–";
pub const UNNAMED: &str = "IM";
/// It while the host's input method is used in turn with Warpine's.
pub const HOST: &str = "Host";
/// The indicator's size where no Task Bar has a place for it, its distance
/// from the desktop's corner, and the most a Task Bar gives it.
const INDICATOR: (i32, i32) = (28, 22);
const INDICATOR_GAP: i32 = 2;
const MAX_INDICATOR: i32 = 64;

struct Picture {
    item: Item,
    pixmap: SharedPixmap,
}

impl Picture {
    /// A picture numbered `id`, for `area` of the desktop, as `draw` draws it.
    fn new(id: u32, area: Rect, shadow: u8, draw: impl FnOnce(&mut Canvas)) -> Option<Picture> {
        let dp = f64::from(crate::gui::scale::active_dp());
        let (w, h) = { let cv = Canvas::new(&mut [], 1, dp); (cv.g(area.width()).max(1) as usize, cv.g(area.height()).max(1) as usize) };
        let mut pels = vec![0; w * h];
        draw(&mut Canvas::new(&mut pels, w, dp));
        let pixmap = SharedPixmap::create(w as u32, h as u32).inspect_err(|e| log::warn!("[desktop] no picture for the input method: {e}")).ok()?;
        for (y, row) in pels.chunks(w).enumerate() { pixmap.write_row(0, y as i64, row); }
        let parts = vec![Area::new(0, 0, area.width(), area.height())];
        Some(Picture { item: Item { pixmap: id, x: area.x0, y: area.y0, parts, shadow, ..Item::default() }, pixmap })
    }

    fn placed(&self) -> Placed<'_> {
        let key: PixmapKey = (OVERLAY_SLOT, self.item.pixmap);
        Placed { key, pixmap: &self.pixmap, x: self.item.x, y: self.item.y, parts: &self.item.parts, shadow: self.item.shadow, frame: 0,
                 pose: None, opacity: crate::gui::effects::OPAQUE }
    }
}

/// Where the indicator goes: `cell`, the Task Bar's place for it, or the
/// corner of the `screen`.
pub fn indicator_place(cell: Option<Rect>, screen: (i32, i32)) -> Rect {
    let desktop = Rect::at(0, 0, screen.0, screen.1);
    let cell = cell.map(|c| Rect::at(c.x0, c.y0, c.width().min(MAX_INDICATOR), c.height().min(MAX_INDICATOR)).intersect(&desktop));
    cell.filter(|c| !c.is_empty()).unwrap_or_else(|| {
        let (w, h) = INDICATOR;
        Rect::at(screen.0 - w - INDICATOR_GAP, screen.1 - h - INDICATOR_GAP, w, h)
    })
}

/// The indicator as a button with `mode` on it.
fn draw_indicator(mode: &str, (w, h): (i32, i32), cv: &mut Canvas, colors: &MenuColors) {
    let face = FontSpec::system();
    cv.fill_rect(0, 0, w, h, colors.sunken_dark);
    cv.fill_rect(0, 0, w - 1, h - 1, colors.sunken_light);
    cv.fill_rect(1, 1, w - 1, h - 1, colors.bg);
    let text = font::fit_text(mode, w - 2, face);
    cv.text((w - font::text_width(text, face)) / 2, (h - font::metrics(face).line_height) / 2, text, colors.text, face);
}

/// What a list was drawn from: the offer's number, the cursor, the screen.
type ListOf = (u32, Area, (i32, i32));

#[derive(Default)]
pub struct Overlays {
    list: Option<(ListOf, Picture)>,
    indicator: Option<((String, Rect), Picture)>,
    last_id: u32,
    /// Where each program's text cursor is, and whether it shows a
    /// composition there now.
    cursors: HashMap<u32, (Area, bool)>,
}

impl Overlays {
    pub fn cursor(&mut self, slot: u32, area: Area, composing: bool) { self.cursors.insert(slot, (area, composing)); }
    pub fn gone(&mut self, slot: u32) { self.cursors.remove(&slot); }

    /// Show `offer`, if any, once its program shows the composition. What
    /// is to be drawn again, and where the list is now, if that changed.
    pub fn list(&mut self, offer: Option<&Offer>, colors: &MenuColors, screen: (i32, i32)) -> Option<(Vec<Area>, Option<Place>)> {
        let wanted = offer.and_then(|o| {
            let (area, composing) = self.cursors.get(&o.slot)?;
            composing.then_some((o, o.near.unwrap_or(*area)))
        });
        if wanted.map(|(o, a)| (o.number, a, screen)) == self.list.as_ref().map(|s| s.0) { return None; }
        let mut damage = self.list.take().map_or_else(Vec::new, |s| item_damage(&s.1.item));
        let Some((offer, cursor)) = wanted else { return Some((damage, None)) };
        let face = FontSpec { cjk: CjkRegion::from_codepage(offer.codepage), ..FontSpec::system() };
        let l = layout(offer, face, screen.0);
        let usable: Vec<bool> = offer.candidates.iter().map(|c| has(offer.codepage, c)).collect();
        let (x, y) = place((l.w, l.h), &cursor, screen);
        self.last_id = self.last_id.wrapping_add(1);
        let area = Rect::at(x, y, l.w, l.h);
        let Some(picture) = Picture::new(self.last_id, area, SHADOW_MENU, |cv| l.draw(offer, &usable, cv, colors, face)) else {
            return Some((damage, None));
        };
        damage.extend(item_damage(&picture.item));
        let rows = (l.first..offer.candidates.len().min(l.first + l.rows)).filter(|&i| usable[i])
            .map(|i| (l.row(i - l.first).offset(x, y), i as u16)).collect();
        self.list = Some(((offer.number, cursor, screen), picture));
        Some((damage, Some(Place { area, rows })))
    }

    /// Show `mode` in `area`, or nothing. What is to be drawn again, if
    /// that changed.
    pub fn indicate(&mut self, mode: Option<(&str, Rect)>, colors: &MenuColors) -> Vec<Area> {
        if mode == self.indicator.as_ref().map(|((m, r), _)| (m.as_str(), *r)) { return Vec::new(); }
        let mut damage = self.indicator.take().map_or_else(Vec::new, |s| item_damage(&s.1.item));
        if let Some((mode, area)) = mode {
            self.last_id = self.last_id.wrapping_add(1);
            let picture = Picture::new(self.last_id, area, SHADOW_NONE, |cv| draw_indicator(mode, (area.width(), area.height()), cv, colors));
            damage.extend(picture.iter().flat_map(|p| item_damage(&p.item)));
            self.indicator = picture.map(|p| ((mode.to_string(), area), p));
        }
        damage
    }

    /// The system colours changed.
    pub fn redraw(&mut self) -> Vec<Area> {
        [self.list.take().map(|s| s.1), self.indicator.take().map(|s| s.1)].into_iter().flatten().flat_map(|p| item_damage(&p.item)).collect()
    }

    /// They lie over everything else, the list on top.
    pub fn placed(&self) -> impl Iterator<Item = Placed<'_>> {
        self.indicator.iter().map(|s| s.1.placed()).chain(self.list.iter().map(|s| s.1.placed()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::proto::USUAL_KEYS;
    use crate::loader::codepage::CP_UTF8;

    const SCREEN: (i32, i32) = (1024, 768);
    const CURSOR: Area = Area { x: 100, y: 200, w: 2, h: 16 };

    fn offer(n: usize, selected: usize) -> Offer {
        Offer { slot: 3, number: 1, candidates: (0..n).map(|i| format!("w{i}")).collect(), selected, keys: USUAL_KEYS.into(), codepage: CP_UTF8, shown: true, near: None }
    }

    #[test]
    fn it_lies_beside_the_cursor_and_on_the_desktop() {
        assert_eq!(place((80, 100), &CURSOR, SCREEN), (100, 216));
        assert_eq!(place((80, 100), &Area::new(1000, 700, 2, 16), SCREEN), (944, 600), "above, and left of the edge");
        assert_eq!(place((80, 100), &Area::new(-50, -90, 2, 16), SCREEN), (0, 0));
        assert_eq!(place((80, 100), &Area::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX), SCREEN), (944, 668), "a program's nonsense");
        assert_eq!(place((80, 900), &CURSOR, SCREEN), (100, 0), "higher than the desktop");
    }

    #[test]
    fn the_page_of_the_chosen_one_shows() {
        let face = FontSpec::system();
        let l = layout(&offer(20, 9), face, SCREEN.0);
        assert_eq!((l.first, l.page.as_deref()), (9, Some("2/3")));
        assert_eq!(l.h, 2 * BORDER + 10 * l.row_h);
        let last = layout(&offer(20, 19), face, SCREEN.0);
        assert_eq!((last.first, last.w, last.h), (18, l.w, l.h), "as large on every page");
        let one = layout(&offer(9, 8), face, SCREEN.0);
        assert_eq!((one.first, one.page), (0, None));
        assert_eq!(layout(&offer(2, 0), face, 30).w, 30, "no wider than the desktop");
        let ten = layout(&Offer { keys: "1234567890".into(), ..offer(20, 9) }, face, SCREEN.0);
        assert_eq!((ten.first, ten.page.as_deref(), ten.h), (0, Some("1/2"), l.h + l.row_h), "as many as the engine has keys");
    }

    /// Shown only while the program shows the composition, once for each
    /// change; it follows the cursor, and its rows are where they are drawn.
    #[test]
    fn it_shows_while_the_program_composes() {
        let (mut c, colors) = (Overlays::default(), MenuColors::default());
        let o = offer(12, 0);
        assert!(c.list(Some(&o), &colors, SCREEN).is_none(), "no cursor known");
        c.cursor(3, CURSOR, false);
        assert!(c.list(Some(&o), &colors, SCREEN).is_none(), "nothing composed yet");
        c.cursor(3, CURSOR, true);
        let (damage, at) = c.list(Some(&o), &colors, SCREEN).expect("it shows");
        let at = at.unwrap();
        assert_eq!((at.area.x0, at.area.y0, at.rows.len()), (100, 216, 9));
        assert!(at.rows.iter().all(|(r, _)| at.area.contains(r)));
        assert!(!damage.is_empty() && c.placed().count() == 1);
        assert!(c.list(Some(&o), &colors, SCREEN).is_none(), "as it is");
        c.cursor(3, Area { x: 300, ..CURSOR }, true);
        assert_eq!(c.list(Some(&o), &colors, SCREEN).unwrap().1.unwrap().area.x0, 300);
        c.cursor(3, CURSOR, false);
        let (damage, at) = c.list(Some(&o), &colors, SCREEN).unwrap();
        assert!(at.is_none() && !damage.is_empty() && c.placed().count() == 0);
    }

    #[test]
    fn the_indicator_is_in_the_task_bar_or_the_corner() {
        assert_eq!(indicator_place(None, SCREEN), Rect::at(994, 744, 28, 22));
        assert_eq!(indicator_place(Some(Rect::at(900, 2, 28, 24)), SCREEN), Rect::at(900, 2, 28, 24));
        assert_eq!(indicator_place(Some(Rect::at(0, 0, 1024, 768)), SCREEN), Rect::at(0, 0, 64, 64), "not a program's whole window");
        assert_eq!(indicator_place(Some(Rect::at(5000, 2, 28, 24)), SCREEN), indicator_place(None, SCREEN));
        let (mut o, colors, at) = (Overlays::default(), MenuColors::default(), indicator_place(None, SCREEN));
        assert_eq!(o.indicate(Some((OFF, at)), &colors), [Area::new(994, 744, 28, 22)]);
        assert_eq!(o.indicate(Some((OFF, at)), &colors), [], "as it is");
        assert_eq!(o.indicate(Some(("あ", at)), &colors).len(), 2);
        assert_eq!(o.redraw().len(), 1);
        assert_eq!(o.indicate(Some(("あ", at)), &colors).len(), 1, "in the new colours");
        assert_eq!(o.indicate(None, &colors).len(), 1);
        assert_eq!(o.placed().count(), 0);
    }

    #[test]
    fn what_the_code_page_lacks_cannot_be_chosen() {
        let mut c = Overlays::default();
        c.cursor(3, CURSOR, true);
        let candidates: Vec<String> = ["日本", "한국", "ab"].map(String::from).into();
        let rows = |c: &mut Overlays, number, codepage| {
            let o = Offer { slot: 3, number, candidates: candidates.clone(), selected: 0, keys: USUAL_KEYS.into(), codepage, shown: true, near: None };
            c.list(Some(&o), &MenuColors::default(), SCREEN).unwrap().1.unwrap().rows.iter().map(|r| r.1).collect::<Vec<_>>()
        };
        assert_eq!(rows(&mut c, 1, 932), [0, 2]);
        assert_eq!(rows(&mut c, 2, 850), [2]);
        assert_eq!(rows(&mut c, 3, CP_UTF8), [0, 1, 2]);
    }
}
