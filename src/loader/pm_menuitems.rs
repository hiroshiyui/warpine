// SPDX-License-Identifier: GPL-3.0-or-later

//! The menu item messages of a menu window (`#Menu`): `MM_QUERYITEMCOUNT`,
//! `MM_ISITEMVALID`, `MM_QUERYITEMATTR` / `MM_SETITEMATTR` (and so the
//! `WinCheckMenuItem` / `WinEnableMenuItem` / `WinIsMenuItem*` macros),
//! `MM_QUERYITEMTEXT` / `MM_QUERYITEMTEXTLENGTH` / `MM_SETITEMTEXT`,
//! `MM_ITEMPOSITIONFROMID` / `MM_ITEMIDFROMPOSITION`, `MM_QUERYITEM`,
//! `MM_INSERTITEM`, `MM_DELETEITEM` / `MM_REMOVEITEM`, `MM_SETITEM`,
//! `MM_SETITEMHANDLE`, `MM_SELECTITEM` / `MM_QUERYSELITEMID` (the keyboard
//! menu mode's highlight), `MM_QUERYITEMRECT`, and a conditional cascade
//! menu's `MM_SETDEFAULTITEMID` / `MM_QUERYDEFAULTITEMID` (PM Reference,
//! the `MM_*` pages). The messages that take `fIncludeSubmenus` search the
//! pull-downs too when it is TRUE.
//!
//! Warpine's pull-downs are not drawn as windows of their own: an item's
//! submenu is its `children`. `MM_QUERYITEM` gives as `hwndSubMenu` a
//! pull-down's handle (ADR-0155): an invisible `#Menu` child of the menu,
//! made on demand, whose item messages act on the item's children. A menu
//! given as `hwndSubMenu` becomes that handle itself (`adopt_submenu`), or
//! is copied where its identities are not the only ones; `MM_REMOVEITEM`
//! gives it back (`release_submenus`). TODO(unverified): Warpine's choices.
//!
//! **The system menu** (`FID_SYSMENU`). The renderer draws a frame's system
//! menu (`gui/system_menu.rs`); the `FID_SYSMENU` window exists so that a
//! program can change it. It is made when a program first asks for it
//! (`WinWindowFromID(frame, FID_SYSMENU)`), as an invisible `#Menu` holding
//! one `SC_SYSMENU` item whose submenu has the system commands
//! (`MIS_SYSCOMMAND`). What a program disables or checks there shows in
//! the system menu, and a disabled Close turns `SC_CLOSE` away — from the
//! menu, Alt+F4 and the close button alike. TODO(unverified): the
//! reference does not describe the system menu's items; Warpine's are the
//! ones its renderer shows, and the window being made on demand.

use super::constants::*;
use super::menu_layout::{bar_layout, pulldown_layout, MAX_MENU_ROW_H};
use super::pm_types::{MenuItem, MenuPicture, WindowManager};
use super::{ApiResult, Loader, MutexExt};
use super::guest_ptr::GuestPtr;
use super::we_exec::message_pointer;

/// `MENUITEM` (pack 2): iPosition, afStyle, afAttribute, id, hwndSubMenu,
/// hItem.
const MENUITEM_STYLE: u32 = 2;
const MENUITEM_ATTR: u32 = 4;
const MENUITEM_ID: u32 = 6;
const MENUITEM_SUBMENU: u32 = 8;
/// Its size in a 32-bit program; a WE program's `hItem` is pointer-sized
/// (ADR-0214), 4 bytes more (`Loader::menuitem_size`).
const MENUITEM_SIZE: usize = 16;
/// `MIT_END` / `MIT_NONE` / `MIT_ERROR` (-1) as a reply.
const MIT_ERROR_REPLY: u32 = 0xFFFF_FFFF;
/// `MIT_END`: insert at the end.
const MIT_END: i16 = -1;
/// `MIT_NONE`: no item (`MM_SELECTITEM` deselects).
const MIT_NONE: i16 = -1;
/// `MENUITEM.hItem`.
const MENUITEM_HANDLE: usize = 12;
/// `MENUITEM.hItem` of the structure's bytes `raw`: the 4 bytes a 32-bit
/// program has there, the 8 a WE program has (ADR-0214).
fn menuitem_handle(raw: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    let n = raw.len().saturating_sub(MENUITEM_HANDLE).min(8);
    b[..n].copy_from_slice(&raw[MENUITEM_HANDLE..MENUITEM_HANDLE + n]);
    u64::from_le_bytes(b)
}

impl Loader {
    /// `sizeof(MENUITEM)` at the program's width: 16, or 20 in a WE
    /// program, whose `hItem` is pointer-sized (ADR-0214).
    pub(crate) fn menuitem_size(&self) -> usize {
        MENUITEM_SIZE + if self.is_we() { 4 } else { 0 }
    }
}

/// A conditional cascade menu's default item, in its window words (after
/// the menu mode's private keys, `pm_menubar.rs`).
pub const DEFAULT_ITEM_KEY: i32 = super::pm_menubar::PRIVATE_KEY_BASE - 7;

/// `control_state` key of a menu while it is shown as a pop-up: the id it
/// highlights and 1, or 0 for none.
const POPUP_SELECTED_KEY: i32 = super::pm_menubar::PRIVATE_KEY_BASE - 8;

/// A conditional cascade's choice: when `menu_style` has
/// `MS_CONDITIONALCASCADE` and its default item (`default`, from
/// `MM_SETDEFAULTITEMID`) is a selectable item of `row`'s cascade, choosing
/// `row` (a click, Enter, its mnemonic) chooses that item instead of
/// opening the cascade (PM Reference, `MS_CONDITIONALCASCADE`).
pub fn conditional_choice(menu_style: u32, default: Option<u32>, row: &MenuItem) -> Option<super::pm_menubar::MenuItemRef> {
    if menu_style & MS_CONDITIONALCASCADE == 0 { return None; }
    let id = default? as u16;
    row.children.iter().find(|c| c.id == id && c.attr & MIA_DISABLED == 0 && c.style & MIS_SEPARATOR == 0)
        .map(|c| super::pm_menubar::MenuItemRef { id: c.id, style: c.style })
}

/// The items of a menu as drawn: a conditional cascade menu's default
/// item (`MM_SETDEFAULTITEMID`) shows a check mark (PM Reference,
/// `MS_CONDITIONALCASCADE`) without its attributes changing; `None` when
/// nothing is marked.
pub fn with_default_mark(items: &[MenuItem], menu_style: u32, default: Option<u32>) -> Option<Vec<MenuItem>> {
    if menu_style & MS_CONDITIONALCASCADE == 0 { return None; }
    let path = item_path(items, default? as u16, true)?;
    let mut marked = items.to_vec();
    item_at(&mut marked, &path)?.attr |= MIA_CHECKED;
    Some(marked)
}

/// Where item `id` is: the indices from the top level down; only the top
/// level unless `deep`.
pub fn item_path(items: &[MenuItem], id: u16, deep: bool) -> Option<Vec<usize>> {
    for (i, item) in items.iter().enumerate() {
        if item.id == id {
            return Some(vec![i]);
        }
        if deep && let Some(mut p) = item_path(&item.children, id, true) {
            p.insert(0, i);
            return Some(p);
        }
    }
    None
}

/// The item at `path`.
pub fn item_along<'a>(items: &'a [MenuItem], path: &[usize]) -> Option<&'a MenuItem> {
    let (&first, rest) = path.split_first()?;
    rest.iter().try_fold(items.get(first)?, |item, &i| item.children.get(i))
}

/// [`item_along`], to change.
pub fn item_at<'a>(items: &'a mut [MenuItem], path: &[usize]) -> Option<&'a mut MenuItem> {
    let (&first, rest) = path.split_first()?;
    let item = items.get_mut(first)?;
    if rest.is_empty() { Some(item) } else { item_at(&mut item.children, rest) }
}

/// The list holding the item at `path`, and its index there.
fn list_of<'a>(items: &'a mut Vec<MenuItem>, path: &[usize]) -> Option<(&'a mut Vec<MenuItem>, usize)> {
    let (&last, parents) = path.split_last()?;
    let mut list = items;
    for &i in parents {
        list = &mut list.get_mut(i)?.children;
    }
    Some((list, last))
}


/// The most items one menu window holds, its pull-downs counted
/// (code review 2026-12-03: copying a menu into its own pull-down through
/// `hwndSubMenu` doubled it on each call).
pub const MAX_MENU_ITEMS: usize = 4096;

/// How deep `items` nest: 0 for none, 1 for a list without submenus.
pub fn tree_depth(items: &[MenuItem]) -> usize {
    items.iter().map(|i| 1 + tree_depth(&i.children)).max().unwrap_or(0).max(usize::from(!items.is_empty()))
}

/// How many items `items` hold, their submenus' too.
pub fn tree_count(items: &[MenuItem]) -> usize {
    items.iter().map(|i| 1 + tree_count(&i.children)).sum()
}

/// `MM_SETITEMATTR`: the `mask` bits of item `id` become those of `data`.
/// Whether that changed it; `None`: there is no such item.
pub fn set_attr(items: &mut [MenuItem], id: u16, deep: bool, mask: u16, data: u16) -> Option<bool> {
    let path = item_path(items, id, deep)?;
    let item = item_at(items, &path)?;
    let attr = (item.attr & !mask) | (data & mask);
    Some(std::mem::replace(&mut item.attr, attr) != attr)
}

/// What an owner draws of a menu bar's item at `r`: not the room beside it,
/// nor the line below the bar.
fn bar_item_size(r: &crate::gui::damage::Rect) -> (i32, i32) {
    (r.width() - MENU_BAR_ITEM_PAD, r.height() - super::menu_layout::BAR_LINE_H)
}

/// `MM_ISITEMVALID`: the item exists and can be chosen — it is enabled, and
/// so is the bar item whose pull-down holds it.
pub fn is_valid(items: &[MenuItem], id: u16, deep: bool) -> bool {
    let Some(path) = item_path(items, id, deep) else { return false };
    let mut list = items;
    for &i in &path {
        let Some(item) = list.get(i) else { return false };
        if item.attr & MIA_DISABLED != 0 || item.style & (MIS_SEPARATOR | MIS_STATIC) != 0 {
            return false;
        }
        list = &item.children;
    }
    true
}

/// The system menu `FID_SYSMENU` holds: one `SC_SYSMENU` item whose
/// submenu is the system commands of a frame with `frame_flags`.
pub fn system_menu_items(frame_flags: u32) -> Vec<MenuItem> {
    let children = crate::gui::system_menu::frame_system_menu_items(frame_flags, 0).into_iter().map(|p| {
        if p.separator {
            MenuItem { id: 0xFFFF, style: MIS_SEPARATOR, attr: 0, text: String::new(), children: vec![], ..Default::default() }
        } else {
            MenuItem { id: p.id as u16, style: MIS_TEXT | MIS_SYSCOMMAND, attr: 0, text: p.text, children: vec![],
                       ..Default::default() }
        }
    }).collect();
    vec![MenuItem { id: SC_SYSMENU as u16, style: MIS_SUBMENU | MIS_BITMAP, attr: 0, text: String::new(), children,
                    ..Default::default() }]
}

/// Delete the bitmaps `item` and its submenus' items show
/// (`MM_DELETEITEM`), but those of resources, which other items may show.
fn delete_item_bitmaps(wm: &mut WindowManager, item: &MenuItem) {
    if item.style & MIS_BITMAP != 0 && let Ok(hbm) = u32::try_from(item.handle) && hbm != 0
        && !wm.named_pictures.values().any(|&named| named == hbm) { wm.delete_bitmap(hbm); }
    for c in &item.children { delete_item_bitmaps(wm, c); }
}

/// The `MIS_BITMAP` items of `items`, at any depth.
pub(super) fn each_picture(items: &mut [MenuItem], see: &mut impl FnMut(&mut MenuItem)) {
    for i in items {
        if i.style & MIS_BITMAP != 0 { see(i); }
        each_picture(&mut i.children, see);
    }
}

/// Whether an item of `items` has `style`, at any depth.
fn has_style(items: &[MenuItem], style: u16) -> bool {
    items.iter().any(|i| i.style & style != 0 || has_style(&i.children, style))
}

/// How much of `surface` a menu takes.
fn picture_size(surface: &crate::gui::Surface) -> (u32, u32) {
    (surface.width, surface.height.min(MAX_MENU_ROW_H as u32))
}

/// What `surface` shows, rows top down, as much as a menu takes.
fn picture_of(surface: &crate::gui::Surface) -> MenuPicture {
    let (w, h) = picture_size(surface);
    let top = surface.height as i32;
    let pels: Vec<u32> = (top - h as i32..top).rev().filter_map(|y| surface.row_pels(y)).flatten().collect();
    MenuPicture::new(w, h, pels)
}

/// The most pels the pictures of a process's menus hold (64 MB), beside
/// its bitmaps: every item of a menu may show a large one. Past it an item
/// is its text (Warpine's own bound).
const MAX_MENU_PICTURE_PELS: usize = 16 << 20;

/// The pictures menus show, so that one bitmap is taken once for all the
/// items that show it, and all of them stay within
/// [`MAX_MENU_PICTURE_PELS`].
#[derive(Debug, Default)]
pub struct MenuPictures {
    taken: Vec<Taken>,
}

