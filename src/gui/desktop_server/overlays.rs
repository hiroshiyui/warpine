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
//! **The input bar** shows the input method's name and what the engine calls
//! its mode, such as `あ`, or [`OFF`]; its last part puts it into the Task Bar
//! and out again. It floats close to the text cursor, or where the user
//! dragged it. Docked, it is the mode alone, in the place the Workplace
//! Shell's Task Bar keeps for it, or in the desktop's lower right corner
//! where there is no Task Bar. Without an engine there is none.

use std::collections::HashMap;

use super::typing::{BarPlace, Cell, Offer, Place};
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

/// Where a list of `size` goes in `view`, the desktop as far as it is seen:
/// under the text cursor, above it where there is no room below, and always
/// in view.
fn place(size: (i32, i32), cursor: &Area, view: &Rect) -> (i32, i32) {
    let below = cursor.y.saturating_add(cursor.h);
    let above = cursor.y.saturating_sub(size.1);
    let y = if below.saturating_add(size.1) > view.y1 && above >= view.y0 { above } else { below };
    (cursor.x.min(view.x1 - size.0).max(view.x0), y.min(view.y1 - size.1).max(view.y0))
}

/// Whether the program can get `text` in its code page.
fn has(codepage: u32, text: &str) -> bool {
    use crate::loader::codepage::{cp_encode_counted, CP_UTF8};
    codepage == CP_UTF8 || cp_encode_counted(text, codepage).1 == 0
}

/// The mode while the engine is off, and for an engine that does not name
/// its own.
pub const OFF: &str = "–";
pub const UNNAMED: &str = "IM";
/// The bar's name for the host's input method, used in turn with Warpine's.
pub const HOST: crate::texts::Text = crate::texts::INPUT_HOST;
/// The docked bar's size where no Task Bar has a place for it, its distance
/// from the desktop's corner, and the most a Task Bar gives it.
const DOCKED: (i32, i32) = (44, 22);
const DOCKED_GAP: i32 = 2;
const MAX_DOCKED: i32 = 64;
/// The widths of the bar's parts, and the space beside their text.
const GRIP_W: i32 = 10;
const DOCK_W: i32 = 16;
const MODE_W: (i32, i32) = (28, 64);
const MAX_NAME_W: i32 = 140;
const CELL_MARGIN: i32 = 5;
/// The floating bar is this far from what it is beside; it is put outside
/// the window typed into if that ends as close as `NEAR` to the text cursor, and
/// goes after a cursor farther than `FAR` from it.
const BAR_GAP: i32 = 4;
const NEAR: i32 = 160;
const FAR: i32 = 320;

/// Something the server drew itself.
pub struct Picture {
    pub item: Item,
    pixmap: SharedPixmap,
}

impl Picture {
    /// A picture numbered `id`, for `area` of the desktop, as `draw` draws it.
    pub fn new(id: u32, area: Rect, shadow: u8, draw: impl FnOnce(&mut Canvas)) -> Option<Picture> {
        let dp = f64::from(crate::gui::scale::active_dp());
        let (w, h) = { let cv = Canvas::new(&mut [], 1, dp); (cv.g(area.width()).max(1) as usize, cv.g(area.height()).max(1) as usize) };
        let mut pels = vec![0; w * h];
        draw(&mut Canvas::new(&mut pels, w, dp));
        let pixmap = SharedPixmap::create(w as u32, h as u32).inspect_err(|e| log::warn!("[desktop] cannot draw a picture: {e}")).ok()?;
        for (y, row) in pels.chunks(w).enumerate() { pixmap.write_row(0, y as i64, row); }
        let parts = vec![Area::new(0, 0, area.width(), area.height())];
        Some(Picture { item: Item { pixmap: id, x: area.x0, y: area.y0, parts, shadow, ..Item::default() }, pixmap })
    }

    pub fn placed(&self) -> Placed<'_> {
        let key: PixmapKey = (OVERLAY_SLOT, self.item.pixmap);
        Placed { key, pixmap: &self.pixmap, x: self.item.x, y: self.item.y, parts: &self.item.parts, shadow: self.item.shadow, frame: 0,
                 pose: None, opacity: crate::gui::effects::OPAQUE }
    }
}

