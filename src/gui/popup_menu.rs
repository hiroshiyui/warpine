// SPDX-License-Identifier: GPL-3.0-or-later

//! A pop-up menu drawn by the renderer as an overlay on the desktop: a list
//! of items (id, text with a `~` mnemonic, accelerator text, enabled,
//! checked, separators), chosen with the mouse or the keyboard. The VIO
//! window's system menu uses it; it does not depend on a guest menu window,
//! so frames whose menus Warpine draws itself (a PM frame's system menu) can
//! use it too.
//!
//! It looks like the pull-downs of the menu bar (`draw_menu_pulldown` in
//! `sdl_renderer.rs`). Keyboard handling is modelled on PM menus: Up / Down
//! move the selection, Home / End go to the first / last item, Enter
//! chooses, Esc closes, a letter chooses the item with that mnemonic.
//! Which items the arrows skip (separators and disabled items) and that a
//! click on a disabled item keeps the menu open are Warpine's choices.

use super::canvas::Canvas;
use super::damage::Rect;
use super::font::{self, FontSpec};
use super::surface::MAX_SURFACE_DIM;
use crate::loader::constants::{MENU_DROPDOWN_ITEM_H, MIA_CHECKED, MIA_HILITED};
use crate::loader::menu_layout::{columns, next_column, Begins, Cell, Layout, PICTURE_PAD};
use crate::loader::pm_types::{menu_label, MenuPicture};

/// Menu background, edge, text and highlight colours (shared with the menu
/// bar and its pull-downs).
pub(super) const MENU_BG_COLOR: u32 = crate::loader::constants::WARP3_FACE;
pub(super) const MENU_EDGE_COLOR: u32 = 0x0080_8080;
pub(super) const MENU_TEXT_COLOR: u32 = 0x0000_0000;
/// The selected item's background and text: the menu's own, as in OS/2
/// Warp 3, which shows the selection by a sunken frame around the item
/// ([`selection_parts`]).
pub(super) const MENU_HILITE_COLOR: u32 = MENU_BG_COLOR;
pub(super) const MENU_HILITE_TEXT: u32 = MENU_TEXT_COLOR;
/// The selection frame's shadowed (top and left) and lit (bottom and
/// right) edges.
pub(super) const MENU_SUNKEN_DARK: u32 = 0x0080_8080;
pub(super) const MENU_SUNKEN_LIGHT: u32 = 0x00FF_FFFF;
/// Text of a disabled (greyed) item.
pub(super) const MENU_DISABLED_TEXT: u32 = 0x0080_8080;

/// The colours menus are drawn in: the system colours `SYSCLR_MENU`,
/// `SYSCLR_MENUTEXT`, `SYSCLR_MENUHILITEBGND`, `SYSCLR_MENUHILITE` and
/// `SYSCLR_MENUDISABLEDTEXT`, and the selection frame's `SYSCLR_BUTTONDARK`
/// and `SYSCLR_BUTTONLIGHT`, which `WinSetSysColors` changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuColors {
    pub bg: u32,
    pub text: u32,
    pub hilite: u32,
    pub hilite_text: u32,
    pub disabled: u32,
    pub sunken_dark: u32,
    pub sunken_light: u32,
}

impl Default for MenuColors {
    fn default() -> Self {
        MenuColors { bg: MENU_BG_COLOR, text: MENU_TEXT_COLOR, hilite: MENU_HILITE_COLOR,
                     hilite_text: MENU_HILITE_TEXT, disabled: MENU_DISABLED_TEXT,
                     sunken_dark: MENU_SUNKEN_DARK, sunken_light: MENU_SUNKEN_LIGHT }
    }
}

impl MenuColors {
    /// The menu colours of the system colour table.
    pub fn of(table: &crate::loader::pm_syscolor::SysColorTable) -> Self {
        use crate::loader::constants::{SYSCLR_BUTTONDARK, SYSCLR_BUTTONLIGHT, SYSCLR_MENU,
                                       SYSCLR_MENUDISABLEDTEXT, SYSCLR_MENUHILITE, SYSCLR_MENUHILITEBGND,
                                       SYSCLR_MENUTEXT};
        let d = MenuColors::default();
        MenuColors {
            bg: table.get(SYSCLR_MENU).unwrap_or(d.bg),
            text: table.get(SYSCLR_MENUTEXT).unwrap_or(d.text),
            hilite: table.get(SYSCLR_MENUHILITEBGND).unwrap_or(d.hilite),
            hilite_text: table.get(SYSCLR_MENUHILITE).unwrap_or(d.hilite_text),
            disabled: table.get(SYSCLR_MENUDISABLEDTEXT).unwrap_or(d.disabled),
            sunken_dark: table.get(SYSCLR_BUTTONDARK).unwrap_or(d.sunken_dark),
            sunken_light: table.get(SYSCLR_BUTTONLIGHT).unwrap_or(d.sunken_light),
        }
    }
}

/// How a selected menu item `r` is drawn, in order: its background in
/// `SYSCLR_MENUHILITEBGND`, then a one-pel sunken frame, shadowed at the
/// top and left and lit at the bottom and right, as OS/2 Warp 3 draws the
/// selection in menu bars, pull-downs and pop-up menus.
pub(super) fn selection_parts(r: Rect, colors: &MenuColors) -> [(Rect, u32); 5] {
    [
        (r, colors.hilite),
        (Rect::new(r.x0, r.y0, r.x1, r.y0 + 1), colors.sunken_dark),
        (Rect::new(r.x0, r.y0, r.x0 + 1, r.y1), colors.sunken_dark),
        (Rect::new(r.x0, r.y1 - 1, r.x1, r.y1), colors.sunken_light),
        (Rect::new(r.x1 - 1, r.y0, r.x1, r.y1), colors.sunken_light),
    ]
}

/// Height of an item row and of a separator row.
pub const POPUP_ITEM_H: i32 = MENU_DROPDOWN_ITEM_H;
/// The tallest face a pop-up menu's items take, in pels (Warpine's own
/// bound: rows grow with the font up to it, round seven P5).
pub const MAX_POPUP_FACE_PX: u16 = 64;

/// `face` as a pop-up menu draws its items: its `PP_FONTNAMESIZE` face,
/// at most [`MAX_POPUP_FACE_PX`] high.
pub fn popup_face(face: FontSpec) -> FontSpec {
    FontSpec { px: face.px.min(MAX_POPUP_FACE_PX), ..face }
}

/// The height of a pop-up menu's rows in `face`: the default row
/// ([`POPUP_ITEM_H`], which the system font's lines fill), or a line of a
/// taller face, so a larger `PP_FONTNAMESIZE` grows the rows rather than
/// being shrunk to them (round seven P5; Warpine's own measure).
pub fn popup_row_h(face: FontSpec) -> i32 {
    font::metrics(popup_face(face)).line_height.max(POPUP_ITEM_H)
}
pub const POPUP_SEPARATOR_H: i32 = 8;
pub use crate::loader::constants::MENU_BOTTOM_PAD;
/// Left margin, holding the check mark of a checked item.
pub const POPUP_CHECK_W: i32 = 16;
/// Right margin, and the gap between an item's text and its accelerator.
pub const POPUP_RIGHT_PAD: i32 = 8;
pub const POPUP_ACCEL_GAP: i32 = 24;
/// Width of the menu's edge.
const POPUP_EDGE: i32 = 1;

/// One item of a [`PopupMenu`].
#[derive(Clone, Debug, PartialEq)]
pub struct PopupItem {
    /// What choosing the item reports.
    pub id: u32,
    /// Label; `~` marks the mnemonic letter that follows it.
    pub text: String,
    /// Accelerator shown right-aligned ("Alt+F4"), or empty.
    pub accel: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    /// The cascade the item opens (`MIS_SUBMENU`); empty for other items.
    pub submenu: Vec<PopupItem>,
    /// Whether it opens a cascade: also one that is empty until its owner
    /// fills it (`WM_INITMENU`).
    pub cascades: bool,
    /// An `MIS_STATIC` item: shown as others, and never chosen.
    pub fixed: bool,
    /// A conditional cascade's default (`MS_CONDITIONALCASCADE`): choosing
    /// the item (a click, Enter, its mnemonic) chooses this item of its
    /// cascade instead of opening it.
    pub default: Option<u32>,
    /// What it shows in place of its text.
    pub picture: Option<ItemPicture>,
    /// How it begins (`MIS_BREAK`, `MIS_BREAKSEPARATOR`).
    pub begins: Begins,
    /// One of the menu's buttons (`MIS_BUTTONSEPARATOR`), which the cursor
    /// does not go to.
    pub button: bool,
}