/// A picture that was taken, gone when no item shows it any more.
#[derive(Debug)]
struct Taken {
    from: (u32, u64),
    size: (u32, u32),
    pels: std::sync::Weak<Vec<u32>>,
}

impl MenuPictures {
    /// The picture of `surface`, as it is `from` a bitmap ((0, 0): what an
    /// owner drew); `None` when there is no room for it.
    pub(super) fn take(&mut self, from: (u32, u64), surface: &crate::gui::Surface) -> Option<MenuPicture> {
        if from != (0, 0) && let Some((t, pels)) = self.taken.iter().filter(|t| t.from == from).find_map(|t| Some((t, t.pels.upgrade()?))) {
            return Some(MenuPicture { w: t.size.0, h: t.size.1, pels, shows: u16::MAX, from });
        }
        self.taken.retain(|t| t.pels.strong_count() > 0);
        let pels = |(w, h): (u32, u32)| w as usize * h as usize;
        let held: usize = self.taken.iter().map(|t| pels(t.size)).sum();
        if held + pels(picture_size(surface)) > MAX_MENU_PICTURE_PELS { return None; }
        let p = MenuPicture { from, ..picture_of(surface) };
        self.taken.push(Taken { from, size: (p.w, p.h), pels: std::sync::Arc::downgrade(&p.pels) });
        Some(p)
    }
}

impl WindowManager {
    /// A pop-up menu window (one on the desktop, not a menu bar) takes the
    /// size the GUI draws its items at, as PM's menu formats itself, so
    /// `WinQueryWindowPos` gives it before the menu shows (round five S2;
    /// the size of the menu shown, unverified for OS/2's own measures).
    pub fn size_popup_menu(&mut self, menu: u32) {
        let Some(w) = self.get_window(menu) else { return };
        // WinCreateMenu names every menu FID_MENU: a pop-up is told by its
        // parent, the desktop. Only a menu (round eight P1: a top-level
        // frame given a font was sized as a pop-up).
        if w.class_name != "#Menu" || w.style & MS_ACTIONBAR != 0 || w.parent != HWND_DESKTOP { return; }
        let items = crate::gui::system_menu::menu_popup_items(&w.menu_items, None);
        let face = self.popup_menu_face(menu);
        let (dw, dh) = self.screen_size();
        let (cx, cy) = crate::gui::popup_menu::popup_extent(&items, (dw as i32, dh as i32), face);
        if let Some(w) = self.get_window_mut(menu) { (w.cx, w.cy) = (cx, cy); }
    }

    /// The `MIS_BITMAP` items of menu window `menu` show their bitmaps as
    /// these are now. Whether one shows another picture.
    pub fn take_menu_pictures(&mut self, menu: u32) -> bool {
        let Some(w) = self.get_window_mut(menu) else { return false };
        if !has_style(&w.menu_items, MIS_BITMAP) { return false; }
        let mut changed = false;
        let mut items = std::mem::take(&mut w.menu_items);
        let WindowManager { bitmaps, menu_pictures, .. } = self;
        each_picture(&mut items, &mut |i| {
            let hbm = u32::try_from(i.handle).unwrap_or(0);
            let Some(b) = bitmaps.get(&hbm) else {
                changed |= i.picture.take().is_some();
                return;
            };
            let s = b.surface.lock_or_recover();
            let from = (hbm, s.generation());
            if i.picture.as_ref().is_some_and(|p| p.from == from) { return; }
            i.picture = None;
            i.picture = menu_pictures.take(from, &s);
            changed = true;
        });
        if let Some(w) = self.get_window_mut(menu) { w.menu_items = items; }
        changed
    }

    /// Items of menu `root` changed: its pictures are taken, the owner asked
    /// about the bar items it draws, the pop-up menu sized, and a frame
    /// whose menu bar became higher or lower laid out again.
    pub fn menu_changed(&mut self, root: u32) {
        self.take_menu_pictures(root);
        self.size_popup_menu(root);
        let frame = self.find_frame_for_hwnd(root);
        if self.get_window(frame).is_some_and(|f| f.menu_hwnd == root) {
            self.ask_about_bar(root, false);
            self.fit_menu_bar(frame);
        }
        self.mark_dirty(frame);
    }

    /// The owner measures (once) and draws what it draws of menu bar
    /// `menu`: every such item when `all`, else those it was not asked to
    /// draw yet, or not at the size they have now. What it answered does
    /// not count: an owner that leaves an item to the menu, and looks at it
    /// with a message of its own while it is asked, is not asked for ever.
    pub fn ask_about_bar(&mut self, menu: u32, all: bool) {
        let Some(w) = self.get_window(menu) else { return };
        let own = || w.menu_items.iter().filter(|i| i.style & MIS_OWNERDRAW != 0);
        if own().next().is_none() { return; }
        // At the size its owner is asked to draw: of items with one identity,
        // the first one's, which may be in a pull-down.
        let new: Vec<MenuItem> = own().filter(|i| all || i.drawn_at.is_none() || i.drawn_at != self.owner_item_size(menu, i.id))
            .map(|i| MenuItem { id: i.id, style: i.style, measured: i.measured, ..MenuItem::default() }).collect();
        for kind in super::pm_menubar::list_owner_calls(&new) {
            let call = super::pm_owner::OwnerCall { control: menu, kind };
            if !self.owner_calls.contains(&call) { self.queue_owner_call(call); }
        }
    }

    /// `frame` is laid out again when its menu bar's height is another.
    pub fn fit_menu_bar(&mut self, frame: u32) {
        let Some(f) = self.get_window(frame) else { return };
        let (menu, size) = (f.menu_hwnd, (f.cx, f.cy));
        let Some(had) = self.get_window(menu).map(|m| m.cy) else { return };
        if had != self.frame_menu_h(frame) { self.frame_laid_out(frame, size, Some(super::pm_place::Valid::NONE)); }
    }

    /// Whether item `id` of menu `menu` is highlighted, and its owner knows:
    /// the one the user is at, or the bar item whose pull-down that is in.
    pub(super) fn menu_item_is_lit(&self, menu: u32, id: u16) -> bool {
        use super::pm_owner::OwnerCallKind::DrawMenuItem;
        let root = self.shown_menu(menu);
        let untold = |c: &super::pm_owner::OwnerCall| (c.control == menu || c.control == root)
            && matches!(c.kind, DrawMenuItem { id: of, hilite: Some(_) } if of == id);
        if self.owner_calls.iter().any(untold) { return false; }
        self.menu_selection(root).is_some_and(|sel| self.menu_list(root)
            .and_then(|l| item_path(l, id, true)).is_some_and(|p| sel == p || p.len() == 1 && sel[0] == p[0] && !self.menu_is_popup(root)))
    }

    /// Item `id` of menu `menu` changed: its owner draws it again where it
    /// draws it and it is to be seen.
    fn draw_owned_item(&mut self, menu: u32, id: u16) {
        let root = self.shown_menu(menu);
        if self.owner_draws(menu, id) && self.menu_shows(root, id) {
            let call = super::pm_owner::OwnerCall { control: root, kind: super::pm_owner::OwnerCallKind::DrawMenuItem { id, hilite: None } };
            if !self.owner_calls.contains(&call) { self.queue_owner_call(call); }
        }
    }

    /// The menu that shows what `menu` stands for: a pull-down's handle that
    /// the program shows as a pop-up menu itself, else its menu window.
    fn shown_menu(&self, menu: u32) -> u32 {
        if self.menu_is_popup(menu) { menu } else { self.menu_root(menu) }
    }

    /// Whether item `id` of menu `root` is to be seen: one of a bar, or in
    /// an open menu.
    fn menu_shows(&self, root: u32, id: u16) -> bool {
        use super::pm_menubar::{MENU_MODE_KEY, OPEN_ITEM_KEY};
        let Some(w) = self.get_window(root) else { return false };
        let in_bar = !self.menu_is_popup(root) && w.menu_items.iter().any(|i| i.id == id);
        in_bar || [OPEN_ITEM_KEY, MENU_MODE_KEY, POPUP_SELECTED_KEY].iter().any(|k| w.control_state.contains_key(k))
    }

    /// The items the owner of menu `menu` draws and has not been asked to
    /// measure, in the pop-up menu's own list.
    pub fn not_measured(&self, menu: u32) -> bool {
        self.menu_list(menu).is_some_and(|l| l.iter().any(|i| i.style & MIS_OWNERDRAW != 0 && i.measured.is_none()))
    }

    /// What the owner of pop-up menu `menu` is asked when the cascade of its
    /// item `id` opens: to measure and draw the items it draws.
    pub fn cascade_owner_calls(&self, menu: u32, id: u16) -> Vec<super::pm_owner::OwnerCallKind> {
        self.menu_list(menu).and_then(|l| item_along(l, &item_path(l, id, true)?))
            .map(super::pm_menubar::pulldown_owner_calls).unwrap_or_default()
    }

    /// Whether the owner of menu `menu` draws its item `id`.
    pub fn owner_draws(&self, menu: u32, id: u16) -> bool {
        self.menu_list(menu).and_then(|l| item_along(l, &item_path(l, id, true)?)).is_some_and(|i| i.style & MIS_OWNERDRAW != 0)
    }

    /// The size item `id` of menu window `menu` is drawn at by its owner,
    /// less the edges of its menu: of the bar, a pull-down or cascade, or a
    /// pop-up menu. `None` for no such item.
    pub fn owner_item_size(&self, menu: u32, id: u16) -> Option<(i32, i32)> {
        let list = self.menu_list(menu)?;
        let path = item_path(list, id, true)?;
        let (&last, above) = path.split_last()?;
        if self.menu_is_popup(menu) || self.pending_popups.contains_key(&menu) {
            let items = match item_along(list, above) { Some(p) => &p.children, None => list };
            let items = crate::gui::system_menu::menu_popup_items(items, None);
            let r = crate::gui::popup_menu::popup_layout(&items, self.popup_menu_face(menu)).items[last];
            return Some((r.width(), r.height()));
        }
        let face = self.menu_face(menu);
        let Some(parent) = item_along(list, above) else {
            let r = bar_layout(list, face).items[last];
            return Some(bar_item_size(&r));
        };
        let r = pulldown_layout(parent, face).items[last];
        Some((r.width() - 2, r.height()))
    }

    /// Item `id` of menu `menu` was chosen: where it is one of a group's
    /// single choices (`MIS_SINGLE`), it is checked and the others of its
    /// group are not. A group begins at an item with `MIS_GROUP` and ends
    /// before the next one or a separator.
    pub fn single_choice(&mut self, menu: u32, id: u16) {
        let Some(items) = self.menu_list_mut(menu) else { return };
        let Some(path) = item_path(items, id, true) else { return };
        let Some((list, at)) = list_of(items, &path) else { return };
        if list[at].style & MIS_SINGLE == 0 { return; }
        let ends = |i: &MenuItem| i.style & MIS_SEPARATOR != 0;
        let first = (0..=at).rev().find(|&i| list[i].style & MIS_GROUP != 0 || i > 0 && ends(&list[i - 1])).unwrap_or(0);
        let mut changed = Vec::new();
        for (i, item) in list.iter_mut().enumerate().skip(first).take_while(|(i, m)| *i <= at || m.style & MIS_GROUP == 0 && !ends(m)) {
            if item.style & MIS_SINGLE == 0 { continue; }
            let had = item.attr;
            item.attr = if i == at { item.attr | MIA_CHECKED } else { item.attr & !MIA_CHECKED };
            if item.attr != had { changed.push(item.id); }
        }
        for id in changed { self.draw_owned_item(menu, id); }
        self.menu_changed(self.menu_root(menu));
    }

    /// The menu window `menu` belongs to: itself, or for a pull-down's
    /// handle (ADR-0155) the menu window whose item it stands for.
    pub fn menu_root(&self, menu: u32) -> u32 {
        self.get_window(menu).and_then(|w| w.pulldown_of).map_or(menu, |(root, _)| root)
    }

    /// The items menu window `menu` holds: its own, or a pull-down handle's
    /// item's children; `None` when its item is gone.
    pub fn menu_list(&self, menu: u32) -> Option<&Vec<MenuItem>> {
        let w = self.get_window(menu)?;
        let Some((root, id)) = w.pulldown_of else { return Some(&w.menu_items) };
        let items = &self.get_window(root)?.menu_items;
        Some(&item_along(items, &item_path(items, id, true)?)?.children)
    }

    /// [`menu_list`](Self::menu_list), to change.
    pub fn menu_list_mut(&mut self, menu: u32) -> Option<&mut Vec<MenuItem>> {
        let Some((root, id)) = self.get_window(menu)?.pulldown_of else {
            return Some(&mut self.get_window_mut(menu)?.menu_items);
        };
        let items = &mut self.get_window_mut(root)?.menu_items;
        let path = item_path(items, id, true)?;
        Some(&mut item_at(items, &path)?.children)
    }

    /// The handle of the pull-down of item `id` of menu window `root`
    /// (ADR-0155): an invisible `#Menu` child of the menu, made the first
    /// time it is asked for, standing for the item's children. Destroyed
    /// with the menu.
    pub fn pulldown_handle(&mut self, root: u32, id: u16) -> Option<u32> {
        let root = self.menu_root(root);
        let existing = self.get_window(root)?.children.iter().copied()
            .find(|&c| self.get_window(c).is_some_and(|w| w.pulldown_of == Some((root, id))));
        if existing.is_some() { return existing; }
        let hmq = self.get_window(root)?.hmq;
        let h = self.create_window("#Menu".to_string(), root, hmq);
        let w = self.get_window_mut(h)?;
        w.id = u32::from(id);
        w.owner = root;
        w.visible = false;
        w.pulldown_of = Some((root, id));
        Some(h)
    }