/// The darkness under a system-modal box, over everything else.
pub struct Veil(Picture);

/// The numbers of the process manager's pictures (ADR-0231) begin here, and
/// those of the on-screen keyboard's.
pub const PROCESSES_ID: u32 = 1 << 31;
pub const KEYBOARD_ID: u32 = 1 << 30;
/// The veil's picture, a number no other reaches, and how opaque it is (of
/// 255).
const VEIL_ID: u32 = u32::MAX;
const VEIL_OPACITY: u32 = 128;

impl Veil {
    pub fn new((w, h): (i32, i32)) -> Option<Veil> {
        let all = Rect::at(0, 0, w, h);
        Picture::new(VEIL_ID, all, SHADOW_NONE, |cv| cv.fill(all, all, 0)).map(Veil)
    }

    pub fn placed(&self) -> Placed<'_> { Placed { opacity: VEIL_OPACITY, ..self.0.placed() } }
}

/// What the input bar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    /// The input method's name, on a floating bar only.
    pub name: Option<String>,
    pub mode: Option<String>,
}

/// Where the bar is to be.
#[derive(Debug, Clone, Copy)]
pub enum Home {
    /// In the Task Bar's place for it, or else the desktop's corner.
    Docked(Option<Rect>),
    /// Where the user dragged it.
    Dragged((i32, i32)),
    /// Beside program `slot`'s text cursor, in its frame of that number.
    Beside { slot: u32, frame: u32, window: Rect },
}

/// Where the docked bar goes: `cell`, the Task Bar's place for it, or the
/// corner of the `screen`.
fn docked_place(cell: Option<Rect>, screen: (i32, i32)) -> Rect {
    let desktop = Rect::at(0, 0, screen.0, screen.1);
    let cell = cell.map(|c| Rect::at(c.x0, c.y0, c.width().min(MAX_DOCKED), c.height().min(MAX_DOCKED)).intersect(&desktop));
    cell.filter(|c| !c.is_empty()).unwrap_or_else(|| {
        let (w, h) = DOCKED;
        Rect::at(screen.0 - w - DOCKED_GAP, screen.1 - h - DOCKED_GAP, w, h)
    })
}

/// How far `r` is from the cursor `c`, along the axis where it is more.
fn distance(r: &Rect, c: &Rect) -> i32 {
    let apart = |a: (i32, i32), b: (i32, i32)| b.0.saturating_sub(a.1).max(a.0.saturating_sub(b.1)).max(0);
    apart((r.x0, r.x1), (c.x0, c.x1)).max(apart((r.y0, r.y1), (c.y0, c.y1)))
}

/// The desktop, what of it is in view (not under the on-screen keyboard),
/// and what of that the Task Bar leaves free.
#[derive(Debug, Clone, Copy)]
pub struct Screen { pub size: (i32, i32), pub view: Rect, pub free: Rect }

/// A program's text cursor: the line it is in, where in it, whether the
/// program shows a composition there, and where in the line that begins.
#[derive(Debug, Clone, Copy)]
struct Cursor { line: Area, at: i32, composing: bool, start: i32 }