/// An item's picture.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemPicture {
    /// A bitmap in the text's place.
    Bitmap(MenuPicture),
    /// What the item's owner drew of the whole item, measured as this wide
    /// and high.
    Owner(Option<MenuPicture>, (i32, i32)),
}

impl PopupItem {
    /// An item that can be chosen when `enabled`.
    pub fn new(id: u32, text: &str, accel: &str, enabled: bool) -> PopupItem {
        PopupItem { id, text: text.into(), accel: accel.into(), enabled, checked: false, separator: false,
                    submenu: Vec::new(), cascades: false, fixed: false, default: None,
                    picture: None, begins: Begins::Next, button: false }
    }

    /// A horizontal rule between groups of items.
    pub fn separator() -> PopupItem {
        PopupItem { separator: true, ..PopupItem::new(0, "", "", false) }
    }

    /// The item with a check mark when `checked`.
    pub fn checked(self, checked: bool) -> PopupItem {
        PopupItem { checked, ..self }
    }

    /// The item opening the cascade `submenu`, choosing its item `default`
    /// instead when it has one.
    pub fn with_submenu(self, submenu: Vec<PopupItem>, default: Option<u32>) -> PopupItem {
        PopupItem { submenu, cascades: true, default, ..self }
    }

    /// The item for information only when `fixed`.
    pub fn fixed(self, fixed: bool) -> PopupItem {
        PopupItem { fixed, ..self }
    }

    /// Whether the item can be selected and chosen.
    fn selectable(&self) -> bool {
        self.enabled && !self.separator && !self.fixed
    }

    /// Whether the cursor stops at it.
    fn cursor_stops(&self) -> bool {
        self.selectable() && !self.button
    }

    /// The mnemonic letter (after `~`), lowercase.
    fn mnemonic(&self) -> Option<char> {
        let mut chars = self.text.chars();
        while let Some(c) = chars.next() {
            if c == '~' {
                return chars.next().map(|m| m.to_lowercase().next().unwrap_or(m));
            }
        }
        None
    }

}

/// A key that works an open pop-up menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKey { Up, Down, Left, Right, Home, End, Enter, Esc, Char(char) }

/// What an input did to the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupAction {
    /// The menu stays open (its look may have changed).
    Stay,
    /// The menu closes without a choice.
    Close,
    /// The item with this id was chosen; the menu closes.
    Choose(u32),
    /// An arrow key went past the menu's beginning (`previous`) or its end.
    Next { previous: bool },
}

/// How many cascades can be open below the pop-up menu: as many as below a
/// menu bar's pull-down (`menubar::MAX_CASCADE_DEPTH`).
pub const POPUP_MAX_CASCADES: usize = 3;

/// The pop-up menu or one of its open cascades.
struct Level {
    items: Vec<PopupItem>,
    /// Where it is on the desktop.
    rect: Rect,
    /// The highlighted item.
    selected: Option<usize>,
    /// The row of the level above that opened it (0 for the pop-up menu).
    from: usize,
    /// Where its items lie within it.
    at: Layout,
}

impl Level {
    /// Top of item `index` relative to the level's top edge.
    fn item_top(&self, index: usize) -> i32 {
        self.at.items.get(index).map_or(POPUP_EDGE, |r| r.y0)
    }

    /// The item under screen point `(x, y)`.
    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        self.at.at(x - self.rect.x0, y - self.rect.y0)
    }

    /// The next item that can be chosen after (`step` 1) or before
    /// (`step` -1) the selection, wrapping around.
    fn step(&self, step: isize) -> Option<usize> {
        let n = self.items.len() as isize;
        if n == 0 { return None; }
        let start = self.selected.map_or(if step > 0 { -1 } else { n }, |s| s as isize);
        (1..=n).map(|k| (start + k * step).rem_euclid(n) as usize)
            .find(|&i| self.items[i].cursor_stops())
    }
}

/// The size of a menu listing `items`, at most the `desktop`'s (see
/// [`menu_limit`]): the menu is rendered into a pixmap of this size, so a
/// menu of very many or very long items must not make it gigabytes large.
/// What lies beyond the desktop would not show anyway (the menu is moved
/// onto it); a menu that fits keeps its natural size.
/// The size a pop-up menu of `items` in `face` is drawn at on a `desktop`
/// (round five S2: a pop-up menu window reports it, so a program can place
/// the menu, as the Task Bar hangs its menus below it).
pub fn popup_extent(items: &[PopupItem], desktop: (i32, i32), face: FontSpec) -> (i32, i32) {
    menu_size(items, desktop, popup_face(face))
}

/// Where `items` lie in a pop-up menu in `face`, from its top-left corner,
/// its edges counted.
pub fn popup_layout(items: &[PopupItem], face: FontSpec) -> Layout {
    let spec = popup_face(face);
    let accel_w = items.iter().map(|i| font::text_width(&i.accel, spec)).max().unwrap_or(0);
    let arrow_w = if items.iter().any(|i| i.cascades) { SUBMENU_ARROW_X } else { 0 };
    let around = POPUP_CHECK_W + if accel_w > 0 { POPUP_ACCEL_GAP + accel_w } else { 0 } + POPUP_RIGHT_PAD + arrow_w;
    // All items have one height (menu_layout.rs); a separator is lower.
    let row_h = items.iter().map(|i| match &i.picture {
        Some(ItemPicture::Bitmap(p)) => p.h as i32 + 2 * PICTURE_PAD,
        Some(ItemPicture::Owner(_, (_, h))) => *h,
        None => 0,
    }).fold(popup_row_h(spec), i32::max);
    let cells: Vec<Cell> = items.iter().map(|i| {
        let (w, h) = match &i.picture {
            _ if i.separator => (0, POPUP_SEPARATOR_H),
            Some(ItemPicture::Bitmap(p)) => ((p.w as i32).saturating_add(around), row_h),
            Some(ItemPicture::Owner(_, (w, _))) if *w > 0 => (*w, row_h),
            _ => (font::text_width(&menu_label(&i.text), spec).saturating_add(around), row_h),
        };
        Cell { w, h, begins: i.begins, button: i.button }
    }).collect();
    columns(&cells, 0).grown((POPUP_EDGE, POPUP_EDGE), (2 * POPUP_EDGE, 2 * POPUP_EDGE + MENU_BOTTOM_PAD))
}

fn menu_size(items: &[PopupItem], desktop: (i32, i32), spec: FontSpec) -> (i32, i32) {
    fitted(&popup_layout(items, spec), desktop)
}

/// The size of `layout` on a `desktop`.
fn fitted(layout: &Layout, desktop: (i32, i32)) -> (i32, i32) {
    let (max_w, max_h) = menu_limit(desktop);
    (layout.w.min(max_w), layout.h.min(max_h))
}

/// The largest menu level on a `desktop` (width, height): the desktop,
/// itself bounded by [`MAX_SURFACE_DIM`] as every surface is, and at least
/// one pel.
fn menu_limit(desktop: (i32, i32)) -> (i32, i32) {
    let cap = |v: i32| v.clamp(1, MAX_SURFACE_DIM as i32);
    (cap(desktop.0), cap(desktop.1))
}