    /// The item window `menu`'s item `id` opens its submenu as, if one was
    /// asked for or given.
    fn pulldown_window(&self, root: u32, id: u16) -> Option<u32> {
        self.get_window(root)?.children.iter().copied()
            .find(|&c| self.get_window(c).is_some_and(|w| w.pulldown_of == Some((root, id))))
    }

    /// Whether menu window `sub` can become the submenu of an item itself:
    /// a menu of its own, no frame's menu bar, no pull-down already and not
    /// what menu `root` lies in.
    fn is_loose_menu(&self, sub: u32, root: u32) -> bool {
        self.get_window(sub).is_some_and(|w| w.class_name == "#Menu" && w.pulldown_of.is_none()
            && self.get_window(w.parent).is_none_or(|p| p.menu_hwnd != sub)) && !self.is_same_or_descendant(root, sub)
    }

    /// The submenu windows of menu `sub`, with the items they stand for.
    fn pulldowns(&self, sub: u32) -> Vec<(u32, u16)> {
        self.get_window(sub).map_or(&[][..], |w| &w.children).iter()
            .filter_map(|&c| self.get_window(c)?.pulldown_of.filter(|p| p.0 == sub).map(|p| (c, p.1))).collect()
    }

    /// Menu window `sub`, whose items are now those of item `id` of menu
    /// `root`, is that item's submenu from now on: what the program does to
    /// it afterwards shows there (ADR-0155 addendum). Its own submenus come
    /// with it. Where an identity is another item's too, which a submenu
    /// window cannot tell apart, the items stay a copy.
    fn adopt_submenu(&mut self, sub: u32, root: u32, id: u16) {
        let nested = self.pulldowns(sub);
        if std::iter::once(id).chain(nested.iter().map(|n| n.1)).any(|id| self.items_named(root, id) != 1) { return; }
        for (h, i) in nested { self.hang_pulldown(h, root, i); }
        self.hang_pulldown(sub, root, id);
        let default = self.get_window_mut(sub).and_then(|w| {
            w.menu_items = Vec::new();
            w.control_state.remove(&DEFAULT_ITEM_KEY)
        });
        if let Some(d) = default && let Some(r) = self.get_window_mut(root) { r.control_state.entry(DEFAULT_ITEM_KEY).or_insert(d); }
    }

    /// Menu window `h` stands for the submenu of item `id` of menu `root`.
    fn hang_pulldown(&mut self, h: u32, root: u32, id: u16) {
        self.set_parent(h, root);
        if let Some(w) = self.get_window_mut(h) {
            (w.pulldown_of, w.id, w.owner, w.visible) = (Some((root, id)), u32::from(id), root, false);
        }
    }

    /// Item `item` has left menu `root`, or only its submenu has (`stays`),
    /// and its submenu windows live on (`MM_REMOVEITEM`): each outermost one
    /// is a menu of its own again, with its items, as an object window. One
    /// whose identity another item of the menu has stays with that.
    fn release_submenus(&mut self, root: u32, item: MenuItem, stays: bool) {
        let others = self.items_named(root, item.id) > usize::from(stays);
        let Some(h) = self.pulldown_window(root, item.id).filter(|_| !others) else {
            for c in item.children { self.release_submenus(root, c, false); }
            return;
        };
        fn ids(items: &[MenuItem], out: &mut Vec<u16>) {
            for i in items { out.push(i.id); ids(&i.children, out); }
        }
        let mut inside = Vec::new();
        ids(&item.children, &mut inside);
        self.set_parent(h, HWND_OBJECT);
        for (n, i) in inside.into_iter().filter(|&i| self.items_named(root, i) == 0).filter_map(|i| Some((self.pulldown_window(root, i)?, i))).collect::<Vec<_>>() {
            self.hang_pulldown(n, h, i);
        }
        if let Some(w) = self.get_window_mut(h) { (w.pulldown_of, w.menu_items) = (None, item.children); }
    }

    /// The item menu `root` shows as selected, as indices from its items
    /// down: the keyboard's, the row under the pointer or the bar item it
    /// opened, or a shown pop-up menu's highlight.
    pub fn menu_selection(&self, root: u32) -> Option<Vec<usize>> {
        use super::pm_menubar::{cascade_chain, MenuMode, HOVER_ROW_KEY, MENU_MODE_KEY, OPEN_ITEM_KEY};
        let w = self.get_window(root)?;
        let state = |k| w.control_state.get(&k).copied().unwrap_or(0) as usize;
        if let Some(&lit) = w.control_state.get(&POPUP_SELECTED_KEY) { return item_path(self.menu_list(root)?, lit.checked_sub(1)? as u16, true); }
        let chain = cascade_chain(&w.control_state);
        if let Some(m) = w.control_state.get(&MENU_MODE_KEY).copied().and_then(MenuMode::decode) {
            let m = m.with_chain(&chain);
            return Some(std::iter::once(m.item).chain(m.row).chain(m.sub.rows()).collect());
        }
        let item = state(OPEN_ITEM_KEY).checked_sub(1)?;
        let cascade: Vec<usize> = chain.iter().map_while(|c| c.hilite).collect();
        let row = if cascade.is_empty() { state(HOVER_ROW_KEY).checked_sub(1) } else { chain.first().map(|c| c.row) };
        Some(std::iter::once(item).chain(row).chain(cascade).collect())
    }

    /// `menu` is shown as a pop-up menu and highlights the item with `id`,
    /// or none.
    pub fn popup_menu_selected(&mut self, menu: u32, id: Option<u32>) {
        if let Some(w) = self.get_window_mut(menu) { w.control_state.insert(POPUP_SELECTED_KEY, id.map_or(0, |id| (id & 0xFFFF) + 1)); }
    }

    /// The pop-up menu of `menu` is closed.
    pub fn popup_menu_closed(&mut self, menu: u32) {
        if let Some(w) = self.get_window_mut(menu) { w.control_state.remove(&POPUP_SELECTED_KEY); }
    }

    /// The style a menu's conditional cascades follow: menu `root`'s own,
    /// with `MS_CONDITIONALCASCADE` also when one of its pull-down handles
    /// has it (ADR-0155: programs set it on `hwndSubMenu`). The menu keeps
    /// one default item for all of them, as before.
    pub fn menu_cascade_style(&self, root: u32) -> u32 {
        let Some(w) = self.get_window(root) else { return 0 };
        let sub = w.children.iter().filter_map(|&c| self.get_window(c))
            .filter(|c| c.pulldown_of.is_some()).fold(0, |acc, c| acc | c.style);
        w.style | (sub & MS_CONDITIONALCASCADE)
    }

    /// The items `MM_INSERTITEM` / `MM_SETITEM` copy as a new item's
    /// submenu from `hwndSubMenu` `sub`: a menu window's or a pull-down
    /// handle's items; `None` for no submenu, or for one of `menu`'s own
    /// menu (the item would hold its own menu).
    pub fn submenu_items(&self, sub: u32, menu: u32) -> Option<Vec<MenuItem>> {
        if sub == 0 || self.menu_root(sub) == self.menu_root(menu)
            || self.get_window(sub).is_none_or(|w| w.class_name != "#Menu") { return None; }
        self.menu_list(sub).cloned()
    }

    /// Whether `sub` is the submenu of an item of `menu`'s own menu, as
    /// `MM_QUERYITEM` gave it.
    fn is_own_submenu(&self, menu: u32, sub: u32) -> bool {
        self.get_window(sub).and_then(|w| w.pulldown_of).is_some_and(|(root, _)| root == self.menu_root(menu))
    }

    /// How many items of menu `root` have identity `id`: a submenu window
    /// names its item by it.
    fn items_named(&self, root: u32, id: u16) -> usize {
        fn count(items: &[MenuItem], id: u16) -> usize {
            items.iter().map(|i| usize::from(i.id == id) + count(&i.children, id)).sum()
        }
        self.get_window(root).map_or(0, |w| count(&w.menu_items, id))
    }

    /// Whether `menu` is shown as a pop-up menu now.
    pub(super) fn menu_is_popup(&self, menu: u32) -> bool {
        self.get_window(menu).is_some_and(|w| w.control_state.contains_key(&POPUP_SELECTED_KEY))
    }

    /// How deep the list `menu` stands for lies in its menu: 0 for the
    /// menu's own items, else its item's depth.
    fn menu_list_depth(&self, menu: u32) -> usize {
        let Some((root, id)) = self.get_window(menu).and_then(|w| w.pulldown_of) else { return 0 };
        self.get_window(root).and_then(|w| item_path(&w.menu_items, id, true)).map_or(0, |p| p.len())
    }

    /// Whether `children` (an item's new submenu) and the item itself fit
    /// in the list `menu` stands for: the menu stays within
    /// `MAX_MENU_DEPTH` levels and `MAX_MENU_ITEMS` items (`added` of them
    /// new besides the children; `removed` those the item replaces).
    pub fn menu_has_room(&self, menu: u32, children: &[MenuItem], added: usize, removed: usize) -> bool {
        let root = self.menu_root(menu);
        let total = self.get_window(root).map_or(0, |w| tree_count(&w.menu_items));
        self.menu_list_depth(menu) + 1 + tree_depth(children) <= super::res_templates::MAX_MENU_DEPTH
            && total - removed.min(total) + added + tree_count(children) <= MAX_MENU_ITEMS
    }

    /// The items a pop-up of menu window `menu` shows (its own, or a
    /// pull-down handle's, ADR-0155), a conditional cascade's default
    /// marked, and that default; `None` for a menu without items.
    pub fn popup_items(&self, menu: u32) -> Option<(Vec<MenuItem>, Option<u32>)> {
        let items = self.menu_list(menu).filter(|l| !l.is_empty())?;
        // A conditional cascade menu's default: marked, and chosen by its
        // row (MS_CONDITIONALCASCADE, MM_SETDEFAULTITEMID).
        let root = self.menu_root(menu);
        let style = self.menu_cascade_style(root);
        let default = (style & MS_CONDITIONALCASCADE != 0)
            .then(|| self.get_window(root).and_then(|w| w.control_state.get(&DEFAULT_ITEM_KEY).copied())).flatten();
        let marked = with_default_mark(items, style, default).unwrap_or_else(|| items.clone());
        Some((marked, default))
    }

    /// Destroy the pull-down handles of menu `root` whose item is gone or
    /// has no submenu any more (ADR-0155).
    pub fn prune_pulldown_handles(&mut self, root: u32) {
        let root = self.menu_root(root);
        let Some(w) = self.get_window(root) else { return };
        let stale: Vec<u32> = w.children.iter().copied().filter(|&c| {
            self.get_window(c).and_then(|h| h.pulldown_of).is_some_and(|(_, id)| {
                let items = &w.menu_items;
                item_path(items, id, true).and_then(|p| item_along(items, &p)).is_none_or(|it| !it.has_submenu())
            })
        }).collect();
        for h in stale {
            self.destroy_window(h);
        }
    }

    /// The `FID_SYSMENU` window of frame `frame` (made now if the frame has
    /// a system menu and no such window yet).
    pub fn system_menu_window(&mut self, frame: u32) -> Option<u32> {
        if let Some(h) = self.find_child_by_id(frame, FID_SYSMENU) {
            return Some(h);
        }
        let flags = self.get_window(frame).filter(|w| w.frame_flags & FCF_SYSMENU != 0)?.frame_flags;
        let h = self.create_window("#Menu".to_string(), frame, 0);
        let w = self.get_window_mut(h)?;
        w.id = FID_SYSMENU;
        w.owner = frame;
        w.visible = false;
        w.menu_items = system_menu_items(flags);
        Some(h)
    }

    /// The attribute bits a program set on system command `cmd` in the
    /// `FID_SYSMENU` window of `frame` (0 without that window).
    pub fn system_menu_attr(&self, frame: u32, cmd: u32) -> u16 {
        let Some(menu) = self.find_child_by_id(frame, FID_SYSMENU) else { return 0 };
        let Some(w) = self.get_window(menu) else { return 0 };
        let Some(path) = item_path(&w.menu_items, cmd as u16, true) else { return 0 };
        let mut list = &w.menu_items[..];
        let mut attr = 0;
        for &i in &path {
            let Some(item) = list.get(i) else { return 0 };
            attr = item.attr;
            list = &item.children;
        }
        attr
    }

    /// Whether `SC_CLOSE` is turned away: Close is disabled in the system
    /// menu of the frame of `hwnd`.
    pub fn close_disabled(&self, hwnd: u32) -> bool {
        let frame = self.client_to_frame(hwnd);
        self.system_menu_attr(frame, SC_CLOSE) & MIA_DISABLED != 0
    }
}