/// Where a floating bar of `size` goes: close to the text cursor `cursor`,
/// and on neither its `line` nor the list of candidates. Below or above the
/// `window` if that is close, as no text is there; else a line above, over
/// what is written already, a line below, or beside.
fn beside((w, h): (i32, i32), cursor: &Rect, line: &Rect, window: &Rect, list: Option<&Rect>, screen: &Screen) -> Rect {
    let (free, high) = (screen.free, line.height());
    let x = cursor.x0.min(free.x1 - w).max(free.x0);
    let close = |y: &i32| y.saturating_sub(line.y1) <= NEAR && *y >= line.y1;
    let over = |y: &i32| line.y0.saturating_sub(*y).saturating_sub(h) <= NEAR && y.saturating_add(h) <= line.y0;
    let at = |y: i32| (x, y);
    let places = [Some(window.y1.saturating_add(BAR_GAP)).filter(close).map(at), Some(window.y0.saturating_sub(BAR_GAP).saturating_sub(h)).filter(over).map(at),
                  Some(at(line.y0.saturating_sub(high).saturating_sub(h))), Some(at(line.y1.saturating_add(high))),
                  list.map(|l| at(l.y1.saturating_add(BAR_GAP))), list.map(|l| at(l.y0.saturating_sub(BAR_GAP).saturating_sub(h))),
                  list.map(|l| (l.x1.saturating_add(BAR_GAP), l.y0)), list.map(|l| (l.x0.saturating_sub(BAR_GAP).saturating_sub(w), l.y0)),
                  Some((line.x1.saturating_add(BAR_GAP), line.y0)), Some((line.x0.saturating_sub(BAR_GAP).saturating_sub(w), line.y0))];
    let fits = |&(x, y): &(i32, i32)| x >= free.x0 && x <= free.x1 - w && y >= free.y0 && y <= free.y1 - h;
    places.into_iter().flatten().filter(fits).map(|(x, y)| Rect::at(x, y, w, h))
        .find(|r| r.intersect(line).is_empty() && list.is_none_or(|l| r.intersect(l).is_empty()))
        // There is no room for all of them.
        .unwrap_or_else(|| Rect::at(x, line.y1.min(free.y1 - h).max(free.y0), w, h))
}

/// The bar's parts from its own top-left, in an area of `docked`, or as
/// large as they need.
fn cells(look: &Look, docked: Option<(i32, i32)>, face: FontSpec) -> ((i32, i32), Vec<(Rect, Cell)>) {
    let wide = |t: &str| font::text_width(t, face) + 2 * CELL_MARGIN;
    if let Some((w, h)) = docked {
        // A Task Bar's place may have room for the mode alone.
        let mode = if w >= MODE_W.0 + DOCK_W { w - DOCK_W } else { w };
        let mut cells = vec![(Rect::at(0, 0, mode, h), Cell::Mode)];
        if mode < w { cells.push((Rect::at(mode, 0, w - mode, h), Cell::Dock)); }
        return ((w, h), cells);
    }
    let h = font::metrics(face).line_height + 8;
    let name = look.name.as_deref().map(|n| (wide(n).min(MAX_NAME_W), Cell::Name));
    let mode = look.mode.as_deref().map(|m| (wide(m).clamp(MODE_W.0, MODE_W.1), Cell::Mode));
    let mut x = 0;
    let cells = [Some((GRIP_W, Cell::Grip)), name, mode, Some((DOCK_W, Cell::Dock))].into_iter().flatten().map(|(w, c)| {
        x += w;
        (Rect::at(x - w, 0, w, h), c)
    }).collect();
    ((x, h), cells)
}

/// The bar, each part but the grip a button.
fn draw_bar(look: &Look, floats: bool, (w, h): (i32, i32), cells: &[(Rect, Cell)], cv: &mut Canvas, colors: &MenuColors) {
    let face = FontSpec::system();
    cv.fill_rect(0, 0, w, h, colors.bg);
    let down = (h - font::metrics(face).line_height) / 2;
    for (r, cell) in cells {
        cv.fill_rect(r.x0, 0, r.x1, h, colors.sunken_dark);
        cv.fill_rect(r.x0, 0, r.x1 - 1, h - 1, colors.sunken_light);
        cv.fill_rect(r.x0 + 1, 1, r.x1 - 1, h - 1, colors.bg);
        let text = match cell { Cell::Name => look.name.as_deref(), Cell::Mode => look.mode.as_deref(), _ => None }.unwrap_or_default();
        let text = font::fit_text(text, r.width() - 2, face);
        cv.text(r.x0 + (r.width() - font::text_width(text, face)) / 2, down, text, colors.text, face);
        let (x, y) = (r.x0 + r.width() / 2, h / 2);
        match cell {
            Cell::Grip => for x in [x - 2, x + 1] { cv.fill_rect(x, 5, x + 1, h - 5, colors.sunken_dark); },
            // An arrow up to a line, the Task Bar; or down from it.
            Cell::Dock => {
                cv.fill_rect(x - 4, y - 5, x + 3, y - 4, colors.text);
                for i in 0..4 {
                    let half = if floats { i } else { 3 - i };
                    cv.fill_rect(x - 1 - half, y - 1 + i, x + half, y + i, colors.text);
                }
            }
            _ => {}
        }
    }
}