/// An open pop-up menu and its open cascades, placed on the desktop
/// (screen coordinates).
pub struct PopupMenu {
    /// The pop-up menu, then each open cascade.
    levels: Vec<Level>,
    /// The desktop's size, which every level stays on.
    desktop: (i32, i32),
    /// The item button 1 went down on (chosen when it comes up over it).
    pressed: bool,
    /// The menu as last drawn (`rect`-sized), and whether it is out of date.
    pixels: Vec<u32>,
    stale: bool,
    /// The menu as last drawn at a scale (HiDPI step 4), with the scale;
    /// out of date with `pixels`.
    hires: Option<(f64, Vec<u32>)>,
    colors: MenuColors,
    /// The face the items are measured and drawn in (the menu's
    /// `PP_FONTNAMESIZE`, its rows growing with it; the system font by
    /// default).
    face: FontSpec,
}

impl PopupMenu {
    /// Open a menu of `items` with its top-left corner at screen `(x, y)`,
    /// moved as needed to lie on a `desktop` (width, height) desktop. With
    /// `select_first` (opened from the keyboard) the first item that can be
    /// chosen is highlighted.
    pub fn new(items: Vec<PopupItem>, x: i32, y: i32, desktop: (i32, i32), select_first: bool) -> PopupMenu {
        Self::with_face(items, x, y, desktop, select_first, FontSpec::system())
    }

    /// [`PopupMenu::new`] with its items in `face`, the rows as high as it
    /// needs ([`popup_row_h`]).
    pub fn with_face(items: Vec<PopupItem>, x: i32, y: i32, desktop: (i32, i32), select_first: bool,
                     face: FontSpec) -> PopupMenu {
        let face = popup_face(face);
        let at = popup_layout(&items, face);
        let (w, h) = fitted(&at, desktop);
        let x = x.min(desktop.0 - w).max(0);
        let y = y.min(desktop.1 - h).max(0);
        let selected = if select_first { items.iter().position(PopupItem::cursor_stops) } else { None };
        let level = Level { items, rect: Rect::at(x, y, w, h), selected, from: 0, at };
        PopupMenu { levels: vec![level], desktop, pressed: false, pixels: Vec::new(), stale: true, hires: None,
                    colors: MenuColors::default(), face }
    }

    /// Draw the menu in `colors` from now on (redrawn when they changed).
    pub fn set_colors(&mut self, colors: MenuColors) {
        if self.colors != colors {
            self.colors = colors;
            self.stale = true;
        }
    }

    /// Where the menu and its open cascades are on the desktop: the
    /// rectangle holding them all.
    pub fn rect(&self) -> Rect {
        self.levels.iter().skip(1).fold(self.levels[0].rect, |r, l| r.union(&l.rect))
    }

    /// The menu's and its open cascades' rectangles within [`rect`](Self::rect)
    /// (what of [`pixels`](Self::pixels) shows).
    pub fn parts(&self) -> Vec<Rect> {
        let r = self.rect();
        self.levels.iter().map(|l| l.rect.offset(-r.x0, -r.y0)).collect()
    }

    /// The pop-up menu's own items.
    pub fn items(&self) -> &[PopupItem] {
        &self.levels[0].items
    }

    /// How many cascades are open.
    pub fn cascades(&self) -> usize {
        self.levels.len() - 1
    }

    /// The highlighted item of the innermost open menu.
    pub fn selected(&self) -> Option<usize> {
        self.deepest().selected
    }

    /// The id of the highlighted item of the innermost open menu.
    pub fn selected_id(&self) -> Option<u32> {
        let l = self.deepest();
        l.selected.and_then(|i| l.items.get(i)).filter(|i| !i.separator).map(|i| i.id)
    }

    fn deepest(&self) -> &Level {
        self.levels.last().expect("a pop-up menu has a level")
    }

    /// The index of the item `id` (not a separator) of the pop-up menu.
    fn index_of(&self, id: u32) -> Option<usize> {
        self.levels[0].items.iter().position(|i| !i.separator && i.id == id)
    }

    /// The middle of item `id`'s row, relative to the menu's top edge.
    pub fn item_middle(&self, id: u32) -> Option<i32> {
        let l = &self.levels[0];
        self.index_of(id).map(|i| (l.at.items[i].y0 + l.at.items[i].y1) / 2)
    }

    /// Highlight item `id` of the pop-up menu when it can be chosen.
    pub fn highlight(&mut self, id: u32) {
        if let Some(i) = self.index_of(id).filter(|&i| self.levels[0].items[i].selectable()) {
            self.select(0, Some(i));
        }
    }

    /// The level and item under screen point `(x, y)`, innermost first:
    /// `(level, None)` when the point is on a level's edge.
    fn hit(&self, x: i32, y: i32) -> Option<(usize, Option<usize>)> {
        self.levels.iter().enumerate().rev()
            .find(|(_, l)| l.rect.contains(&Rect::at(x, y, 1, 1)))
            .map(|(n, l)| (n, l.item_at(x, y)))
    }

    /// The level and item under screen point `(x, y)`, if any.
    pub fn item_at(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        self.hit(x, y).and_then(|(n, i)| i.map(|i| (n, i)))
    }