impl Loader {
    /// An `MM_*` item message to menu `menu` (see the module documentation);
    /// `None` for other messages. `menu` may be a pull-down's handle
    /// (ADR-0155): the messages on a list of items act on the pull-down's
    /// items; selection, rectangles and a cascade's default act on its
    /// menu, finding the item at any depth.
    pub(super) fn menu_item_message(&self, menu: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let id = mp1 as u16;
        let ok = |b: bool| Some(ApiResult::Normal(b as u32));
        let cp = self.window_codepage(menu);
        let (root, pulldown) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.menu_root(menu), wm.get_window(menu).is_some_and(|w| w.pulldown_of.is_some()))
        };
        let deep = (mp1 >> 16) as u16 != 0;
        // Through a pull-down's handle, an item is found in its menu at any
        // depth (ids are unique in a menu).
        let root_deep = deep || pulldown;
        let result = match msg {
            MM_QUERYITEMCOUNT => {
                let wm = self.shared.window_mgr.lock_or_recover();
                return Some(ApiResult::Normal(wm.menu_list(menu).map_or(0, |l| l.len() as u32)));
            }
            MM_ISITEMVALID => {
                let wm = self.shared.window_mgr.lock_or_recover();
                return ok(wm.menu_list(menu).is_some_and(|l| is_valid(l, id, deep)));
            }
            MM_QUERYITEMATTR => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let attr = wm.menu_list_mut(menu).and_then(|l| {
                    let path = item_path(l, id, deep)?;
                    item_at(l, &path).map(|i| i.attr)
                }).unwrap_or(0);
                // Selected, or on the way to what is.
                let lit = attr & MIA_HILITED != 0 || wm.menu_selection(root).is_some_and(|sel| wm.get_window(root)
                    .and_then(|w| item_path(&w.menu_items, id, root_deep)).is_some_and(|p| sel.starts_with(&p)));
                let attr = if lit { attr | MIA_HILITED } else { attr };
                return Some(ApiResult::Normal((attr & mp2 as u16) as u32));
            }
            MM_SETITEMATTR => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let changed = wm.menu_list_mut(menu).and_then(|l| set_attr(l, id, deep, mp2 as u16, (mp2 >> 16) as u16));
                // "When the checked attribute of an owner-drawn menu item
                // changes, the system sends a WM_DRAWITEM message".
                if changed == Some(true) { wm.draw_owned_item(menu, id); }
                changed.is_some()
            }
            MM_QUERYITEMTEXTLENGTH | MM_QUERYITEMTEXT => {
                let text = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    wm.menu_list_mut(menu).and_then(|l| {
                        let path = item_path(l, id, true)?;
                        // One its owner draws has a text when it says so
                        // (MIS_TEXT), for the owner to draw.
                        item_at(l, &path).filter(|i| i.style & (MIS_BITMAP | MIS_SEPARATOR) == 0 && i.style & (MIS_OWNERDRAW | MIS_TEXT) != MIS_OWNERDRAW)
                            .map(|i| i.text.clone())
                    })
                };
                let Some(bytes) = text.map(|t| super::codepage::cp_encode(&t, cp)) else { return Some(ApiResult::Normal(0)) };
                if msg == MM_QUERYITEMTEXTLENGTH {
                    return Some(ApiResult::Normal(bytes.len() as u32));
                }
                // At most cchMax - 1 bytes and the NUL; 0 copies nothing.
                let max = (mp1 >> 16) as u16 as i16;
                if max <= 0 { return Some(ApiResult::Normal(0)); }
                let n = self.write_text_out(super::we_exec::message_pointer(2, mp2), max as usize, &bytes, cp);
                return Some(ApiResult::Normal(n.unwrap_or(0)));
            }
            MM_SETITEMTEXT => {
                if mp2 == 0 { return ok(false); }
                let Some(text) = self.given_text(super::we_exec::message_pointer(2, mp2), cp) else { return ok(false) };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let changed = wm.menu_list_mut(menu).and_then(|l| {
                    let path = item_path(l, id, true)?;
                    item_at(l, &path).map(|i| {
                        let is_new = i.text != text;
                        i.text = text;
                        is_new
                    })
                });
                if changed == Some(true) { wm.draw_owned_item(menu, id); }
                changed.is_some()
            }
            MM_ITEMPOSITIONFROMID => {
                let wm = self.shared.window_mgr.lock_or_recover();
                let pos = wm.menu_list(menu).and_then(|l| item_path(l, id, deep)).and_then(|p| p.last().copied());
                return Some(ApiResult::Normal(pos.map_or(MIT_ERROR_REPLY, |p| p as u32)));
            }
            MM_ITEMIDFROMPOSITION => {
                let wm = self.shared.window_mgr.lock_or_recover();
                let at = mp1 as u16 as i16;
                let item = wm.menu_list(menu).and_then(|l| usize::try_from(at).ok().and_then(|i| l.get(i)));
                return Some(ApiResult::Normal(item.map_or(MIT_ERROR_REPLY, |i| i.id as u32)));
            }
            MM_QUERYITEM => {
                let found = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let found = wm.menu_list_mut(menu).and_then(|l| {
                        let path = item_path(l, id, deep)?;
                        let pos = *path.last()?;
                        item_at(l, &path).map(|i| (pos, i.style, i.attr, i.id, i.has_submenu(), i.handle))
                    });
                    // An item with a submenu gives its pull-down's handle.
                    found.map(|(pos, style, attr, item_id, sub, handle)| {
                        let sub = if sub { wm.pulldown_handle(root, item_id).unwrap_or(0) } else { 0 };
                        (pos, style, attr, item_id, sub, handle)
                    })
                };
                let Some((pos, style, attr, item_id, sub, handle)) = found else { return ok(false) };
                let mut b = Vec::with_capacity(self.menuitem_size());
                for v in [pos as u16, style, attr, item_id] { b.extend_from_slice(&v.to_le_bytes()); }
                b.extend_from_slice(&sub.to_le_bytes());
                // hItem at the program's width, whole (ADR-0214).
                b.extend_from_slice(&handle.to_le_bytes()[..self.menuitem_size() - MENUITEM_HANDLE]);
                // (It asks only: nothing of the menu changed.)
                return ok(self.write_bytes_at(super::we_exec::message_pointer(2, mp2), &b).is_some());
            }
            MM_INSERTITEM => return Some(ApiResult::Normal(self.menu_insert_item(menu, message_pointer(1, mp1), message_pointer(2, mp2), cp))),
            MM_SETITEM => self.menu_set_item(menu, deep, message_pointer(2, mp2)),
            MM_SETITEMHANDLE => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                // The program's value as given, a WE program's whole
                // (ADR-0214).
                let handle = super::we_exec::message_value(2, mp2);
                let changed = wm.menu_list_mut(menu).and_then(|l| {
                    let path = item_path(l, id, true)?;
                    item_at(l, &path).map(|i| std::mem::replace(&mut i.handle, handle) != handle)
                });
                if changed == Some(true) { wm.draw_owned_item(menu, id); }
                changed.is_some()
            }
            MM_SELECTITEM => return ok(self.menu_select_item(root, id, root_deep, (mp2 >> 16) as u16 != 0)),
            MM_QUERYSELITEMID => {
                // `usincludesubmenus`, in the high word as in the others.
                let wm = self.shared.window_mgr.lock_or_recover();
                let sel = wm.menu_selection(root).and_then(|path| {
                    let items = &wm.get_window(root)?.menu_items;
                    // Through a pull-down's handle: what is selected in it.
                    let above = wm.get_window(menu)?.pulldown_of.map_or(Some(Vec::new()), |(_, id)| item_path(items, id, true))?;
                    if path.len() <= above.len() || !path.starts_with(&above) { return None; }
                    let end = if deep { path.len() } else { above.len() + 1 };
                    item_along(items, &path[..end]).map(|i| i.id)
                });
                return Some(ApiResult::Normal(sel.map_or(MIT_NONE as u32, |i| i as u32)));
            }
            MM_QUERYITEMRECT => return ok(self.menu_item_rect(root, id, root_deep, message_pointer(2, mp2))),
            // The style of the window it is sent to; the default kept by its
            // menu, which may be in any of the menu's pull-downs.
            MM_SETDEFAULTITEMID => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let cascade = wm.get_window(menu).is_some_and(|w| w.style & MS_CONDITIONALCASCADE != 0);
                let Some(w) = wm.get_window_mut(root) else { return ok(false) };
                if !cascade || item_path(&w.menu_items, mp1 as u16, true).is_none() { return ok(false); }
                w.control_state.insert(DEFAULT_ITEM_KEY, mp1 & 0xFFFF);
                true
            }
            MM_QUERYDEFAULTITEMID => {
                let wm = self.shared.window_mgr.lock_or_recover();
                let cascade = wm.get_window(menu).is_some_and(|w| w.style & MS_CONDITIONALCASCADE != 0);
                let id = wm.get_window(root).filter(|_| cascade)
                    .and_then(|w| w.control_state.get(&DEFAULT_ITEM_KEY).copied()).unwrap_or(0);
                return Some(ApiResult::Normal(id));
            }
            // The first "destroys any submenu window, and deletes any bit map
            // associated with the item, whereas MM_REMOVEITEM does not".
            MM_DELETEITEM | MM_REMOVEITEM => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let (gone, left) = wm.menu_list_mut(menu).map_or((None, 0), |l| {
                    let gone = item_path(l, id, deep).and_then(|path| list_of(l, &path).map(|(list, i)| list.remove(i)));
                    (gone, l.len() as u32)
                });
                if let Some(item) = gone {
                    if msg == MM_REMOVEITEM {
                        wm.release_submenus(root, item, false);
                    } else {
                        delete_item_bitmaps(&mut wm, &item);
                    }
                }
                wm.prune_pulldown_handles(root);
                wm.menu_changed(root);
                return Some(ApiResult::Normal(left));
            }
            _ => return None,
        };
        if result {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.menu_changed(root);
        }
        ok(result)
    }

    /// `MM_SETITEM`: the item `MENUITEM` at `pitem` names by its id takes
    /// its style, attributes, handle and submenu (`hwndSubMenu`, as in
    /// `MM_INSERTITEM`); its position and text stay.
    fn menu_set_item(&self, menu: u32, deep: bool, pitem: GuestPtr) -> bool {
        let Some(raw) = self.read_bytes_at(pitem, self.menuitem_size()) else { return false };
        let word = |o: u32| u16::from_le_bytes([raw[o as usize], raw[o as usize + 1]]);
        let long = |o: usize| u32::from_le_bytes(raw[o..o + 4].try_into().unwrap_or([0; 4]));
        let (style, attr, id) = (word(MENUITEM_STYLE), word(MENUITEM_ATTR), word(MENUITEM_ID));
        let (sub, handle) = (long(MENUITEM_SUBMENU as usize), menuitem_handle(&raw));
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let children = wm.submenu_items(sub, menu);
        if children.is_none() && style & MIS_SUBMENU != 0 && sub != 0 && !wm.is_own_submenu(menu, sub) { return false; }
        if let Some(c) = &children {
            let replaced = wm.menu_list(menu).and_then(|l| Some(tree_count(&item_along(l, &item_path(l, id, deep)?)?.children))).unwrap_or(0);
            if !wm.menu_has_room(menu, c, 0, replaced) { return false; }
        }
        let Some(l) = wm.menu_list_mut(menu) else { return false };
        let Some(path) = item_path(l, id, deep) else { return false };
        let Some(item) = item_at(l, &path) else { return false };
        // Another thing to draw: its owner is asked again.
        if (item.style, item.handle) != (style, handle) { (item.picture, item.measured, item.drawn_at) = (None, None, None); }
        let is_marked_anew = item.attr != attr;
        (item.style, item.attr, item.handle) = (style, attr, handle);
        // Its submenu goes when another comes, or none is left to it; one
        // the program has the window of lives on there.
        let given = children.is_some();
        let old = (given || style & MIS_SUBMENU == 0 && sub == 0).then(|| MenuItem {
            children: std::mem::take(&mut item.children), ..item.clone()
        });
        let root = wm.menu_root(menu);
        // (Before the new ones are there, which may have the same identities.)
        if let Some(old) = old { wm.release_submenus(root, old, true); }
        if let Some(c) = children && let Some(l) = wm.menu_list_mut(menu)
            && let Some(item) = item_path(l, id, deep).and_then(|path| item_at(l, &path)) { item.children = c; }
        if given && wm.is_loose_menu(sub, root) { wm.adopt_submenu(sub, root, id); }
        wm.prune_pulldown_handles(root);
        if is_marked_anew { wm.draw_owned_item(menu, id); }
        true
    }

    /// `MM_SELECTITEM`: highlight item `id` as the keyboard menu mode does
    /// (a bar item, or a pull-down row with its bar item); `MIT_NONE` leaves
    /// menu mode. With `dismiss`, a chosen item's command is posted to the
    /// owner and the menu dismissed. FALSE when there is no such item.
    fn menu_select_item(&self, menu: u32, id: u16, deep: bool, dismiss: bool) -> bool {
        use super::pm_menubar::{chosen_message, MenuItemRef, MenuMode, Path};
        if id == MIT_NONE as u16 {
            self.end_menu_mode(menu, true);
            return true;
        }
        let found = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(menu).and_then(|w| {
                let path = item_path(&w.menu_items, id, deep)?;
                let item = item_along(&w.menu_items, &path)?;
                let command = !item.has_submenu() && super::pm_menubar::selectable(item);
                Some((path, item.style, command, wm.menu_is_popup(menu)))
            })
        };
        let Some((path, style, command, popup)) = found else { return false };
        if dismiss {
            // Only what the user could choose is chosen with it.
            self.end_menu_mode(menu, true);
            if !command { return true; }
            let (msg, mp1, _) = chosen_message(MenuItemRef { id, style });
            self.shared.window_mgr.lock_or_recover().single_choice(menu, id);
            self.post_menu_command(menu, msg, mp1, super::pm_dialog::command_mp2(CMDSRC_MENU, false));
            return true;
        }
        if popup {
            self.popup_select(menu, Some(id.into()));
            return true;
        }
        let row = path.get(1).copied();
        let sub = Path::of(path.get(2..).unwrap_or(&[]));
        self.set_menu_mode(menu, Some(MenuMode { item: path[0], row, sub }));
        true
    }

    /// `MM_QUERYITEMRECT`: item `id`'s rectangle, in the menu window's
    /// coordinates, written to `prect`. A menu bar's items lie side by
    /// side; a pull-down's rows (Warpine's pull-downs are not windows)
    /// below the bar under their item, a cascade's where it opens
    /// (`cascade_offset`); a pop-up menu's items one above the next from
    /// its top. FALSE when there is no such item (or it is in a pop-up
    /// menu's cascade).
    fn menu_item_rect(&self, menu: u32, id: u16, deep: bool, prect: GuestPtr) -> bool {
        let rect = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(menu).and_then(|w| {
                let path = item_path(&w.menu_items, id, deep)?;
                // A frame's menu bar is one, whatever its style.
                let bar = w.style & MS_ACTIONBAR != 0 || w.id == FID_MENU;
                let face = wm.menu_face(menu);
                let bar_h = bar_layout(&w.menu_items, face).h;
                // From the top of the menu window, y down, to its
                // coordinates.
                let up = |r: crate::gui::damage::Rect, top: i32| [r.x0, top - r.y1, r.x1, top - r.y0];
                let in_bar = |i: usize| bar_layout(&w.menu_items, face).items[i];
                match (bar, path.as_slice()) {
                    (true, &[i]) => Some(up(in_bar(i), bar_h)),
                    (true, &[i, ref above @ .., r]) => {
                        // A cascade's row: where the cascades along the path
                        // open (pm_menubar's placement), from the pull-down's
                        // corner below the bar.
                        let frame = wm.get_window(w.parent).map_or((w.cx, w.cy), |f| (f.cx, f.cy));
                        let below_bar = frame.1 - (w.y + w.cy) + bar_h;
                        let (mut parent, mut corner) = (&w.menu_items[i], (w.x + in_bar(i).x0, below_bar));
                        for &r in above {
                            let (dx, dy) = super::pm_menubar::cascade_offset(corner, parent, r, frame, face);
                            corner = (corner.0 + dx, corner.1 + dy);
                            parent = parent.children.get(r)?;
                        }
                        let row = pulldown_layout(parent, face).items[r].offset(corner.0 - w.x, corner.1 - below_bar);
                        Some(up(row, 0))
                    }
                    (false, &[r]) => {
                        let items = crate::gui::system_menu::menu_popup_items(&w.menu_items, None);
                        Some(up(crate::gui::popup_menu::popup_layout(&items, wm.popup_menu_face(menu)).items[r], w.cy))
                    }
                    _ => None,
                }
            })
        };
        let Some(r) = rect else { return false };
        let bytes: Vec<u8> = r.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.write_bytes_at(prect, &bytes).is_some()
    }

    /// `MM_INSERTITEM`: the item `MENUITEM` at `pitem` describes, with text
    /// `ptext` for an `MIS_TEXT` item, at its `iPosition` (`MIT_END`: last).
    /// Returns its index, or `MIT_ERROR`.
    fn menu_insert_item(&self, menu: u32, pitem: GuestPtr, ptext: GuestPtr, cp: u32) -> u32 {
        let Some(raw) = self.read_bytes_at(pitem, self.menuitem_size()) else { return MIT_ERROR_REPLY };
        let word = |o: u32| u16::from_le_bytes([raw[o as usize], raw[o as usize + 1]]);
        let pos = word(0) as i16;
        let (style, attr, id) = (word(MENUITEM_STYLE), word(MENUITEM_ATTR), word(MENUITEM_ID));
        let sub = u32::from_le_bytes(raw[MENUITEM_SUBMENU as usize..MENUITEM_SUBMENU as usize + 4].try_into().unwrap_or([0; 4]));
        let text = if style & MIS_TEXT != 0 || style & (MIS_BITMAP | MIS_SEPARATOR | MIS_OWNERDRAW) == 0 {
            let Some(text) = self.given_text(ptext, cp) else { return MIT_ERROR_REPLY };
            text
        } else { String::new() };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let given = wm.submenu_items(sub, menu);
        // (Without MIS_SUBMENU the field may hold anything.)
        if given.is_none() && sub != 0 && style & MIS_SUBMENU != 0 { return MIT_ERROR_REPLY; }
        let adopt = given.is_some() && wm.is_loose_menu(sub, wm.menu_root(menu));
        let children = given.unwrap_or_default();
        if !wm.menu_has_room(menu, &children, 1, 0) { return MIT_ERROR_REPLY; }
        let root = wm.menu_root(menu);
        let Some(l) = wm.menu_list_mut(menu) else { return MIT_ERROR_REPLY };
        let at = if pos == MIT_END || pos < 0 { l.len() } else { (pos as usize).min(l.len()) };
        let handle = menuitem_handle(&raw);
        l.insert(at, MenuItem { id, style, attr, text, children, handle, ..Default::default() });
        if adopt { wm.adopt_submenu(sub, root, id); }
        wm.menu_changed(root);
        at as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::guest_ptr::NO_MEMORY;

    fn item(id: u16, attr: u16, children: Vec<MenuItem>) -> MenuItem {
        MenuItem { id, style: MIS_TEXT | if children.is_empty() { 0 } else { MIS_SUBMENU }, attr,
                   text: format!("~Item {id}"), children, ..Default::default() }
    }

    fn bar() -> Vec<MenuItem> {
        vec![item(1, 0, vec![item(11, 0, vec![]), item(12, 0, vec![])]), item(2, MIA_DISABLED, vec![item(21, 0, vec![])])]
    }

    /// Of a group's single choices the one chosen is checked, and no other
    /// of that group; items of another kind and of other groups stay.
    #[test]
    fn a_single_choice_checks_one_item_of_its_group() {
        let mut wm = WindowManager::new();
        let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, 0);
        let of = |id, style: u16, attr| { let mut i = item(id, attr, vec![]); i.style |= style; i };
        wm.get_window_mut(menu).unwrap().menu_items = vec![
            of(1, MIS_SINGLE, MIA_CHECKED), of(2, MIS_GROUP | MIS_SINGLE, MIA_CHECKED), of(3, MIS_SINGLE, 0), of(4, 0, MIA_CHECKED),
            MenuItem { style: MIS_SEPARATOR, text: String::new(), ..item(9, 0, vec![]) }, of(5, MIS_SINGLE, MIA_CHECKED), of(6, MIS_GROUP | MIS_SINGLE, MIA_CHECKED)];
        let checked = |wm: &WindowManager| wm.get_window(menu).unwrap().menu_items.iter()
            .filter(|i| i.attr & MIA_CHECKED != 0).map(|i| i.id).collect::<Vec<_>>();
        wm.single_choice(menu, 3);
        assert_eq!(checked(&wm), [1, 3, 4, 5, 6]);
        wm.single_choice(menu, 4);
        wm.single_choice(menu, 77);
        assert_eq!(checked(&wm), [1, 3, 4, 5, 6], "no single choice, and none");
        wm.single_choice(menu, 2);
        assert_eq!(checked(&wm), [1, 2, 4, 5, 6]);
    }

    /// The owner of a menu bar measures each item it draws once, and draws
    /// it; asked again, only those it was not asked about.
    #[test]
    fn the_owner_is_asked_about_the_bar_items_it_draws() {
        use super::super::pm_owner::OwnerCallKind::{DrawMenuItem, MeasureMenuItem};
        let mut wm = WindowManager::new();
        let frame = wm.create_window("F".into(), HWND_DESKTOP, 0);
        let menu = wm.create_window("#Menu".into(), frame, 0);
        let drawn = |id, measured| { let mut i = item(id, 0, vec![]); i.style |= MIS_OWNERDRAW; i.measured = measured; i };
        wm.get_window_mut(menu).unwrap().menu_items = vec![drawn(1, None), item(2, 0, vec![]), drawn(3, Some((40, 20)))];
        let asked = |wm: &mut WindowManager, all| {
            wm.owner_calls.clear();
            wm.ask_about_bar(menu, all);
            wm.owner_calls.iter().map(|c| c.kind).collect::<Vec<_>>()
        };
        let (one, three) = (DrawMenuItem { id: 1, hilite: None }, DrawMenuItem { id: 3, hilite: None });
        assert_eq!(asked(&mut wm, true), [MeasureMenuItem { id: 1 }, one, three]);
        let bar = &mut wm.get_window_mut(menu).unwrap().menu_items;
        bar[0].measured = Some((9, 9));
        let size = wm.owner_item_size(menu, 3);
        wm.get_window_mut(menu).unwrap().menu_items[2].drawn_at = size;
        assert_eq!(asked(&mut wm, false), [one]);
        assert_eq!(asked(&mut wm, true), [one, three]);
        // A taller item comes: what was drawn for lower ones is asked for again.
        wm.get_window_mut(menu).unwrap().menu_items.push(drawn(4, Some((10, 60))));
        assert_eq!(asked(&mut wm, false), [one, three, DrawMenuItem { id: 4, hilite: None }]);
        assert_eq!(wm.owner_item_size(menu, 4).map(|s| s.1), Some(60), "as high as its owner said");
        assert_eq!(wm.owner_item_size(menu, 3).map(|(w, _)| w >= 40), Some(true));
        assert_eq!(wm.owner_item_size(menu, 9), None);
        // One whose identity an item in a pull-down before it has too, which
        // is as large as it is there (code review 2027-01-02: the owner was
        // asked for ever).
        let mut twice = [item(5, 0, vec![drawn(6, Some((90, 30)))]), drawn(6, Some((10, 10)))];
        wm.get_window_mut(menu).unwrap().menu_items = twice.to_vec();
        let size = wm.owner_item_size(menu, 6);
        (twice[0].children[0].drawn_at, twice[1].drawn_at) = (size, size);
        wm.get_window_mut(menu).unwrap().menu_items = twice.to_vec();
        assert_eq!(asked(&mut wm, false), []);
    }

    /// A pop-up menu that waits to be shown has its items drawn at the size
    /// they will have in it, not in a menu bar.
    #[test]
    fn a_waiting_popup_menus_items_are_drawn_at_its_sizes() {
        let mut wm = WindowManager::new();
        let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, 0);
        let mut own = item(1, 0, vec![]);
        (own.style, own.measured) = (own.style | MIS_OWNERDRAW, Some((40, 28)));
        let wide = MenuItem { text: "A much wider item than the other".into(), ..item(2, 0, vec![]) };
        wm.get_window_mut(menu).unwrap().menu_items = vec![own, wide];
        let asked = crate::gui::message::PopupRequest {
            owner: menu, menu, items: Vec::new(), face: wm.popup_menu_face(menu), x: 0, y: 0, position_on_item: false, item: None, default: None,
            buttons: 0, button_down: false, drops_down: false,
        };
        wm.pending_popups.insert(menu, asked);
        let waiting = wm.owner_item_size(menu, 1).unwrap();
        wm.pending_popups.clear();
        wm.popup_menu_selected(menu, None);
        assert_eq!(Some(waiting), wm.owner_item_size(menu, 1), "as when it is open");
        assert!(waiting.1 == 28 && waiting.0 > 40, "{waiting:?}");
    }

    /// One bitmap is held once for all the items that show it, and a menu's
    /// pictures end at the bound: the items past it are their texts.
    #[test]
    fn the_pictures_of_menus_are_shared_and_bounded() {
        let surface = |w, h| crate::gui::Surface::new(w, h);
        let mut wm = WindowManager::new();
        let menu = wm.create_window("#Menu".into(), HWND_DESKTOP, 0);
        let big = (8192, MAX_MENU_ROW_H as u32);
        let fit = MAX_MENU_PICTURE_PELS / (big.0 as usize * big.1 as usize);
        let shows = |hbm: u32| MenuItem { id: hbm as u16, style: MIS_BITMAP, handle: hbm.into(), ..MenuItem::default() };
        let one = wm.create_bitmap(surface(big.0, big.1), 24, 1);
        wm.get_window_mut(menu).unwrap().menu_items = vec![shows(one); 4 * fit];
        assert!(wm.take_menu_pictures(menu) && !wm.take_menu_pictures(menu), "taken once");
        let pictures = |wm: &WindowManager| wm.get_window(menu).unwrap().menu_items.iter().map(|i| i.picture.clone()).collect::<Vec<_>>();
        let all = pictures(&wm);
        assert!(all.iter().all(|p| std::sync::Arc::ptr_eq(&p.as_ref().unwrap().pels, &all[0].as_ref().unwrap().pels)));
        drop(all);
        // As many others as fit beside it, then none.
        let others: Vec<u32> = (0..fit).map(|_| wm.create_bitmap(surface(big.0, big.1), 24, 1)).collect();
        wm.get_window_mut(menu).unwrap().menu_items.extend(others.into_iter().map(shows));
        wm.take_menu_pictures(menu);
        let shown = pictures(&wm)[4 * fit..].iter().filter(|p| p.is_some()).count();
        assert_eq!(shown, fit - 1);
        // Those gone make room again.
        wm.get_window_mut(menu).unwrap().menu_items.drain(..4 * fit);
        wm.take_menu_pictures(menu);
        assert!(pictures(&wm).iter().all(Option::is_some));
    }

    /// `MM_SELECTITEM` with its dismiss flag chooses, so a single choice is
    /// checked with it.
    #[test]
    fn choosing_by_message_checks_a_single_choice() {
        let (l, _, menu) = fixture();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            for i in &mut wm.get_window_mut(menu).unwrap().menu_items[0].children { i.style |= MIS_SINGLE; }
        }
        assert_eq!(send(&l, menu, MM_SELECTITEM, 11 | 1 << 16, 1 << 16), 1);
        assert_eq!(send(&l, menu, MM_QUERYITEMATTR, 11 | 1 << 16, MIA_CHECKED.into()), u32::from(MIA_CHECKED));
    }

    /// Round five S2: a pop-up menu window (on the desktop) takes the size
    /// the GUI draws it at, so a program can place it before it shows (the
    /// Task Bar hangs its menus below the bar); a frame's menu bar does not.
    #[test]
    fn a_popup_menu_window_takes_its_drawn_size() {
        let mut wm = WindowManager::new();
        let popup = wm.create_window("#Menu".into(), HWND_DESKTOP, 0);
        let separator = MenuItem { style: MIS_SEPARATOR, text: String::new(), ..item(9, 0, vec![]) };
        wm.get_window_mut(popup).unwrap().menu_items = vec![item(1, 0, vec![]), separator, item(2, 0, vec![])];
        wm.size_popup_menu(popup);
        let w = wm.get_window(popup).unwrap();
        // Two rows and a separator, the edges and the bottom pad.
        assert_eq!(w.cy, 2 * crate::gui::popup_menu::POPUP_ITEM_H + crate::gui::popup_menu::POPUP_SEPARATOR_H + 2 + MENU_BOTTOM_PAD);
        assert!(w.cx > 0);
        let frame = wm.create_window("F".into(), HWND_DESKTOP, 0);
        let menubar = wm.create_window("#Menu".into(), frame, 0);
        wm.get_window_mut(menubar).unwrap().menu_items = bar();
        wm.size_popup_menu(menubar);
        assert_eq!(wm.get_window(menubar).unwrap().cy, 0, "a frame's menu is laid out by its frame");
        // Round seven P5: in a face taller than a row, the rows grow.
        let small = wm.get_window(popup).unwrap().cy;
        wm.get_window_mut(popup).unwrap().pres_params.set(super::super::pm_presparam::PP_FONTNAMESIZE, b"24.Helv\0");
        wm.size_popup_menu(popup);
        let row = crate::gui::popup_menu::popup_row_h(wm.popup_menu_face(popup));
        assert!(row > crate::gui::popup_menu::POPUP_ITEM_H, "{row}");
        assert_eq!(wm.get_window(popup).unwrap().cy, 2 * row + crate::gui::popup_menu::POPUP_SEPARATOR_H + 2 + MENU_BOTTOM_PAD);
        assert!(wm.get_window(popup).unwrap().cy > small);
    }

    #[test]
    fn items_are_found_on_the_bar_and_in_submenus_when_asked() {
        let b = bar();
        assert_eq!(item_path(&b, 2, false), Some(vec![1]));
        assert_eq!(item_path(&b, 12, false), None, "not without fIncludeSubmenus");
        assert_eq!(item_path(&b, 12, true), Some(vec![0, 1]));
        assert_eq!(item_path(&b, 99, true), None);
    }

    #[test]
    fn attributes_are_set_under_their_mask_and_validity_follows_the_bar_item() {
        let mut b = bar();
        assert_eq!(set_attr(&mut b, 11, true, MIA_CHECKED | MIA_DISABLED, MIA_CHECKED), Some(true));
        assert_eq!(set_attr(&mut b, 11, true, MIA_CHECKED, MIA_CHECKED), Some(false), "as it was");
        assert_eq!(b[0].children[0].attr, MIA_CHECKED);
        assert_eq!(set_attr(&mut b, 11, true, MIA_CHECKED, 0), Some(true));
        assert_eq!(b[0].children[0].attr, 0, "only the masked bits change");
        assert_eq!(set_attr(&mut b, 11, false, MIA_CHECKED, MIA_CHECKED), None, "not found without submenus");
        assert!(is_valid(&b, 12, true));
        assert!(!is_valid(&b, 21, true), "its bar item is disabled");
        assert!(!is_valid(&b, 99, true));
    }

    #[test]
    fn the_system_menu_holds_the_system_commands_under_sc_sysmenu() {
        let items = system_menu_items(FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX);
        assert_eq!((items.len(), items[0].id as u32), (1, SC_SYSMENU));
        let ids: Vec<u32> = items[0].children.iter().filter(|c| c.style & MIS_SEPARATOR == 0).map(|c| c.id as u32).collect();
        assert!(ids.contains(&SC_CLOSE) && ids.contains(&SC_MOVE) && ids.contains(&SC_TASKMANAGER), "{ids:?}");
        assert!(items[0].children.iter().all(|c| c.style & MIS_SEPARATOR != 0 || c.style & MIS_SYSCOMMAND != 0));
    }

    /// A frame with a menu bar of [`bar`], on a mock loader.
    fn fixture() -> (Loader, u32, u32) {
        let l = Loader::new_mock();
        let (frame, menu) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(frame).unwrap().frame_flags = FCF_TITLEBAR | FCF_SYSMENU;
            let menu = wm.create_window("#Menu".into(), frame, 0);
            let m = wm.get_window_mut(menu).unwrap();
            (m.id, m.menu_items) = (FID_MENU, bar());
            (frame, menu)
        };
        (l, frame, menu)
    }

    fn send(l: &Loader, menu: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
        match l.menu_item_message(menu, msg, mp1, mp2) { Some(ApiResult::Normal(v)) => v, other => panic!("{other:?}") }
    }

    #[test]
    fn the_item_messages_answer_as_documented() {
        let (l, _, menu) = fixture();
        let deep = 1 << 16;
        assert_eq!(send(&l, menu, MM_QUERYITEMCOUNT, 0, 0), 2);
        // WinCheckMenuItem / WinIsMenuItemChecked / WinEnableMenuItem.
        assert_eq!(send(&l, menu, MM_SETITEMATTR, 12 | deep, MIA_CHECKED as u32 | (MIA_CHECKED as u32) << 16), 1);
        assert_eq!(send(&l, menu, MM_QUERYITEMATTR, 12 | deep, MIA_CHECKED as u32), MIA_CHECKED as u32);
        assert_eq!(send(&l, menu, MM_SETITEMATTR, 12 | deep, MIA_DISABLED as u32 | (MIA_DISABLED as u32) << 16), 1);
        assert_eq!(send(&l, menu, MM_ISITEMVALID, 12 | deep, 0), 0);
        assert_eq!(send(&l, menu, MM_SETITEMATTR, 99 | deep, MIA_CHECKED as u32), 0, "no such item");
        // Positions and ids.
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 12 | deep, 0), 1);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 12, 0), MIT_ERROR_REPLY);
        assert_eq!(send(&l, menu, MM_ITEMIDFROMPOSITION, 1, 0), 2);
        assert_eq!(send(&l, menu, MM_ITEMIDFROMPOSITION, 7, 0), MIT_ERROR_REPLY);
        // Text.
        let buf = 0x0010_0000;
        assert_eq!(send(&l, menu, MM_QUERYITEMTEXTLENGTH, 11, 0), 8);
        assert_eq!(send(&l, menu, MM_QUERYITEMTEXT, 11 | 5 << 16, buf), 4, "cut to cchMax - 1");
        assert_eq!(l.guest_read_bytes(buf, 5).unwrap(), b"~Ite\0");
        l.guest_write_bytes(buf, b"~Renamed\0").unwrap();
        assert_eq!(send(&l, menu, MM_SETITEMTEXT, 11, buf), 1);
        assert_eq!(send(&l, menu, MM_SETITEMTEXT, 11, NO_MEMORY), 0, "no text there");
        assert_eq!(send(&l, menu, MM_QUERYITEMTEXTLENGTH, 11, 0), 8);
        // MM_QUERYITEM: an item with a submenu names its pull-down's
        // handle (ADR-0155), the same one each time.
        assert_eq!(send(&l, menu, MM_QUERYITEM, 1, buf), 1);
        let mi = l.guest_read_bytes(buf, MENUITEM_SIZE).unwrap();
        let sub = u32::from_le_bytes(mi[8..12].try_into().unwrap());
        assert_eq!(u16::from_le_bytes([mi[6], mi[7]]), 1);
        assert!(sub != 0 && sub != menu, "a handle of its own");
        assert_eq!(send(&l, menu, MM_QUERYITEM, 1, buf), 1);
        assert_eq!(u32::from_le_bytes(l.guest_read_bytes(buf.wrapping_add(8), 4).unwrap().try_into().unwrap()), sub);
    }

    /// A pull-down's handle (ADR-0155): MM_INSERTITEM, MM_DELETEITEM and
    /// the counts sent to it act on the pull-down's items; the menu bar is
    /// left as it was; a cascade inside has a handle of its own.
    #[test]
    fn a_pulldowns_handle_holds_its_items() {
        let (l, _, menu) = fixture();
        let buf = 0x0010_0000;
        assert_eq!(send(&l, menu, MM_QUERYITEM, 1, buf), 1);
        let sub = u32::from_le_bytes(l.guest_read_bytes(buf.wrapping_add(8), 4).unwrap().try_into().unwrap());
        let bar = send(&l, menu, MM_QUERYITEMCOUNT, 0, 0);
        assert_eq!(send(&l, sub, MM_QUERYITEMCOUNT, 0, 0), 2, "item 1's two rows");
        let (pitem, ptext) = (0x0010_0200, 0x0010_0300);
        let mut mi = Vec::new();
        for v in [1u16, MIS_TEXT, 0, 15] { mi.extend_from_slice(&v.to_le_bytes()); }
        mi.extend_from_slice(&[0; 8]);
        l.guest_write_bytes(pitem, &mi).unwrap();
        l.guest_write_bytes(ptext, b"~Recent\0").unwrap();
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, NO_MEMORY), MIT_ERROR_REPLY, "no text there");
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, ptext), 1, "between the rows");
        assert_eq!(send(&l, sub, MM_QUERYITEMCOUNT, 0, 0), 3);
        assert_eq!(send(&l, menu, MM_QUERYITEMCOUNT, 0, 0), bar, "the bar is unchanged");
        assert_eq!(send(&l, sub, MM_ITEMIDFROMPOSITION, 1, 0), 15);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 15 | 1 << 16, 0), 1, "found from the bar, at any depth");
        assert_eq!(send(&l, sub, MM_QUERYITEMTEXTLENGTH, 15, 0), 7);
        assert_eq!(send(&l, sub, MM_DELETEITEM, 15, 0), 2, "rows left");
        assert_eq!(send(&l, sub, MM_ITEMPOSITIONFROMID, 15, 0), MIT_ERROR_REPLY);
        // Once its item is gone, the handle holds nothing.
        assert_eq!(send(&l, menu, MM_DELETEITEM, 1, 0), bar - 1);
        assert_eq!(send(&l, sub, MM_QUERYITEMCOUNT, 0, 0), 0);
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, ptext), MIT_ERROR_REPLY);
    }

    /// A pull-down's handle (code review 2026-12-03): the menu cannot be
    /// copied into its own pull-down, nesting stops at MAX_MENU_DEPTH, a
    /// handle whose item is deleted is destroyed, and a pop-up of the
    /// handle shows the pull-down's items.
    #[test]
    fn pulldown_handles_are_bounded_and_pruned() {
        let (l, _, menu) = fixture();
        let buf = 0x0010_0000;
        assert_eq!(send(&l, menu, MM_QUERYITEM, 1, buf), 1);
        let sub = u32::from_le_bytes(l.guest_read_bytes(buf.wrapping_add(8), 4).unwrap().try_into().unwrap());
        let total = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(menu).map(|w| tree_count(&w.menu_items)).unwrap();
        let before = total(&l);
        // MM_INSERTITEM into the pull-down with the menu itself as hwndSubMenu.
        let pitem = 0x0010_0200;
        let mut mi = Vec::new();
        for v in [MIT_END as u16, MIS_TEXT | MIS_SUBMENU, 0, 40] { mi.extend_from_slice(&v.to_le_bytes()); }
        mi.extend_from_slice(&menu.to_le_bytes());
        mi.extend_from_slice(&[0; 4]);
        l.guest_write_bytes(pitem, &mi).unwrap();
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, 0), MIT_ERROR_REPLY);
        assert_eq!(total(&l), before, "no copy of its own menu");
        // A chain of nested items stops at MAX_MENU_DEPTH.
        let deep = (0..40u16).fold(Vec::new(), |inner, i| vec![MenuItem { id: 500 + i, style: MIS_TEXT, attr: 0,
            text: String::new(), children: inner, ..Default::default() }]);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            assert!(!wm.menu_has_room(sub, &deep, 1, 0), "too deep");
            assert!(wm.menu_has_room(sub, &[], 1, 0));
            assert_eq!(wm.popup_items(sub).map(|(i, _)| i.len()), Some(2), "the pull-down's own rows");
        }
        // Deleting item 1 destroys its handle.
        send(&l, menu, MM_DELETEITEM, 1, 0);
        assert!(l.shared.window_mgr.lock_or_recover().get_window(sub).is_none(), "the handle is gone");
    }

    /// A `MENUITEM` with these fields at `at`.
    fn put_item(l: &Loader, at: u32, style: u16, id: u16, sub: u32) {
        let mut mi = Vec::new();
        for v in [MIT_END as u16, style, 0, id] { mi.extend_from_slice(&v.to_le_bytes()); }
        mi.extend_from_slice(&sub.to_le_bytes());
        mi.extend_from_slice(&[0; 4]);
        l.guest_write_bytes(at, &mi).unwrap();
        l.guest_write_bytes(at + 0x100, b"Text\0").unwrap();
    }

    /// `hwndSubMenu` of item `id` of `menu`.
    fn submenu_of(l: &Loader, menu: u32, id: u32) -> u32 {
        assert_eq!(send(l, menu, MM_QUERYITEM, id | 1 << 16, 0x0010_0800), 1);
        l.guest_read::<u32>(0x0010_0808).unwrap()
    }

    fn new_menu(l: &Loader) -> u32 {
        l.shared.window_mgr.lock_or_recover().create_window("#Menu".into(), HWND_OBJECT, 0)
    }

    /// A submenu keeps its window while its item is there, also when all
    /// its items go or when it never had one, so a program fills it again.
    #[test]
    fn an_empty_submenu_can_be_filled() {
        let (l, _, menu) = fixture();
        let pitem = 0x0010_0000;
        let sub = submenu_of(&l, menu, 1);
        for id in [11, 12] { send(&l, sub, MM_DELETEITEM, id, 0); }
        assert_eq!(send(&l, sub, MM_QUERYITEMCOUNT, 0, 0), 0);
        assert_eq!(submenu_of(&l, menu, 1), sub);
        put_item(&l, pitem, MIS_TEXT, 13, 0);
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, pitem + 0x100), 0);
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 3, 0);
        assert_ne!(send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x100), MIT_ERROR_REPLY);
        let new = submenu_of(&l, menu, 3);
        assert_ne!(new, 0, "a submenu empty from the start");
        put_item(&l, pitem, MIS_TEXT, 31, 0);
        assert_eq!(send(&l, new, MM_INSERTITEM, pitem, pitem + 0x100), 0);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 31 | 1 << 16, 0), 0);
    }

    /// The menu given as `hwndSubMenu` is the item's submenu from then on:
    /// what is put into it later shows, at any depth, and MM_QUERYITEM
    /// gives it back.
    #[test]
    fn a_menu_built_from_the_top_down_has_its_items() {
        let (l, _, menu) = fixture();
        let pitem = 0x0010_0000;
        let (file, recent) = (new_menu(&l), new_menu(&l));
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 60, recent);
        send(&l, file, MM_INSERTITEM, pitem, pitem + 0x100);
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 50, file);
        assert_eq!(send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x100), 2);
        assert_eq!((submenu_of(&l, menu, 50), submenu_of(&l, menu, 60)), (file, recent));
        put_item(&l, pitem, MIS_TEXT, 61, 0);
        assert_eq!(send(&l, recent, MM_INSERTITEM, pitem, pitem + 0x100), 0);
        put_item(&l, pitem, MIS_TEXT, 51, 0);
        assert_eq!(send(&l, file, MM_INSERTITEM, pitem, pitem + 0x100), 1);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 61 | 1 << 16, 0), 0);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 51 | 1 << 16, 0), 1);
        // MM_QUERYITEM, change, MM_SETITEM with the same submenu keeps it.
        send(&l, menu, MM_QUERYITEM, 50, pitem);
        assert_eq!(send(&l, menu, MM_SETITEM, 0, pitem), 1);
        assert_eq!(send(&l, file, MM_QUERYITEMCOUNT, 0, 0), 2);
        // A submenu that is no menu is an error, but only for MIS_SUBMENU.
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 70, 0x7777);
        assert_eq!(send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x100), MIT_ERROR_REPLY);
        put_item(&l, pitem, MIS_TEXT, 70, 0x7777);
        assert_eq!(send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x100), 3);
    }

    /// MM_REMOVEITEM leaves the item's submenu to the program, with its
    /// own submenus, to insert again elsewhere; MM_DELETEITEM destroys it.
    #[test]
    fn a_removed_items_submenu_lives_on() {
        let (l, _, menu) = fixture();
        let pitem = 0x0010_0000;
        let (file, recent) = (new_menu(&l), new_menu(&l));
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 60, recent);
        send(&l, file, MM_INSERTITEM, pitem, pitem + 0x100);
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 50, file);
        send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x100);
        assert_eq!(send(&l, menu, MM_REMOVEITEM, 50, 0), 2);
        assert_eq!(send(&l, file, MM_QUERYITEMCOUNT, 0, 0), 1);
        assert_eq!(submenu_of(&l, file, 60), recent);
        assert_eq!(l.shared.window_mgr.lock_or_recover().get_window(file).unwrap().parent, HWND_OBJECT);
        // Elsewhere: into another submenu.
        let sub = submenu_of(&l, menu, 1);
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 50, file);
        assert_eq!(send(&l, sub, MM_INSERTITEM, pitem, pitem + 0x100), 2);
        assert_eq!(submenu_of(&l, menu, 50), file);
        put_item(&l, pitem, MIS_TEXT, 61, 0);
        send(&l, recent, MM_INSERTITEM, pitem, pitem + 0x100);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 61 | 1 << 16, 0), 0);
        send(&l, menu, MM_DELETEITEM, 50 | 1 << 16, 0);
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.get_window(file).is_none() && wm.get_window(recent).is_none(), "both destroyed");
    }

    /// Two items of one identity: a submenu window cannot tell them apart,
    /// so the second's items stay a copy, and a window stays with the item
    /// that is left. A menu that `root` lies in is copied, too.
    #[test]
    fn submenus_of_like_identities_are_not_mixed_up() {
        let (l, _, menu) = fixture();
        let pitem = 0x0010_0000;
        let insert = |into: u32, style: u16, id: u16, sub: u32| {
            put_item(&l, pitem, style, id, sub);
            assert_ne!(send(&l, into, MM_INSERTITEM, pitem, pitem + 0x100), MIT_ERROR_REPLY);
        };
        let whole = |l: &Loader| l.shared.window_mgr.lock_or_recover().check_invariants().unwrap();
        // `more` holds an item 1 with a submenu, as the menu does.
        let (more, inner) = (new_menu(&l), new_menu(&l));
        insert(inner, MIS_TEXT, 91, 0);
        insert(more, MIS_TEXT | MIS_SUBMENU, 1, inner);
        insert(menu, MIS_TEXT | MIS_SUBMENU, 80, more);
        let count = |m: u32| send(&l, m, MM_QUERYITEMCOUNT, 0, 0);
        assert_eq!((count(more), count(inner)), (1, 1), "its own menu still");
        let file = submenu_of(&l, menu, 1);
        assert_eq!((send(&l, file, MM_ITEMPOSITIONFROMID, 11, 0), count(submenu_of(&l, menu, 80))), (0, 1));
        // The second item 1 goes: the first keeps its window.
        send(&l, menu, MM_REMOVEITEM, 80, 0);
        assert_eq!(submenu_of(&l, menu, 1), file);
        assert_eq!(send(&l, file, MM_ITEMPOSITIONFROMID, 11, 0), 0);
        whole(&l);
        // Another submenu whose items have the identities of the old one's.
        let (old, new) = (new_menu(&l), new_menu(&l));
        for m in [old, new] {
            let deep = new_menu(&l);
            insert(deep, MIS_TEXT, 92, 0);
            insert(m, MIS_TEXT | MIS_SUBMENU, 81, deep);
        }
        let deep = [old, new].map(|m| submenu_of(&l, m, 81));
        insert(menu, MIS_TEXT | MIS_SUBMENU, 80, old);
        put_item(&l, pitem, MIS_TEXT | MIS_SUBMENU, 80, new);
        assert_eq!(send(&l, menu, MM_SETITEM, 0, pitem), 1);
        assert_eq!((submenu_of(&l, menu, 80), submenu_of(&l, menu, 81)), (new, deep[1]));
        assert_eq!((submenu_of(&l, old, 81), count(old)), (deep[0], 1));
        whole(&l);
        // The menu lies in `outer`.
        let outer = new_menu(&l);
        insert(outer, MIS_TEXT, 95, 0);
        let within = l.shared.window_mgr.lock_or_recover().create_window("#Menu".into(), outer, 0);
        insert(within, MIS_TEXT | MIS_SUBMENU, 96, outer);
        assert_eq!((count(outer), count(submenu_of(&l, within, 96))), (1, 1));
        whole(&l);
    }

    /// The selection is the keyboard's, the pointer's, or a shown pop-up
    /// menu's; the items on the way to it are MIA_HILITED with it.
    #[test]
    fn the_selection_is_told_whoever_made_it() {
        use super::super::pm_menubar::{HOVER_ROW_KEY, OPEN_ITEM_KEY};
        let (l, _, menu) = fixture();
        let deep = 1 << 16;
        let sub = submenu_of(&l, menu, 1);
        let set = |k: i32, v: u32| { l.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().control_state.insert(k, v); };
        let lit = |id: u32| send(&l, menu, MM_QUERYITEMATTR, id | deep, MIA_HILITED.into()) != 0;
        set(OPEN_ITEM_KEY, 1);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), 1, "the pull-down the pointer opened");
        assert_eq!(send(&l, sub, MM_QUERYSELITEMID, deep, 0), MIT_NONE as u32, "nothing in it yet");
        set(HOVER_ROW_KEY, 2);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), 12);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, 0, 0), 1);
        assert_eq!(send(&l, sub, MM_QUERYSELITEMID, 0, 0), 12);
        assert_eq!((lit(1), lit(12), lit(11)), (true, true, false));
        // MM_ENDMENUMODE ends the pointer's work too.
        let end = |dismiss: u32| { l.dispatch_builtin_control(menu, MM_ENDMENUMODE, dismiss, 0); };
        end(0);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), 12, "FALSE: the pull-down stays");
        end(1);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), MIT_NONE as u32);
        let wm = || l.shared.window_mgr.lock_or_recover();
        wm().popup_menu_selected(menu, Some(11));
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), 11);
        wm().popup_menu_selected(menu, None);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), MIT_NONE as u32);
        let (tx, rx) = crate::gui::create_gui_channel();
        wm().gui_tx = Some(tx);
        wm().popup_menu_selected(menu, Some(11));
        end(1);
        assert!(matches!(rx.try_iter().next(), Some(crate::gui::GUIMessage::PopupSelect { item: None, .. })), "the GUI closes it");
        wm().popup_menu_closed(menu);
        assert!(!wm().menu_is_popup(menu));
    }

    #[test]
    fn items_are_inserted_and_deleted() {
        let (l, _, menu) = fixture();
        let (pitem, ptext) = (0x0010_0000, 0x0010_0100);
        let mut mi = Vec::new();
        for v in [MIT_END as u16, MIS_TEXT, 0, 30] { mi.extend_from_slice(&v.to_le_bytes()); }
        mi.extend_from_slice(&[0; 8]);
        l.guest_write_bytes(pitem, &mi).unwrap();
        l.guest_write_bytes(ptext, b"~Help\0").unwrap();
        assert_eq!(send(&l, menu, MM_INSERTITEM, pitem, ptext), 2, "appended");
        mi[0..2].copy_from_slice(&0u16.to_le_bytes());
        mi[6..8].copy_from_slice(&31u16.to_le_bytes());
        l.guest_write_bytes(pitem, &mi).unwrap();
        assert_eq!(send(&l, menu, MM_INSERTITEM, pitem, ptext), 0, "at the front");
        assert_eq!(send(&l, menu, MM_ITEMIDFROMPOSITION, 0, 0), 31);
        assert_eq!(send(&l, menu, MM_DELETEITEM, 11 | 1 << 16, 0), 4, "items left on the bar");
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 11 | 1 << 16, 0), MIT_ERROR_REPLY);
        assert_eq!(send(&l, menu, MM_REMOVEITEM, 31, 0), 3);
    }

    #[test]
    fn a_disabled_close_in_the_system_menu_turns_sc_close_away() {
        let (l, frame, _) = fixture();
        let sys = l.shared.window_mgr.lock_or_recover().system_menu_window(frame).expect("made on demand");
        assert_eq!(l.shared.window_mgr.lock_or_recover().system_menu_window(frame), Some(sys), "once");
        assert!(!l.shared.window_mgr.lock_or_recover().close_disabled(frame));
        send(&l, sys, MM_SETITEMATTR, SC_CLOSE | 1 << 16, MIA_DISABLED as u32 | (MIA_DISABLED as u32) << 16);
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.close_disabled(frame));
        assert_eq!(wm.system_menu_attr(frame, SC_CLOSE) & MIA_DISABLED, MIA_DISABLED);
        assert!(!wm.get_window(sys).unwrap().visible);
    }

    /// MM_SETITEM, MM_SETITEMHANDLE (MM_QUERYITEM's hItem), MM_SELECTITEM /
    /// MM_QUERYSELITEMID through the menu mode, MM_QUERYITEMRECT on the
    /// bar and in a pull-down, a conditional cascade's default item.
    /// ADR-0214: a WE program's `MENUITEM` is 20 bytes, its `hItem`
    /// pointer-sized. `MM_SETITEMHANDLE` keeps a pointer past 4 GB or a
    /// value that is no address as given; `MM_QUERYITEM` writes it whole;
    /// `MM_SETITEM` and `MM_INSERTITEM` read all 8 bytes.
    #[test]
    fn a_we_programs_menu_item_handle_is_kept_whole() {
        let (l, _frame, menu) = fixture();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        assert_eq!(l.menuitem_size(), 20);
        let deep = 1 << 16;
        let pitem = 0x0010_0000;
        let handle_at = |at: u32| u64::from_le_bytes(l.guest_read_bytes(at + 12, 8).unwrap().try_into().unwrap());
        for handle in [WE_HIGH_BASE + 0x3000, 0x80_0000_4000u64, 0xFEDC_BA98_7654_3210, 0x1234] {
            assert_eq!(l.with_builtin_message(menu, MM_SETITEMHANDLE, 11, handle, |a, b| send(&l, menu, MM_SETITEMHANDLE, a, b)), Some(1), "{handle:#x}");
            l.guest_write_bytes(pitem, &[0xEE; 24]).unwrap();
            assert_eq!(send(&l, menu, MM_QUERYITEM, 11 | deep, pitem), 1);
            assert_eq!(handle_at(pitem), handle, "whole");
            assert_eq!(l.guest_read_bytes(pitem + 20, 4).unwrap(), [0xEE; 4], "20 bytes written, no more");
        }
        // Only the handle is a value: an id past 32 bits is none.
        assert_eq!(l.with_builtin_message(menu, MM_SETITEMHANDLE, 0xFEDC_BA98_7654_3210, 1, |_, _| ()), None);
        // MM_SETITEM and MM_INSERTITEM: the structure's 8 bytes of hItem.
        let item = |id: u16, handle: u64| {
            let mut mi = Vec::new();
            for v in [MIT_END as u16, MIS_TEXT, 0, id] { mi.extend_from_slice(&v.to_le_bytes()); }
            mi.extend_from_slice(&0u32.to_le_bytes());
            mi.extend_from_slice(&handle.to_le_bytes());
            mi
        };
        l.guest_write_bytes(pitem, &item(12, 0x80_0000_5000)).unwrap();
        assert_eq!(send(&l, menu, MM_SETITEM, deep, pitem), 1);
        assert_eq!(send(&l, menu, MM_QUERYITEM, 12 | deep, pitem + 0x100), 1);
        assert_eq!(handle_at(pitem + 0x100), 0x80_0000_5000);
        l.guest_write_bytes(pitem, &item(77, 0xFEDC_BA98_0000_0001)).unwrap();
        l.guest_write_bytes(pitem + 0x40, b"New\0").unwrap();
        assert_ne!(send(&l, menu, MM_INSERTITEM, pitem, pitem + 0x40), MIT_ERROR_REPLY);
        assert_eq!(send(&l, menu, MM_QUERYITEM, 77, pitem + 0x100), 1);
        assert_eq!(handle_at(pitem + 0x100), 0xFEDC_BA98_0000_0001);
    }

    #[test]
    fn set_select_rect_and_default_items() {
        let (l, _frame, menu) = fixture();
        let deep = 1 << 16;
        let pitem = 0x0010_0000;
        let read = |at: u32, n: usize| l.guest_read_bytes(at, n).unwrap();
        // MM_SETITEMHANDLE, read back by MM_QUERYITEM.
        assert_eq!(send(&l, menu, MM_SETITEMHANDLE, 11, 0x1234), 1);
        assert_eq!(send(&l, menu, MM_QUERYITEM, 11 | deep, pitem), 1);
        assert_eq!(u32::from_le_bytes(read(pitem + 12, 4).try_into().unwrap()), 0x1234);
        assert_eq!(send(&l, menu, MM_SETITEMHANDLE, 99, 1), 0, "no such item");
        // MM_SETITEM: style, attributes and handle; position and text stay.
        let mut mi = Vec::new();
        for v in [7u16, MIS_TEXT | MIS_BREAK, MIA_CHECKED, 12] { mi.extend_from_slice(&v.to_le_bytes()); }
        mi.extend_from_slice(&0u32.to_le_bytes());
        mi.extend_from_slice(&0x55u32.to_le_bytes());
        l.guest_write_bytes(pitem, &mi).unwrap();
        assert_eq!(send(&l, menu, MM_SETITEM, deep, pitem), 1);
        assert_eq!(send(&l, menu, MM_SETITEM, 0, pitem), 0, "not on the bar itself");
        assert_eq!(send(&l, menu, MM_QUERYITEMATTR, 12 | deep, MIA_CHECKED as u32), MIA_CHECKED as u32);
        assert_eq!(send(&l, menu, MM_ITEMPOSITIONFROMID, 12 | deep, 0), 1, "its place");
        assert_eq!(send(&l, menu, MM_QUERYITEMTEXTLENGTH, 12, 0), 8, "its text");
        // One its owner draws has a text when it says so.
        for (style, length) in [(MIS_TEXT | MIS_OWNERDRAW, 8), (MIS_OWNERDRAW, 0), (MIS_TEXT, 8)] {
            mi[2..4].copy_from_slice(&style.to_le_bytes());
            l.guest_write_bytes(pitem, &mi).unwrap();
            assert_eq!(send(&l, menu, MM_SETITEM, deep, pitem), 1);
            assert_eq!(send(&l, menu, MM_QUERYITEMTEXTLENGTH, 12, 0), length, "style {style:#x}");
        }
        // MM_SELECTITEM / MM_QUERYSELITEMID.
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, 0, 0), MIT_NONE as u32, "nothing selected");
        assert_eq!(send(&l, menu, MM_SELECTITEM, 12 | deep, 0), 1);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, deep, 0), 12, "the row");
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, 0, 0), 1, "its bar item");
        assert_eq!(send(&l, menu, MM_SELECTITEM, 99, 0), 0, "no such item");
        assert_eq!(send(&l, menu, MM_SELECTITEM, MIT_NONE as u16 as u32, 0), 1);
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, 0, 0), MIT_NONE as u32);
        assert_eq!(send(&l, menu, MM_SELECTITEM, 2, 1 << 16), 1, "chosen: dismissed");
        assert_eq!(send(&l, menu, MM_QUERYSELITEMID, 0, 0), MIT_NONE as u32);
        // MM_QUERYITEMRECT: a bar's items side by side, a pull-down's rows below.
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(menu).unwrap();
            (w.style, w.cy) = (MS_ACTIONBAR, menu_bar_height() as i32);
        }
        let rect = |id: u32| -> Option<[i32; 4]> {
            (send(&l, menu, MM_QUERYITEMRECT, id, pitem) == 1)
                .then(|| std::array::from_fn(|k| i32::from_le_bytes(read(pitem + 4 * k as u32, 4).try_into().unwrap())))
        };
        let first = rect(1).expect("bar item 1");
        let second = rect(2).expect("bar item 2");
        assert_eq!((first[0], first[1], first[3]), (MENU_BAR_ITEM_INSET, 0, menu_bar_height() as i32));
        assert_eq!(second[0], first[2], "side by side");
        let row = rect(12 | deep).expect("a pull-down row");
        assert_eq!((row[0], row[2] - row[0], row[3]), (first[0], MENU_DROPDOWN_W, -MENU_DROPDOWN_ITEM_H), "the second row");
        assert_eq!(rect(12), None, "not on the bar");
        // The default item: only in a conditional cascade menu.
        assert_eq!(send(&l, menu, MM_SETDEFAULTITEMID, 2, 0), 0);
        assert_eq!(send(&l, menu, MM_QUERYDEFAULTITEMID, 0, 0), 0);
        l.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().style = MS_CONDITIONALCASCADE;
        assert_eq!(send(&l, menu, MM_SETDEFAULTITEMID, 2, 0), 1);
        assert_eq!(send(&l, menu, MM_QUERYDEFAULTITEMID, 0, 0), 2);
        assert_eq!(send(&l, menu, MM_SETDEFAULTITEMID, 99, 0), 0, "no such item");
        // Its key is none of the menu mode's (an open cascade kept it).
        assert!(!super::super::pm_menubar::CASCADE_KEYS.contains(&DEFAULT_ITEM_KEY)
                && ![super::super::pm_menubar::OPEN_ITEM_KEY, super::super::pm_menubar::MENU_MODE_KEY,
                     super::super::pm_menubar::HOVER_ROW_KEY].contains(&DEFAULT_ITEM_KEY));
    }

    /// A cascade below a pull-down: MM_QUERYITEMRECT gives its rows where
    /// the cascade opens; a conditional cascade's row chooses its default
    /// (Enter, the mnemonic), Right still opens it.
    #[test]
    fn cascades_rects_and_conditional_defaults() {
        use super::super::pm_menubar::{conditional_key, MenuItemRef, MenuKey, MenuMode, Path};
        let (l, frame, menu) = fixture();
        let deep = 1 << 16;
        let pitem = 0x0010_0000;
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let f = wm.get_window_mut(frame).unwrap();
            (f.cx, f.cy) = (640, 480);
            let w = wm.get_window_mut(menu).unwrap();
            (w.style, w.y, w.cx, w.cy) = (MS_ACTIONBAR, 440, 640, menu_bar_height() as i32);
            w.menu_items[0].children[1] = item(12, 0, vec![item(121, 0, vec![]), item(122, 0, vec![])]);
        }
        let rect = |id: u32| -> Option<[i32; 4]> {
            (send(&l, menu, MM_QUERYITEMRECT, id, pitem) == 1).then(|| std::array::from_fn(|k| {
                i32::from_le_bytes(l.guest_read_bytes(pitem + 4 * k as u32, 4).unwrap().try_into().unwrap())
            }))
        };
        let row = rect(12 | deep).expect("the pull-down row");
        let first = rect(121 | deep).expect("the cascade's first row");
        let second = rect(122 | deep).expect("its second row");
        assert_eq!(first[0], row[0] + MENU_DROPDOWN_W - super::super::pm_menubar::CASCADE_OVERLAP, "to the right, overlapping");
        assert_eq!(first[3], row[3], "level with its row");
        assert_eq!((second[3], second[2] - second[0]), (first[1], MENU_DROPDOWN_W), "the next row below");
        // Conditional cascades: the default may sit in a cascade.
        assert_eq!(send(&l, menu, MM_SETDEFAULTITEMID, 122, 0), 0, "not a conditional cascade");
        l.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().style |= MS_CONDITIONALCASCADE;
        assert_eq!(send(&l, menu, MM_SETDEFAULTITEMID, 122, 0), 1);
        let (items, style, default) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(menu).unwrap();
            (w.menu_items.clone(), w.style, w.control_state.get(&DEFAULT_ITEM_KEY).copied())
        };
        let choice = |r: &MenuItem| conditional_choice(style, default, r);
        let on_row = MenuMode { item: 0, row: Some(1), sub: Path::EMPTY };
        let chose = Some(MenuKey::Choose(MenuItemRef { id: 122, style: MIS_TEXT }));
        assert_eq!(conditional_key(&items, on_row, VK_ENTER, None, choice), chose, "Enter chooses the default");
        assert_eq!(conditional_key(&items, MenuMode { row: Some(0), ..on_row }, 0, Some('i'), choice), None, "item 11's mnemonic: not a cascade");
        assert_eq!(conditional_key(&items, on_row, VK_RIGHT, None, choice), None, "Right opens it");
        assert_eq!(conditional_choice(0, default, &items[0].children[1]), None, "no MS_CONDITIONALCASCADE");
        let mut disabled = items[0].children[1].clone();
        disabled.children[1].attr = MIA_DISABLED;
        assert_eq!(conditional_choice(style, default, &disabled), None, "a disabled default");
    }

    /// The default of a conditional cascade menu is drawn with a check
    /// mark; the menu's own items keep their attributes.
    #[test]
    fn a_conditional_default_is_drawn_marked() {
        let mut items = bar();
        items[0].children[1] = item(12, 0, vec![item(121, 0, vec![]), item(122, 0, vec![])]);
        let marked = with_default_mark(&items, MS_CONDITIONALCASCADE, Some(122)).expect("marked");
        assert_eq!(marked[0].children[1].children[1].attr & MIA_CHECKED, MIA_CHECKED);
        assert_eq!(marked[0].children[1].children[0].attr & MIA_CHECKED, 0, "only the default");
        assert_eq!(items[0].children[1].children[1].attr & MIA_CHECKED, 0, "the menu's items unchanged");
        assert!(with_default_mark(&items, 0, Some(122)).is_none(), "not a conditional cascade");
        assert!(with_default_mark(&items, MS_CONDITIONALCASCADE, None).is_none(), "no default");
        assert!(with_default_mark(&items, MS_CONDITIONALCASCADE, Some(999)).is_none(), "no such item");
    }
}