/// What a list was drawn from: the offer's number, the cursor, the view.
type ListOf = (u32, Area, Rect);

#[derive(Default)]
pub struct Overlays {
    list: Option<(ListOf, Picture)>,
    bar: Option<((Look, bool, Rect), Picture)>,
    /// Where the floating bar was put, and in which frame lying where.
    near: Option<((u32, Rect), Rect)>,
    last_id: u32,
    /// Where each program's text cursor is, and whether it shows a
    /// composition there now.
    cursors: HashMap<u32, Cursor>,
}

impl Overlays {
    pub fn cursor(&mut self, slot: u32, line: Area, at: i32, composing: bool) {
        // It begins where the cursor was without it; in another line, as
        // when it is broken, at its left.
        let start = match self.cursors.get(&slot) {
            Some(c) if composing => if (c.line.x, c.line.y) == (line.x, line.y) { c.start } else { 0 },
            _ if composing => 0,
            _ => at,
        };
        self.cursors.insert(slot, Cursor { line, at, composing, start });
    }
    /// The line program `slot`'s text cursor is in.
    pub fn line_of(&self, slot: u32) -> Option<Rect> {
        self.cursors.get(&slot).map(|c| Rect::at(c.line.x, c.line.y, c.line.w.max(1), c.line.h.max(1)))
    }
    pub fn gone(&mut self, slot: u32) { self.cursors.remove(&slot); }

    /// Show `offer`, if any, once its program shows the composition. What
    /// is to be drawn again, and where the list is now, if that changed.
    pub fn list(&mut self, offer: Option<&Offer>, colors: &MenuColors, view: Rect) -> Option<(Vec<Area>, Option<Place>)> {
        let wanted = offer.and_then(|o| {
            let c = self.cursors.get(&o.slot)?;
            let text = Area { x: c.line.x.saturating_add(c.start.clamp(0, c.line.w.max(0))), ..c.line };
            c.composing.then_some((o, o.near.unwrap_or(text)))
        });
        if wanted.map(|(o, a)| (o.number, a, view)) == self.list.as_ref().map(|s| s.0) { return None; }
        let mut damage = self.list.take().map_or_else(Vec::new, |s| item_damage(&s.1.item));
        let Some((offer, cursor)) = wanted else { return Some((damage, None)) };
        let face = FontSpec { cjk: CjkRegion::from_codepage(offer.codepage), ..FontSpec::system() };
        let l = layout(offer, face, view.width());
        let usable: Vec<bool> = offer.candidates.iter().map(|c| has(offer.codepage, c)).collect();
        let (x, y) = place((l.w, l.h), &cursor, &view);
        self.last_id = self.last_id.wrapping_add(1);
        let area = Rect::at(x, y, l.w, l.h);
        let Some(picture) = Picture::new(self.last_id, area, SHADOW_MENU, |cv| l.draw(offer, &usable, cv, colors, face)) else {
            return Some((damage, None));
        };
        damage.extend(item_damage(&picture.item));
        let rows = (l.first..offer.candidates.len().min(l.first + l.rows)).filter(|&i| usable[i])
            .map(|i| (l.row(i - l.first).offset(x, y), i as u16)).collect();
        self.list = Some(((offer.number, cursor, view), picture));
        Some((damage, Some(Place { area, rows })))
    }