    /// Whether screen point `(x, y)` is on the menu or an open cascade.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.hit(x, y).is_some()
    }

    fn select(&mut self, level: usize, index: Option<usize>) {
        let l = &mut self.levels[level];
        self.stale |= l.selected != index;
        l.selected = index;
    }

    /// Close the cascades below `level`.
    fn close_below(&mut self, level: usize) {
        if self.levels.len() > level + 1 {
            self.levels.truncate(level + 1);
            self.stale = true;
        }
    }

    /// Open the cascade of item `index` of `level` (closing any other below
    /// it): beside the item's row, on its right, or on its left when there
    /// is no room (Warpine's choice, as its pull-downs' cascades). With
    /// `select_first` its first item that can be chosen is highlighted.
    /// The menu's items replaced by `items` (its owner changed them in an
    /// open cascade's `WM_INITMENU`, round five P6): each open level takes
    /// the new items of the row it was opened from, resized where it is, a
    /// level whose row has no cascade any more closing with those below;
    /// the highlights stay where they still fall on an item.
    pub fn replace_items(&mut self, items: Vec<PopupItem>) {
        let mut levels = std::mem::take(&mut self.levels).into_iter();
        let Some(first) = levels.next() else { return };
        let mut placed = vec![self.resized(first, items)];
        for level in levels {
            let parent = placed.last().expect("the pop-up menu");
            let Some(sub) = parent.items.get(level.from).filter(|i| i.cascades).map(|i| i.submenu.clone()) else { break };
            let level = self.resized(level, sub);
            placed.push(level);
        }
        self.levels = placed;
        self.stale = true;
    }

    /// `level` with `items`, its size measured again where it is (kept on
    /// the desktop), its highlight kept if it still falls on an item.
    fn resized(&self, level: Level, items: Vec<PopupItem>) -> Level {
        let at = popup_layout(&items, self.face);
        let (w, h) = fitted(&at, self.desktop);
        let x = level.rect.x0.min(self.desktop.0 - w).max(0);
        let y = level.rect.y0.min(self.desktop.1 - h).max(0);
        let selected = level.selected.filter(|&i| items.get(i).is_some_and(PopupItem::selectable));
        Level { items, rect: Rect::at(x, y, w, h), selected, from: level.from, at }
    }

    fn open_cascade(&mut self, level: usize, index: usize, select_first: bool) {
        if self.levels.len() > level + 1 && self.levels[level + 1].from == index { return; }
        self.close_below(level);
        let parent = &self.levels[level];
        let items = parent.items[index].submenu.clone();
        if !parent.items[index].cascades || level >= POPUP_MAX_CASCADES { return; }
        let at = popup_layout(&items, self.face);
        let (w, h) = fitted(&at, self.desktop);
        // Beside the item's column: the menu's edge when it is the last.
        let item = parent.at.items[index];
        let edge = |x: i32, end: i32, out: i32| if x == end { out } else { x };
        let mut x = parent.rect.x0 + edge(item.x1, parent.at.w - POPUP_EDGE, parent.at.w).min(parent.rect.width());
        if x + w > self.desktop.0 { x = parent.rect.x0 + edge(item.x0, POPUP_EDGE, 0) - w; }
        let x = x.min(self.desktop.0 - w).max(0);
        let y = (parent.rect.y0 + parent.item_top(index) - POPUP_EDGE).min(self.desktop.1 - h).max(0);
        let selected = if select_first { items.iter().position(PopupItem::cursor_stops) } else { None };
        self.levels.push(Level { items, rect: Rect::at(x, y, w, h), selected, from: index, at });
        self.stale = true;
    }

    /// Choose item `index` of `level`: a conditional cascade's default, a
    /// cascade opened (its first item highlighted when `keyboard`), or the
    /// item itself.
    fn activate(&mut self, level: usize, index: usize, keyboard: bool) -> PopupAction {
        let item = &self.levels[level].items[index];
        if !item.selectable() { return PopupAction::Stay; }
        if let Some(id) = item.default { return PopupAction::Choose(id); }
        if !item.cascades { return PopupAction::Choose(item.id); }
        self.open_cascade(level, index, keyboard);
        PopupAction::Stay
    }

    /// The item of level `d` in the next column (or the one before), as far
    /// down as the highlighted one, where Right opens no cascade.
    fn beside(&self, d: usize, back: bool) -> Option<usize> {
        let l = &self.levels[d];
        let from = l.selected?;
        if !back && l.items[from].cascades && l.items[from].selectable() { return None; }
        next_column(l.items.len(), |i| l.items[i].begins, from, back, |i| l.items[i].cursor_stops())
    }

    /// Work the menu with key `key`: it acts on the innermost open menu.
    /// Right opens the highlighted item's cascade, Left and Esc close the
    /// innermost cascade (Esc closes the pop-up menu when none is open);
    /// where there is none, Right and Left go on to the next menu.
    pub fn key(&mut self, key: PopupKey) -> PopupAction {
        let d = self.levels.len() - 1;
        match key {
            PopupKey::Esc if d == 0 => PopupAction::Close,
            PopupKey::Left | PopupKey::Right if let Some(i) = self.beside(d, key == PopupKey::Left) => {
                self.select(d, Some(i));
                PopupAction::Stay
            }
            PopupKey::Left if d == 0 => PopupAction::Next { previous: true },
            PopupKey::Esc | PopupKey::Left => {
                self.close_below(d.saturating_sub(1));
                PopupAction::Stay
            }
            PopupKey::Right => {
                if let Some(i) = self.levels[d].selected
                    && self.levels[d].items[i].selectable() && self.levels[d].items[i].cascades {
                    self.open_cascade(d, i, true);
                    return PopupAction::Stay;
                }
                PopupAction::Next { previous: false }
            }
            PopupKey::Enter => match self.levels[d].selected {
                Some(i) => self.activate(d, i, true),
                None => PopupAction::Stay,
            },
            PopupKey::Down | PopupKey::Up => {
                let next = self.levels[d].step(if key == PopupKey::Down { 1 } else { -1 });
                self.select(d, next.or(self.levels[d].selected));
                PopupAction::Stay
            }
            PopupKey::Home | PopupKey::End => {
                let items = &self.levels[d].items;
                let found = if key == PopupKey::Home {
                    items.iter().position(PopupItem::cursor_stops)
                } else {
                    items.iter().rposition(PopupItem::cursor_stops)
                };
                self.select(d, found.or(self.levels[d].selected));
                PopupAction::Stay
            }
            PopupKey::Char(c) => {
                let c = c.to_lowercase().next().unwrap_or(c);
                match self.levels[d].items.iter().position(|i| !i.separator && i.mnemonic() == Some(c)) {
                    Some(i) if self.levels[d].items[i].selectable() => {
                        self.select(d, Some(i));
                        self.activate(d, i, true)
                    }
                    _ => PopupAction::Stay,
                }
            }
        }
    }

    /// The pointer moved to screen `(x, y)`: highlight the item under it,
    /// opening its cascade at once (`SV_MENUROLLDOWNDELAY`'s default, 0)
    /// and closing the cascades of other rows. Returns whether the look
    /// changed.
    pub fn hover(&mut self, x: i32, y: i32) -> bool {
        let was_stale = std::mem::take(&mut self.stale);
        match self.hit(x, y) {
            Some((n, Some(i))) if self.levels[n].items[i].selectable() => {
                self.select(n, Some(i));
                if !self.levels[n].items[i].cascades {
                    self.close_below(n);
                } else {
                    self.open_cascade(n, i, false);
                }
            }
            Some((n, _)) => {
                self.select(n, None);
                self.close_below(n);
            }
            None if self.pressed => self.select(self.levels.len() - 1, None),
            None => {}
        }
        let changed = self.stale;
        self.stale |= was_stale;
        changed
    }

    /// Button 1 went down at screen `(x, y)`: on the menu it highlights the
    /// item there; elsewhere the menu closes (`Close`).
    pub fn press(&mut self, x: i32, y: i32) -> PopupAction {
        if !self.contains(x, y) { return PopupAction::Close; }
        self.pressed = true;
        self.hover(x, y);
        PopupAction::Stay
    }

    /// Button 1 came up at screen `(x, y)`: an item that can be chosen
    /// under the pointer is chosen (a conditional cascade's default), a
    /// cascade's row keeps its cascade open, anything else keeps the menu
    /// open.
    pub fn release(&mut self, x: i32, y: i32) -> PopupAction {
        self.pressed = false;
        match self.item_at(x, y) {
            Some((n, i)) => self.activate(n, i, false),
            None => PopupAction::Stay,
        }
    }

    /// Button 1 is up again and chooses nothing.
    pub fn let_go(&mut self) -> PopupAction {
        self.pressed = false;
        PopupAction::Stay
    }

    /// Whether button 1 went down on the menu and is still held.
    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// The menu opened with its button already down (`PU_MOUSEBUTTON1DOWN`):
    /// its release chooses the item under the pointer.
    pub fn set_pressed(&mut self) {
        self.pressed = true;
    }

    /// The ids of the items whose cascades are open, outermost first.
    pub fn open_cascade_ids(&self) -> Vec<u32> {
        self.levels.windows(2).map(|w| w[0].items[w[1].from].id).collect()
    }

    /// The menu's and its cascades' pixels (`rect`-sized, rows from the
    /// top; only the [`parts`](Self::parts) are meant to show), redrawn if
    /// their look changed since the last call.
    pub fn pixels(&mut self) -> &[u32] {
        self.pictures(1.0).0
    }

    /// [`Self::pixels`], and at a scale other than 1 the same drawn at
    /// `dp` in host pixels (`round(w·dp)` × `round(h·dp)`, HiDPI step 4).
    pub fn pictures(&mut self, dp: f64) -> (&[u32], Option<&[u32]>) {
        if std::mem::take(&mut self.stale) || self.pixels.is_empty() {
            self.pixels = self.render(1.0);
            self.hires = None;
        }
        if dp != 1.0 && self.hires.as_ref().is_none_or(|(d, _)| *d != dp) {
            self.hires = Some((dp, self.render(dp)));
        }
        (&self.pixels, self.hires.as_ref().filter(|_| dp != 1.0).map(|(_, px)| &px[..]))
    }

    fn render(&self, dp: f64) -> Vec<u32> {
        let bounds = self.rect();
        let probe = Canvas::new(&mut [], 1, dp);
        let (bw, bh) = (probe.g(bounds.width()).max(0) as usize, probe.g(bounds.height()).max(0) as usize);
        let mut px = vec![MENU_EDGE_COLOR; bw * bh];
        let cv = &mut Canvas::new(&mut px, bw, dp);
        for level in &self.levels {
            render_level(cv, level, (level.rect.x0 - bounds.x0, level.rect.y0 - bounds.y0), &self.colors, self.face);
        }
        px
    }
}

/// Draw `level` into `px` (`bw` × `bh`) with its top-left corner at `at`.
fn render_level(cv: &mut Canvas, level: &Level, at: (i32, i32), colors: &MenuColors, spec: FontSpec) {
    let (ox, oy) = at;
    let (w, h) = (level.rect.width(), level.rect.height());
    let fill = |cv: &mut Canvas, r: Rect, c: u32| {
        let r = r.offset(ox, oy);
        cv.fill_rect(r.x0, r.y0, r.x1, r.y1, c)
    };
    fill(cv, Rect::new(0, 0, w, h), MENU_EDGE_COLOR);
    fill(cv, Rect::new(POPUP_EDGE, POPUP_EDGE, w - POPUP_EDGE, h - POPUP_EDGE), colors.bg);
    for r in &level.at.rules { fill(cv, r.intersect(&Rect::new(0, 0, w, h)), MENU_EDGE_COLOR); }
    // Nothing is drawn below the level's bottom edge: a menu clipped to the
    // desktop (`menu_size`) may list far more items than show.
    for (i, (item, &at)) in level.items.iter().zip(&level.at.items).enumerate() {
        if at.y0 >= h || at.x0 >= w { continue; }
        // (The last column ends with the menu, which may be cut.)
        let at = Rect::new(at.x0, at.y0, at.x1.min(w - POPUP_EDGE), at.y1);
        let middle = oy + (at.y0 + at.y1) / 2;
        if item.separator {
            let y = at.y0 + POPUP_SEPARATOR_H / 2;
            fill(cv, Rect::new(at.x0 + 2, y, at.x1 - 2, y + 1), MENU_EDGE_COLOR);
            continue;
        }
        let hilite = level.selected == Some(i);
        if hilite {
            // One pel of the menu's colour between the edge and the
            // selection's frame, as in OS/2 Warp 3.
            for (r, c) in selection_parts(Rect::new(at.x0 + 1, at.y0, at.x1 - 1, at.y1), colors) {
                fill(cv, r, c);
            }
        }
        let color = if !item.enabled { colors.disabled }
            else if hilite { colors.hilite_text } else { colors.text };
        let mut checked = item.checked;
        let text_left = ox + at.x0 + POPUP_CHECK_W;
        match &item.picture {
            Some(ItemPicture::Owner(Some(p), _)) => {
                draw_picture(cv, p, at.offset(ox, oy), Look { inverted: hilite && p.shows & MIA_HILITED != 0, faded: None });
                checked &= p.shows & MIA_CHECKED != 0;
            }
            Some(ItemPicture::Bitmap(p)) => {
                let y = oy + at.y0 + (at.height() - p.h as i32) / 2;
                draw_picture(cv, p, Rect::new(text_left, y, ox + at.x1, oy + at.y1),
                             Look { inverted: false, faded: (!item.enabled).then_some(colors.bg) });
            }
            _ => {
                let text_top = oy + at.y0 + (at.height() - font::metrics(spec).line_height) / 2;
                cv.text(text_left, text_top, &menu_label(&item.text), color, spec);
                let right = at.x1 - POPUP_RIGHT_PAD - if item.cascades { SUBMENU_ARROW_X } else { 0 };
                if !item.accel.is_empty() {
                    let ax = right - font::text_width(&item.accel, spec);
                    cv.text(ox + ax, text_top, &item.accel, color, spec);
                }
            }
        }
        if checked { draw_check(cv, ox + at.x0 + 4, middle, color); }
        if item.cascades { draw_submenu_arrow(cv, ox + at.x1 - SUBMENU_ARROW_X, middle, color); }
    }
}

/// How an item's picture is drawn.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Look {
    /// Lit, as a menu shows an item its owner drew: "inverting the bits in
    /// the item rectangle".
    pub inverted: bool,
    /// Of an item that cannot be chosen: every second pel in this colour.
    pub faded: Option<u32>,
}

/// Draw `p` at the top left of `within`, as much as fits.
pub(super) fn draw_picture(cv: &mut Canvas, p: &MenuPicture, within: Rect, look: Look) {
    const RGB: u32 = 0x00FF_FFFF;
    for (y, row) in p.pels.chunks_exact(p.w.max(1) as usize).enumerate().take(within.height() as usize) {
        for (x, &pel) in row.iter().enumerate().take(within.width() as usize) {
            let pel = match look.faded {
                Some(bg) if (x + y) % 2 == 1 => bg,
                _ if look.inverted => pel ^ RGB,
                _ => pel,
            };
            cv.pel(within.x0 + x as i32, within.y0 + y as i32, pel);
        }
    }
}

/// Room at the right of a menu row for a submenu's arrow, and the arrow's
/// half height.
pub(super) const SUBMENU_ARROW_X: i32 = 10;
const SUBMENU_ARROW_HALF: i32 = 3;

/// A small triangle pointing right, its tip's row at `mid_y`, its base at
/// `x`: the row's item opens a cascade.
pub(super) fn draw_submenu_arrow(cv: &mut Canvas, x: i32, mid_y: i32, color: u32) {
    // Anti-aliased (ADR-0140 addendum), over the stepped triangle's pels.
    let (x, y, h) = (x as f32, mid_y as f32 + 0.5, SUBMENU_ARROW_HALF as f32 + 0.5);
    cv.smooth(&super::surface::SmoothShape::Polygon(vec![(x, y - h), (x, y + h), (x + h, y)]), color);
}

/// The side of [`menu_mark`]'s pictures, in pels.
pub const MENU_MARK_SIDE: i32 = 10;

/// A menu's check mark, or the arrow of a row that opens a cascade
/// (`cascade`), as a picture of two colours at `dp` host pixels a pel: the
/// mark white on black.
pub fn menu_mark(cascade: bool, dp: f32) -> super::surface::HostImage {
    const WHITE: u32 = 0x00FF_FFFF;
    let (w, h) = super::scale::to_host(MENU_MARK_SIDE as u32, MENU_MARK_SIDE as u32, dp);
    let mut argb = vec![0; w as usize * h as usize];
    let mut cv = Canvas::new(&mut argb, w as usize, f64::from(dp));
    let mid = MENU_MARK_SIDE / 2;
    if cascade { draw_submenu_arrow(&mut cv, SUBMENU_ARROW_HALF, mid, WHITE); } else { draw_check(&mut cv, 0, mid, WHITE); }
    // Two colours: a pel half covered or more is the mark's.
    argb.iter_mut().for_each(|p| *p = 0xFF00_0000 | if *p & 0xFF >= 0x80 { WHITE } else { 0 });
    super::surface::HostImage { w, h, argb }
}