    /// Show the input bar with `look` at `home`, or none; not under what
    /// `hidden` says hides it. What is to be drawn again, and where it is.
    pub fn bar(&mut self, wanted: Option<(Look, Home)>, colors: &MenuColors, screen: Screen, hidden: impl Fn(&Rect) -> bool) -> (Vec<Area>, Option<BarPlace>) {
        let face = FontSpec::system();
        let wanted = wanted.and_then(|(look, home)| {
            let docked = if let Home::Docked(cell) = home { Some(docked_place(cell, screen.size)) } else { None };
            let (size, cells) = cells(&look, docked.map(|r| (r.width(), r.height())), face);
            let area = match home {
                Home::Docked(_) => docked?,
                Home::Dragged((x, y)) => {
                    let v = screen.view;
                    Rect::at(x.min(v.x1 - size.0).max(v.x0), y.min(v.y1 - size.1).max(v.y0), size.0, size.1)
                }
                Home::Beside { slot, frame, window } => self.beside(size, slot, (frame, window), &screen)?,
            };
            (!hidden(&area)).then_some((look, docked.is_none(), area, cells))
        });
        let Some((look, floats, area, cells)) = wanted else {
            return (self.bar.take().map_or_else(Vec::new, |b| item_damage(&b.1.item)), None);
        };
        let mut damage = Vec::new();
        let same = self.bar.as_ref().map(|((l, f, at), _)| ((l, *f, at.width(), at.height()) == (&look, floats, area.width(), area.height()), *at == area));
        match (same, &mut self.bar) {
            (Some((true, true)), _) => {}
            // Dragged, it is the same picture elsewhere.
            (Some((true, false)), Some(((_, _, at), p))) => {
                damage.extend(item_damage(&p.item));
                (*at, p.item.x, p.item.y) = (area, area.x0, area.y0);
                damage.extend(item_damage(&p.item));
            }
            _ => {
                damage.extend(self.bar.take().iter().flat_map(|b| item_damage(&b.1.item)));
                self.last_id = self.last_id.wrapping_add(1);
                let size = (area.width(), area.height());
                let picture = Picture::new(self.last_id, area, if floats { SHADOW_MENU } else { SHADOW_NONE }, |cv| draw_bar(&look, floats, size, &cells, cv, colors));
                damage.extend(picture.iter().flat_map(|p| item_damage(&p.item)));
                self.bar = picture.map(|p| ((look, floats, area), p));
            }
        }
        let place = self.bar.is_some().then(|| BarPlace { area, cells: cells.into_iter().map(|(r, c)| (r.offset(area.x0, area.y0), c)).collect() });
        (damage, place)
    }

    /// Where a bar of `size` floats beside `slot`'s text cursor in `frame`.
    /// It stays where it is while that will do: one that went with every
    /// character would be hard to look at and to point at.
    fn beside(&mut self, size: (i32, i32), slot: u32, frame: (u32, Rect), screen: &Screen) -> Option<Rect> {
        let Cursor { line, at, .. } = *self.cursors.get(&slot)?;
        // A program's word: brought onto the desktop.
        let on = |v: i32, most: i32| v.clamp(0, most - 1);
        let (w, h) = screen.size;
        let line = Rect::at(on(line.x, w), on(line.y, h), line.w.clamp(1, w), line.h.clamp(1, h));
        let cursor = Rect::at(on(line.x0.saturating_add(at.max(0)), w), line.y0, 1, line.height());
        let list = self.list.as_ref().map(|(_, p)| Rect::at(p.item.x, p.item.y, p.item.parts[0].w, p.item.parts[0].h));
        let stays = self.near.filter(|(at, _)| *at == frame).map(|(_, r)| Rect::at(r.x0, r.y0, size.0, size.1)).filter(|r| {
            screen.free.contains(r) && r.intersect(&line).is_empty() && distance(r, &cursor) <= FAR
                && list.is_none_or(|l| r.intersect(&l).is_empty())
        });
        let area = stays.unwrap_or_else(|| beside(size, &cursor, &line, &frame.1, list.as_ref(), screen));
        self.near = Some((frame, area));
        Some(area)
    }

    /// The system colours changed.
    pub fn redraw(&mut self) -> Vec<Area> {
        [self.list.take().map(|s| s.1), self.bar.take().map(|s| s.1)].into_iter().flatten().flat_map(|p| item_damage(&p.item)).collect()
    }

    /// Whether the list shows what is typed into program `slot`.
    pub fn list_of(&self, slot: u32) -> bool { self.list.as_ref().is_some_and(|((of, ..), _)| *of == slot) }