/// A check mark 8 pels wide whose middle left is at `(x, y)`.
pub(super) fn draw_check(cv: &mut Canvas, x: i32, y: i32, color: u32) {
    // An anti-aliased tick two pels thick (ADR-0140 addendum), along the
    // dots it was drawn with: down from the left, up to the right.
    use super::surface::SmoothShape::Stroke;
    let (fx, fy) = (x as f32 + 1.0, y as f32);
    for (a, b) in [((0.0, 0.0), (2.0, 2.0)), ((2.0, 2.0), (7.0, -3.0))] {
        cv.smooth(&Stroke { x1: fx + a.0, y1: fy + a.1, x2: fx + b.0, y2: fy + b.1, width: 2.0 }, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round five P6: an owner's changes in an open cascade's WM_INITMENU
    /// show at once: the cascade takes its row's new items, and closes when
    /// its row has no cascade any more.
    #[test]
    fn replaced_items_reach_the_open_cascades() {
        let sub = |n: u32| (0..n).map(|k| PopupItem::new(10 + k, &format!("Sub {k}"), "", true)).collect::<Vec<_>>();
        let items = |n: u32| vec![PopupItem::new(1, "Plain", "", true), PopupItem::new(2, "More", "", true).with_submenu(sub(n), None)];
        let mut m = PopupMenu::new(items(2), 10, 10, (800, 600), false);
        m.open_cascade(0, 1, false);
        assert_eq!(m.cascades(), 1);
        let before = m.parts()[1];
        m.replace_items(items(4));
        assert_eq!(m.cascades(), 1, "still open");
        assert_eq!(m.levels[1].items.len(), 4, "with its new items");
        assert!(m.parts()[1].height() > before.height(), "and taller");
        m.replace_items(vec![PopupItem::new(1, "Plain", "", true), PopupItem::new(2, "More", "", true)]);
        assert_eq!(m.cascades(), 0, "its row has no cascade now");
    }

    /// A menu in a face: sized to its items in it (a wider face, a wider
    /// menu); a face taller than a row grows the rows (round seven P5),
    /// and the rows' hit tests and middles follow; the system font keeps
    /// the default row.
    #[test]
    fn a_menu_in_a_face_is_sized_in_it() {
        assert_eq!(popup_row_h(FontSpec::system()), POPUP_ITEM_H, "the system font keeps the row");
        let mono = FontSpec::from_facename("Courier", false, false, 40);
        let sys = PopupMenu::new(items(), 10, 10, (800, 600), false);
        let m = PopupMenu::with_face(items(), 10, 10, (800, 600), false, mono);
        assert_eq!(m.face.px, 40, "the face kept");
        let row = popup_row_h(mono);
        assert!(row >= 40, "rows as high as its lines: {row}");
        assert_ne!(m.rect().width(), sys.rect().width());
        assert!(m.rect().height() > sys.rect().height(), "a taller menu");
        // The second row's middle, and a point in it.
        let mid = m.item_middle(2).expect("item 2");
        assert_eq!(mid, 1 + row + row / 2);
        let r = m.rect();
        assert_eq!(m.item_at(r.x0 + 5, r.y0 + mid), Some((0, 1)));
        let huge = PopupMenu::with_face(items(), 10, 10, (800, 600), false, FontSpec { px: 500, ..mono });
        assert_eq!(huge.face.px, MAX_POPUP_FACE_PX, "bounded");
    }

    fn items() -> Vec<PopupItem> {
        vec![
            PopupItem::new(1, "~Restore", "Alt+F5", false),
            PopupItem::new(2, "~Move", "Alt+F7", true),
            PopupItem::separator(),
            PopupItem::new(3, "~Close", "Alt+F4", true),
            PopupItem::new(4, "M~ark", "", true).checked(true),
        ]
    }

    fn menu() -> PopupMenu {
        PopupMenu::new(items(), 100, 50, (1024, 768), true)
    }

    /// Columns: a point of the second column finds its item there, Right
    /// and Left go between them, and a cascade of an inner column opens
    /// beside that column.
    #[test]
    fn a_menu_has_columns() {
        let sub = vec![PopupItem::new(9, "Inside", "", true)];
        let second = PopupItem { begins: Begins::LinedColumn, ..PopupItem::new(3, "Three", "", true) };
        let third = PopupItem { begins: Begins::Column, ..PopupItem::new(5, "Five", "", true) };
        let items = vec![PopupItem::new(1, "One", "", true), PopupItem::new(2, "Two", "", true).with_submenu(sub, None),
                         second, PopupItem::new(4, "Four", "", true), third];
        let mut m = PopupMenu::new(items, 100, 50, (1024, 768), true);
        let cells = m.levels[0].at.items.clone();
        for (i, c) in cells.iter().enumerate() {
            assert_eq!(m.item_at(100 + c.x0 + 1, 50 + c.y0 + 1), Some((0, i)), "{c:?}");
        }
        assert!(cells[2].x0 >= cells[1].x1 && cells[2].y0 == cells[0].y0 && cells[4].x0 == cells[3].x1);
        let w = m.rect().width() as usize;
        let rule = m.levels[0].at.rules[0];
        let px = m.pixels();
        assert_ne!(px[(cells[3].y1 - 2) as usize * w + rule.x0 as usize], px[(cells[3].y1 - 2) as usize * w + rule.x0 as usize - 1], "the line");
        m.key(PopupKey::Right);
        assert_eq!(m.selected_id(), Some(3));
        m.key(PopupKey::Right);
        assert_eq!(m.selected_id(), Some(5));
        assert_eq!(m.key(PopupKey::Right), PopupAction::Next { previous: false });
        m.key(PopupKey::Left);
        m.key(PopupKey::Left);
        m.key(PopupKey::Down);
        m.key(PopupKey::Right);
        assert_eq!((m.cascades(), m.parts()[1].x0), (1, cells[1].x1), "beside its own column");
    }

    /// A bitmap and what an owner drew are in the picture as they are; lit,
    /// what the owner drew is inverted where it leaves that to the menu.
    #[test]
    fn items_show_their_pictures() {
        const DRAWN: u32 = 0x0012_3456;
        let (w, h) = (20, POPUP_ITEM_H as u32 + 8);
        let of = |shows| {
            let p = MenuPicture { shows, ..MenuPicture::new(w, h, vec![DRAWN; (w * h) as usize]) };
            let own = PopupItem { picture: Some(ItemPicture::Owner(Some(p), (w as i32, h as i32))), ..PopupItem::new(1, "", "", true) };
            let bitmap = PopupItem { picture: Some(ItemPicture::Bitmap(MenuPicture::new(4, 4, vec![0x00AB_CDEF; 16]))), ..PopupItem::new(2, "", "", true) };
            PopupMenu::new(vec![own, bitmap], 0, 0, (800, 600), false)
        };
        let pel = |m: &mut PopupMenu, i: usize, (dx, dy): (i32, i32)| {
            let (c, w) = (m.levels[0].at.items[i], m.rect().width());
            m.pixels()[((c.y0 + dy) * w + c.x0 + dx) as usize]
        };
        let mut m = of(MIA_HILITED);
        assert_eq!(m.levels[0].at.items[0].height(), h as i32);
        let last = (w as i32 - 1, h as i32 - 1);
        assert_eq!((pel(&mut m, 0, (0, 0)), pel(&mut m, 0, last)), (DRAWN, DRAWN), "to its last row");
        let c = m.levels[0].at.items[1];
        assert!((0..c.height()).any(|y| pel(&mut m, 1, (POPUP_CHECK_W, y)) == 0x00AB_CDEF));
        m.highlight(1);
        assert_eq!(pel(&mut m, 0, (0, 0)), DRAWN ^ 0x00FF_FFFF, "the menu lights it");
        let mut m = of(0);
        m.highlight(1);
        assert_eq!(pel(&mut m, 0, (0, 0)), DRAWN, "its owner does");
    }

    #[test]
    fn the_menu_is_as_large_as_its_items_and_stays_on_the_desktop() {
        let m = menu();
        let r = m.rect();
        assert_eq!((r.x0, r.y0), (100, 50));
        assert_eq!(r.height(), 2 + 4 * POPUP_ITEM_H + POPUP_SEPARATOR_H + MENU_BOTTOM_PAD);
        assert!(r.width() > POPUP_CHECK_W + POPUP_ACCEL_GAP);
        // Opened near the bottom-right corner: moved onto the desktop.
        let m = PopupMenu::new(items(), 1020, 760, (1024, 768), false);
        assert_eq!((m.rect().x1, m.rect().y1), (1024, 768));
        assert_eq!(m.selected(), None, "opened with the mouse: nothing highlighted");
    }

    #[test]
    fn a_huge_menu_and_its_cascade_are_clipped_to_the_desktop() {
        // Code review 2026-12-04: `menu_size` had no limit, so a menu of
        // many or very long items (a guest's `WinPopupMenu`) sized a pixmap
        // of many gigabytes; each level is now clipped to the desktop.
        const N: usize = 50_000;
        let long = "W".repeat(20_000);
        let sub: Vec<PopupItem> = (0..N).map(|i| PopupItem::new(i as u32 + 10, "~Sub", "", true)).collect();
        let mut many: Vec<PopupItem> = (0..N).map(|i| PopupItem::new(i as u32 + 1, "~Item", "", true)).collect();
        many[0] = PopupItem::new(1, &long, "", true).with_submenu(sub, None);
        let desktop = (1024, 768);
        let mut m = PopupMenu::new(many, 0, 0, desktop, true);
        assert_eq!((m.rect().width(), m.rect().height()), desktop);
        assert_eq!(m.pixels().len(), 1024 * 768);
        assert_eq!(m.key(PopupKey::Right), PopupAction::Stay);
        assert_eq!(m.cascades(), 1);
        for r in m.parts() {
            assert!(r.width() <= desktop.0 && r.height() <= desktop.1, "{r:?}");
        }
        assert!(m.pixels().len() <= (2 * 1024 * 768) as usize);
        // A desktop larger than any surface still bounds the menu.
        let m = PopupMenu::new((0..N).map(|i| PopupItem::new(i as u32, "x", "", true)).collect(),
                               0, 0, (i32::MAX, i32::MAX), false);
        assert_eq!(m.rect().height(), MAX_SURFACE_DIM as i32);
    }

    #[test]
    fn arrows_skip_separators_and_disabled_items_and_wrap() {
        let mut m = menu();
        assert_eq!(m.selected(), Some(1), "the first item that can be chosen");
        assert_eq!(m.key(PopupKey::Down), PopupAction::Stay);
        assert_eq!(m.selected(), Some(3), "past the separator");
        m.key(PopupKey::Down);
        assert_eq!(m.selected(), Some(4));
        m.key(PopupKey::Down);
        assert_eq!(m.selected(), Some(1), "wrapped, past the disabled Restore");
        m.key(PopupKey::Up);
        assert_eq!(m.selected(), Some(4));
        m.key(PopupKey::Home);
        assert_eq!(m.selected(), Some(1));
        m.key(PopupKey::End);
        assert_eq!(m.selected(), Some(4));
        assert_eq!(m.key(PopupKey::Enter), PopupAction::Choose(4));
        assert_eq!(m.key(PopupKey::Esc), PopupAction::Close);
    }

    #[test]
    fn mnemonics_choose_enabled_items() {
        let mut m = menu();
        assert_eq!(m.key(PopupKey::Char('a')), PopupAction::Choose(4));
        assert_eq!(m.key(PopupKey::Char('C')), PopupAction::Choose(3), "case does not matter");
        assert_eq!(m.key(PopupKey::Char('r')), PopupAction::Stay, "Restore is disabled");
        assert_eq!(m.key(PopupKey::Char('z')), PopupAction::Stay);
    }

    #[test]
    fn clicks_choose_on_release_over_an_enabled_item() {
        let mut m = menu();
        let r = m.rect();
        let row = |i: i32| r.y0 + 1 + i * POPUP_ITEM_H + POPUP_ITEM_H / 2;
        assert_eq!(m.item_at(r.x0 + 5, row(0)), Some((0, 0)));
        assert_eq!(m.item_at(r.x0 + 5, r.y0 + 1 + 2 * POPUP_ITEM_H + 2), Some((0, 2)), "the separator");
        assert_eq!(m.item_at(r.x0 - 1, row(0)), None);
        assert_eq!(m.press(r.x0 + 5, row(1)), PopupAction::Stay);
        assert!(m.is_pressed());
        assert_eq!(m.selected(), Some(1));
        assert_eq!(m.release(r.x0 + 5, row(1)), PopupAction::Choose(2));
        assert!(!m.is_pressed());
        // A disabled item or the separator keeps the menu open.
        assert_eq!(m.release(r.x0 + 5, row(0)), PopupAction::Stay);
        // A press outside closes it.
        assert_eq!(m.press(r.x1 + 3, row(0)), PopupAction::Close);
    }

    #[test]
    fn items_can_be_found_and_highlighted_by_id() {
        let mut m = PopupMenu::new(items(), 0, 0, (1024, 768), false);
        assert_eq!(m.item_middle(2), Some(1 + POPUP_ITEM_H + POPUP_ITEM_H / 2));
        assert_eq!(m.item_middle(3), Some(1 + 2 * POPUP_ITEM_H + POPUP_SEPARATOR_H + POPUP_ITEM_H / 2));
        assert_eq!(m.item_middle(99), None);
        m.highlight(1);
        assert_eq!(m.selected(), None, "Restore is disabled");
        m.highlight(3);
        assert_eq!(m.selected(), Some(3));
        assert_eq!(m.key(PopupKey::Enter), PopupAction::Choose(3));
    }

    #[test]
    fn hovering_highlights_the_item_under_the_pointer() {
        let mut m = PopupMenu::new(items(), 0, 0, (1024, 768), false);
        let r = m.rect();
        assert!(m.hover(r.x0 + 5, r.y0 + 1 + POPUP_ITEM_H + 3));
        assert_eq!(m.selected(), Some(1));
        assert!(!m.hover(r.x0 + 5, r.y0 + 1 + POPUP_ITEM_H + 4), "same item");
        assert!(m.hover(r.x0 + 5, r.y0 + 2), "a disabled item clears the highlight");
        assert_eq!(m.selected(), None);
    }

    /// A menu with a cascade (More: First, Second, and a deeper cascade)
    /// and a conditional cascade (View, default Tree).
    fn cascading() -> PopupMenu {
        let deeper = PopupItem::new(40, "~Deeper", "", true).with_submenu(vec![PopupItem::new(41, "~Last", "", true)], None);
        let items = vec![
            PopupItem::new(10, "~Open", "", true),
            PopupItem::new(13, "~More", "", true).with_submenu(
                vec![PopupItem::new(20, "~First", "", true), PopupItem::new(21, "~Second", "", false), deeper], None),
            PopupItem::new(14, "~View", "", true).with_submenu(
                vec![PopupItem::new(30, "~Icon", "", true), PopupItem::new(31, "~Tree", "", true)], Some(31)),
        ];
        PopupMenu::new(items, 100, 100, (1024, 768), true)
    }

    /// The middle of row `i` of level `n`, on the desktop.
    fn row_point(m: &PopupMenu, n: usize, i: i32) -> (i32, i32) {
        let r = m.parts()[n].offset(m.rect().x0, m.rect().y0);
        (r.x0 + 5, r.y0 + 1 + i * POPUP_ITEM_H + POPUP_ITEM_H / 2)
    }

    #[test]
    fn the_keyboard_opens_and_closes_cascades() {
        let mut m = cascading();
        assert_eq!(m.key(PopupKey::Right), PopupAction::Next { previous: false }, "Open has no cascade");
        assert_eq!(m.cascades(), 0);
        m.key(PopupKey::Down);
        assert_eq!(m.key(PopupKey::Right), PopupAction::Stay);
        assert_eq!(m.cascades(), 1);
        assert_eq!(m.selected(), Some(0), "the cascade's first item");
        let (top, cascade) = (m.parts()[0], m.parts()[1]);
        assert_eq!(cascade.x0, top.x1, "beside the pop-up menu, on its right");
        assert_eq!(cascade.y0, top.y0 + POPUP_ITEM_H, "level with its row");
        m.key(PopupKey::Down);
        assert_eq!(m.selected(), Some(2), "past the disabled Second");
        assert_eq!(m.key(PopupKey::Enter), PopupAction::Stay, "Enter opens Deeper's cascade");
        assert_eq!(m.cascades(), 2);
        assert_eq!(m.key(PopupKey::Esc), PopupAction::Stay, "Esc closes one level");
        assert_eq!(m.cascades(), 1);
        assert_eq!(m.key(PopupKey::Left), PopupAction::Stay);
        assert_eq!(m.cascades(), 0);
        assert_eq!(m.key(PopupKey::Left), PopupAction::Next { previous: true }, "nothing to close");
        assert_eq!(m.key(PopupKey::Char('m')), PopupAction::Stay, "a mnemonic opens the cascade");
        assert_eq!(m.key(PopupKey::Char('f')), PopupAction::Choose(20));
        assert_eq!(m.parts().len(), 2);
    }

    #[test]
    fn a_conditional_cascade_chooses_its_default() {
        let mut m = cascading();
        assert_eq!(m.key(PopupKey::Char('v')), PopupAction::Choose(31), "the mnemonic chooses the default");
        m.key(PopupKey::End);
        assert_eq!(m.key(PopupKey::Enter), PopupAction::Choose(31));
        assert_eq!(m.key(PopupKey::Right), PopupAction::Stay, "Right still opens it");
        assert_eq!(m.cascades(), 1);
        assert_eq!(m.key(PopupKey::Enter), PopupAction::Choose(30), "Icon, chosen in the cascade");
        // The pointer: resting on the row opens it, a click chooses the default.
        let mut m = cascading();
        let (x, y) = row_point(&m, 0, 2);
        assert!(m.hover(x, y));
        assert_eq!(m.cascades(), 1);
        assert_eq!(m.press(x, y), PopupAction::Stay);
        assert_eq!(m.release(x, y), PopupAction::Choose(31));
    }

    #[test]
    fn the_pointer_opens_cascades_and_chooses_in_them() {
        let mut m = PopupMenu::new(cascading().items().to_vec(), 100, 100, (1024, 768), false);
        let (x, y) = row_point(&m, 0, 1);
        assert!(m.hover(x, y), "More lights up and opens");
        assert_eq!(m.cascades(), 1);
        assert!(!m.hover(x, y + 1), "the same row: nothing changes");
        let (cx, cy) = row_point(&m, 1, 2);
        assert!(m.hover(cx, cy), "Deeper opens its own cascade");
        assert_eq!(m.cascades(), 2);
        let (lx, ly) = row_point(&m, 2, 0);
        assert_eq!(m.item_at(lx, ly), Some((2, 0)));
        assert_eq!(m.press(lx, ly), PopupAction::Stay);
        assert_eq!(m.release(lx, ly), PopupAction::Choose(41));
        // Back on the pop-up menu's Open row: the cascades close.
        let (ox, oy) = row_point(&m, 0, 0);
        assert!(m.hover(ox, oy));
        assert_eq!(m.cascades(), 0);
        // A press outside every level closes the menu; inside a cascade it does not.
        m.hover(x, y);
        let (cx, cy) = row_point(&m, 1, 0);
        assert_eq!(m.press(cx, cy), PopupAction::Stay);
        assert_eq!(m.release(cx, cy), PopupAction::Choose(20));
        assert_eq!(m.press(1000, 700), PopupAction::Close);
    }

    #[test]
    fn a_cascade_without_room_on_the_right_opens_on_the_left() {
        let items = cascading().items().to_vec();
        let mut m = PopupMenu::new(items, 1024, 100, (1024, 768), true);
        m.key(PopupKey::Down);
        m.key(PopupKey::Right);
        let (top, cascade) = (m.parts()[0], m.parts()[1]);
        assert_eq!(cascade.x1, top.x0, "on the left of the pop-up menu");
        assert_eq!(m.rect().x1, 1024);
        // The pixels cover both levels; the cascade's row shows its arrow.
        let w = m.rect().width() as usize;
        let px = m.pixels().to_vec();
        assert_eq!(px.len(), w * m.rect().height() as usize);
        let more_row = top.y0 + 1 + POPUP_ITEM_H;
        let arrow = (more_row..more_row + POPUP_ITEM_H).any(|y| {
            (top.x1 - SUBMENU_ARROW_X - 2..top.x1 - 1).any(|x| px[y as usize * w + x as usize] == MENU_HILITE_TEXT)
        });
        assert!(arrow, "the highlighted More row has its white arrow");
    }

    /// The open cascades' items, outermost first (their owner hears
    /// `WM_INITMENU` for each); a menu opened with its button down chooses
    /// on the release.
    #[test]
    fn open_cascades_are_named_and_a_held_button_chooses() {
        let mut m = cascading();
        assert!(m.open_cascade_ids().is_empty());
        m.key(PopupKey::Down);
        m.key(PopupKey::Right);
        m.key(PopupKey::End);
        m.key(PopupKey::Right);
        assert_eq!(m.open_cascade_ids(), vec![13, 40], "More, then Deeper");
        let mut m = PopupMenu::new(cascading().items().to_vec(), 100, 100, (1024, 768), false);
        m.set_pressed();
        let (x, y) = row_point(&m, 0, 0);
        assert_eq!(m.release(x, y), PopupAction::Choose(10), "Open, on the release alone");
    }

    #[test]
    fn the_menu_follows_the_system_menu_colours() {
        use crate::loader::constants::{SYSCLR_MENU, SYSCLR_MENUHILITEBGND};
        use crate::loader::pm_syscolor::SysColorTable;
        let table = SysColorTable::default();
        assert_eq!(MenuColors::of(&table), MenuColors::default(), "defaults match the drawing");
        let mut m = menu();
        let w = m.rect().width() as usize;
        let at = |px: &[u32], x: i32, y: i32| px[y as usize * w + x as usize];
        let row_y = |i: usize| m.levels[0].item_top(i);
        let (y0, y1) = (row_y(0) + 1, row_y(1) + 1);
        assert_eq!(at(m.pixels(), w as i32 - 5, y0), MENU_BG_COLOR);
        table.set(SYSCLR_MENU, 0x0011_2233);
        table.set(SYSCLR_MENUHILITEBGND, 0x0044_0000);
        m.set_colors(MenuColors::of(&table));
        let px = m.pixels().to_vec();
        assert_eq!(at(&px, w as i32 - 5, y0), 0x0011_2233, "the background in SYSCLR_MENU");
        assert_eq!(at(&px, w as i32 - 5, y1), 0x0044_0000, "the highlight in SYSCLR_MENUHILITEBGND");
    }

    #[test]
    fn the_menu_draws_highlight_greyed_text_and_check_marks() {
        let mut m = menu();
        let r = m.rect();
        let w = r.width() as usize;
        let px = m.pixels().to_vec();
        assert_eq!(px.len(), w * r.height() as usize);
        let at = |x: i32, y: i32| px[y as usize * w + x as usize];
        assert_eq!(at(0, 0), MENU_EDGE_COLOR);
        let row_y = |i: i32| 1 + i * POPUP_ITEM_H;
        assert_eq!(at(w as i32 - 5, row_y(1) + 1), MENU_HILITE_COLOR, "Move is highlighted");
        assert_eq!(at(w as i32 - 5, row_y(0) + 1), MENU_BG_COLOR);
        let row = |i: i32| (row_y(i)..row_y(i) + POPUP_ITEM_H)
            .flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect::<Vec<_>>();
        assert!(row(0).contains(&MENU_DISABLED_TEXT), "Restore is greyed");
        // The selection is sunken, as in OS/2 Warp 3: shadowed at the top
        // and left, lit at the bottom and right, around the menu's own
        // background and text.
        let (top, bottom) = (row_y(1), row_y(1) + POPUP_ITEM_H - 1);
        assert_eq!(at(POPUP_EDGE + 4, top), MENU_SUNKEN_DARK, "the top edge is shadowed");
        assert_eq!(at(POPUP_EDGE + 1, top + 4), MENU_SUNKEN_DARK, "the left edge is shadowed, a pel in");
        assert_eq!(at(POPUP_EDGE, top + 4), MENU_BG_COLOR, "the menu's colour between edge and frame");
        assert_eq!(at(POPUP_EDGE + 4, bottom), MENU_SUNKEN_LIGHT, "the bottom edge is lit");
        assert_eq!(at(w as i32 - POPUP_EDGE - 2, top + 4), MENU_SUNKEN_LIGHT, "the right edge is lit");
        assert_eq!(at(w as i32 - POPUP_EDGE - 1, top + 4), MENU_BG_COLOR);
        assert!(row(1).contains(&MENU_HILITE_TEXT), "highlighted text in SYSCLR_MENUHILITE");
        assert!(!row(0).contains(&MENU_SUNKEN_LIGHT), "only the selection is framed");
        // Mark (row 4, after the separator) has a check mark in its margin.
        let mark_top = row_y(3) + POPUP_SEPARATOR_H;
        let check = (mark_top..mark_top + POPUP_ITEM_H)
            .any(|y| (1..POPUP_CHECK_W).any(|x| at(x, y) == MENU_TEXT_COLOR));
        assert!(check, "check mark drawn");
        // The look is redrawn only after a change.
        m.key(PopupKey::Down);
        assert_ne!(m.pixels(), &px[..]);
    }
}