    /// They lie over everything else, the list on top.
    pub fn placed(&self) -> impl Iterator<Item = Placed<'_>> {
        self.bar.iter().map(|s| s.1.placed()).chain(self.list.iter().map(|s| s.1.placed()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::proto::USUAL_KEYS;
    use crate::loader::codepage::CP_UTF8;

    const SCREEN: (i32, i32) = (1024, 768);
    const VIEW: Rect = Rect { x0: 0, y0: 0, x1: 1024, y1: 768 };
    const WHOLE: Screen = Screen { size: SCREEN, view: Rect { x0: 0, y0: 0, x1: SCREEN.0, y1: SCREEN.1 }, free: Rect { x0: 0, y0: 0, x1: SCREEN.0, y1: SCREEN.1 } };
    const CURSOR: Area = Area { x: 100, y: 200, w: 2, h: 16 };

    fn offer(n: usize, selected: usize) -> Offer {
        Offer { slot: 3, number: 1, candidates: (0..n).map(|i| format!("w{i}")).collect(), selected, keys: USUAL_KEYS.into(), codepage: CP_UTF8, shown: true, near: None }
    }

    #[test]
    fn it_lies_beside_the_cursor_and_on_the_desktop() {
        assert_eq!(place((80, 100), &CURSOR, &VIEW), (100, 216));
        assert_eq!(place((80, 100), &Area::new(1000, 700, 2, 16), &VIEW), (944, 600), "above, and left of the edge");
        assert_eq!(place((80, 100), &Area::new(-50, -90, 2, 16), &VIEW), (0, 0));
        assert_eq!(place((80, 100), &Area::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX), &VIEW), (944, 668), "a program's nonsense");
        assert_eq!(place((80, 900), &CURSOR, &VIEW), (100, 0), "higher than the desktop");
        let seen = Rect { y0: 150, y1: 300, ..VIEW };
        assert_eq!(place((80, 100), &CURSOR, &seen), (100, 200), "no room above it either");
        assert_eq!(place((80, 40), &CURSOR, &seen), (100, 216));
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
        assert!(c.list(Some(&o), &colors, VIEW).is_none(), "no cursor known");
        c.cursor(3, CURSOR, 0, false);
        assert!(c.list(Some(&o), &colors, VIEW).is_none(), "nothing composed yet");
        c.cursor(3, CURSOR, 0, true);
        let (damage, at) = c.list(Some(&o), &colors, VIEW).expect("it shows");
        let at = at.unwrap();
        assert_eq!((at.area.x0, at.area.y0, at.rows.len()), (100, 216, 9));
        assert!(at.rows.iter().all(|(r, _)| at.area.contains(r)));
        assert!(!damage.is_empty() && c.placed().count() == 1);
        assert!(c.list(Some(&o), &colors, VIEW).is_none(), "as it is");
        c.cursor(3, Area { x: 300, ..CURSOR }, 0, true);
        assert_eq!(c.list(Some(&o), &colors, VIEW).unwrap().1.unwrap().area.x0, 300);
        c.cursor(3, CURSOR, 0, false);
        let (damage, at) = c.list(Some(&o), &colors, VIEW).unwrap();
        assert!(at.is_none() && !damage.is_empty() && c.placed().count() == 0);
    }

    fn look(name: Option<&str>, mode: &str) -> Look { Look { name: name.map(String::from), mode: Some(mode.into()) } }

    #[test]
    fn the_docked_bar_is_in_the_task_bar_or_the_corner() {
        assert_eq!(docked_place(None, SCREEN), Rect::at(978, 744, 44, 22));
        assert_eq!(docked_place(Some(Rect::at(900, 2, 28, 24)), SCREEN), Rect::at(900, 2, 28, 24));
        assert_eq!(docked_place(Some(Rect::at(0, 0, 1024, 768)), SCREEN), Rect::at(0, 0, 64, 64), "not a program's whole window");
        assert_eq!(docked_place(Some(Rect::at(5000, 2, 28, 24)), SCREEN), docked_place(None, SCREEN));
        let (mut o, colors) = (Overlays::default(), MenuColors::default());
        let mut show = |mode: Option<&str>| o.bar(mode.map(|m| (look(None, m), Home::Docked(None))), &colors, WHOLE, |_| false);
        let (damage, at) = show(Some(OFF));
        let at = at.unwrap();
        assert_eq!((damage, at.cells.iter().map(|c| c.1).collect::<Vec<_>>()), (vec![Area::new(978, 744, 44, 22)], vec![Cell::Mode, Cell::Dock]));
        assert_eq!(show(Some(OFF)).0, [], "as it is");
        assert_eq!(show(Some("あ")).0.len(), 2);
        assert_eq!(show(None).0.len(), 1);
        assert_eq!(o.redraw().len(), 0);
        let narrow = o.bar(Some((look(None, "あ"), Home::Docked(Some(Rect::at(900, 2, 28, 24))))), &colors, WHOLE, |_| false).1.unwrap();
        assert_eq!(narrow.cells, [(Rect::at(900, 2, 28, 24), Cell::Mode)], "a place for the mode alone");
        assert_eq!((o.redraw().len(), o.placed().count()), (1, 0));
    }

    /// The list is below where the composition begins, and stays there as it
    /// grows; not at the left of a long line.
    #[test]
    fn the_list_is_where_the_composition_begins() {
        let (mut c, colors, line) = (Overlays::default(), MenuColors::default(), Area::new(100, 200, 600, 16));
        let mut x = |line, at, composing| {
            c.cursor(3, line, at, composing);
            c.list(Some(&offer(2, 0)), &colors, VIEW);
            c.list.as_ref().map(|(_, p)| p.item.x)
        };
        assert_eq!(x(line, 0, false), None);
        let left = x(line, 14, true).unwrap();
        assert_eq!(x(line, 200, false), None);
        assert_eq!((x(line, 214, true), x(line, 260, true)), (Some(left + 200), Some(left + 200)));
        assert_eq!(x(Area { y: 216, ..line }, 20, true), Some(left), "broken into the next line");
    }

    /// Below a window that ends close by, else above the cursor's line, and
    /// never on the cursor or the list.
    #[test]
    fn the_floating_bar_is_beside_the_text_cursor() {
        let size = (100, 24);
        let (cursor, window) = (Rect::at(100, 200, 2, 16), Rect::at(50, 50, 400, 250));
        let beside = |size, line: &Rect, window: &Rect, list: Option<&Rect>, screen| beside(size, line, line, window, list, &screen);
        let below = Screen { view: WHOLE.view, size: SCREEN, free: Rect::at(0, 28, SCREEN.0, SCREEN.1 - 28) };
        assert_eq!(beside(size, &Rect::at(100, 60, 2, 16), &Rect::at(50, 40, 400, 400), None, below).y0, 92, "not on the Task Bar");
        assert_eq!(beside(size, &cursor, &window, None, WHOLE), Rect::at(100, 304, 100, 24), "below the window");
        assert_eq!(beside(size, &cursor, &Rect::at(0, 0, 1024, 768), None, WHOLE), Rect::at(100, 160, 100, 24), "a line above");
        assert_eq!(beside(size, &Rect::at(1000, 4, 2, 16), &Rect::at(0, 0, 1024, 768), None, WHOLE), Rect::at(924, 36, 100, 24), "a line below, on the desktop");
        assert_eq!(beside(size, &cursor, &Rect::at(50, 150, 400, 400), None, WHOLE), Rect::at(100, 122, 100, 24), "above the window, whose title shows");
        let list = Rect::at(100, 150, 80, 50);
        let moved = beside(size, &cursor, &Rect::at(0, 0, 1024, 768), Some(&list), WHOLE);
        assert!(moved.intersect(&list).is_empty() && moved.intersect(&cursor).is_empty(), "{moved:?}");
        let screen_edge = (SCREEN.0 - 1, SCREEN.1 - 1);
        let odd = beside(size, &Rect::at(screen_edge.0, screen_edge.1, 2, 700), &window, None, WHOLE);
        assert!(Rect::at(0, 0, SCREEN.0, SCREEN.1).contains(&odd), "a program's nonsense: {odd:?}");
        // Between two rows that are full: at the side.
        let tall = Rect::at(90, 0, 200, 768);
        let aside = beside(size, &cursor, &Rect::at(0, 0, 1024, 768), Some(&tall), WHOLE);
        assert_eq!(aside, Rect::at(294, 0, 100, 24));
    }

    /// It stays while the cursor moves about, and goes after one that comes
    /// upon it, gets far away or is in another window; dragged it stays.
    #[test]
    fn the_floating_bar_does_not_follow_every_character() {
        let (mut o, colors, window) = (Overlays::default(), MenuColors::default(), Rect::at(0, 0, 1024, 768));
        let at = |o: &mut Overlays, x, y, frame| {
            o.cursor(3, Area::new(x, y, 2, 16), 0, false);
            o.bar(Some((look(Some("Engine"), "あ"), Home::Beside { slot: 3, frame, window })), &colors, WHOLE, |_| false).1.map(|p| (p.area.x0, p.area.y0))
        };
        let first = at(&mut o, 100, 300, 7).unwrap();
        assert_eq!(at(&mut o, 260, 316, 7), Some(first));
        assert_ne!(at(&mut o, first.0 + 4, first.1 + 4, 7), Some(first), "it is in the way");
        let second = at(&mut o, 100, 300, 7).unwrap();
        assert_ne!(at(&mut o, 100, 700, 7), Some(second), "far away");
        assert_eq!(at(&mut o, 100, 300, 8), Some(first), "another window");
        // In a wide line it is by the cursor, not where the line begins.
        o.cursor(3, Area::new(100, 300, 900, 16), 700, false);
        let wide = o.bar(Some((look(Some("Engine"), "あ"), Home::Beside { slot: 3, frame: 9, window })), &colors, WHOLE, |_| false).1.unwrap();
        assert_eq!((wide.area.x0, wide.area.y1), (800, 284));
        let dragged = |o: &mut Overlays, x, y| o.bar(Some((look(Some("Engine"), "あ"), Home::Dragged((x, y)))), &colors, WHOLE, |_| false);
        let ids = |o: &Overlays| o.placed().map(|p| p.key.1).collect::<Vec<_>>();
        let id = ids(&o);
        let (damage, place) = dragged(&mut o, 5000, -20);
        let place = place.unwrap();
        assert_eq!((place.area.x1, place.area.y0, ids(&o)), (SCREEN.0, 0, id), "on the desktop, the same picture");
        assert!(damage.len() >= 2);
        assert_eq!(place.cells.iter().map(|c| c.1).collect::<Vec<_>>(), [Cell::Grip, Cell::Name, Cell::Mode, Cell::Dock]);
        let seen = Screen { view: Rect::at(0, 200, SCREEN.0, SCREEN.1 - 200), ..WHOLE };
        let moved = o.bar(Some((look(Some("Engine"), "あ"), Home::Dragged((5000, -20)))), &colors, seen, |_| false).1.unwrap();
        assert_eq!(moved.area.y0, 200, "in view while the desktop is moved up");
        assert!(place.cells.iter().all(|(r, _)| place.area.contains(r)));
        assert!(o.bar(Some((look(None, "A"), Home::Beside { slot: 9, frame: 1, window })), &colors, WHOLE, |_| false).1.is_none(), "no cursor known");
        assert!(o.bar(Some((look(None, "A"), Home::Docked(None))), &colors, WHOLE, |_| true).1.is_none(), "under a menu");
    }

    #[test]
    fn what_the_code_page_lacks_cannot_be_chosen() {
        let mut c = Overlays::default();
        c.cursor(3, CURSOR, 0, true);
        let candidates: Vec<String> = ["日本", "한국", "ab"].map(String::from).into();
        let rows = |c: &mut Overlays, number, codepage| {
            let o = Offer { slot: 3, number, candidates: candidates.clone(), selected: 0, keys: USUAL_KEYS.into(), codepage, shown: true, near: None };
            c.list(Some(&o), &MenuColors::default(), VIEW).unwrap().1.unwrap().rows.iter().map(|r| r.1).collect::<Vec<_>>()
        };
        assert_eq!(rows(&mut c, 1, 932), [0, 2]);
        assert_eq!(rows(&mut c, 2, 850), [2]);
        assert_eq!(rows(&mut c, 3, CP_UTF8), [0, 1, 2]);
    }
}
