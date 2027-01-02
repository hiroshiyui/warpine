// SPDX-License-Identifier: GPL-3.0-or-later

//! Keyboard menu mode of a frame's menu bar (`FID_MENU`).
//!
//! F10 is a system accelerator for `WM_SYSCOMMAND(SC_APPMENU)`, which the
//! frame's default processing answers by starting menu mode on its menu bar
//! (PM Reference: `SC_APPMENU` "sends MM_STARTMENUMODE to the FID_MENU
//! control"); a guest may also send `MM_STARTMENUMODE` itself. Pressing and
//! releasing Alt with no other key in between does the same.
//!
//! In menu mode the keyboard belongs to the menu: keystrokes for the frame
//! are taken out of the queue where accelerators are translated
//! ([`Loader::menu_mode_message`]) and drive the menu instead (delivered as
//! `WM_NULL`). Left / Right move along the bar; Down or Enter drops the
//! highlighted item's pull-down; Up / Down / Home / End move in it; Enter
//! chooses; a mnemonic letter chooses its item; Esc closes the pull-down,
//! then leaves; F10, Alt or a click elsewhere leaves. A chosen item is
//! posted to the client as `WM_COMMAND` (`WM_SYSCOMMAND` for
//! `MIS_SYSCOMMAND`, `WM_HELP` for `MIS_HELP`) with
//! `MPFROM2SHORT(CMDSRC_MENU, FALSE)`.
//!
//! TODO(unverified): PM documents the keys in its user guides only loosely.
//! Which items the arrows skip (separators, disabled items), that F10 only
//! highlights the first item without dropping its pull-down, and that the
//! Alt key's release is what starts menu mode are Warpine's choices.
//!
//! The client hears what the menu does (PM Reference: the menu control
//! "sends" these to its owner, and a frame passes `FID_MENU`'s to
//! `FID_CLIENT`), from the mouse as from the keyboard, as owner calls
//! (`pm_owner.rs`): `WM_INITMENU(FID_MENU, menu)` when menu mode starts and
//! `WM_INITMENU(item, menu)` before a pull-down drops, so the client can
//! change its items first; `WM_MENUSELECT(MPFROM2SHORT(item, FALSE), menu)`
//! when the highlight moves to an item, and with TRUE when one is chosen —
//! the command is posted only when the client returns TRUE, which
//! `WinDefWindowProc` does; `WM_MENUEND(FID_MENU, menu)` when menu mode
//! ends. An `MIS_OWNERDRAW` item gets `WM_DRAWITEM` again when the
//! keyboard highlight comes to it or leaves it, with `MIA_HILITED` in
//! `fsAttribute` and the opposite in `fsAttributeOld`. Choosing an
//! `MIA_NODISMISS` item, by key or click, leaves the menu open ([`keeps_open`]).
//! The pointer over an open pull-down highlights the row under it, with the
//! same `WM_DRAWITEM` / `WM_MENUSELECT` calls ([`Loader::mouse_menu_hover`],
//! `HOVER_ROW_KEY`).
//! TODO(unverified):
//! which identity `WM_INITMENU` / `WM_MENUEND` carry for the bar and its
//! pull-downs, and that pull-downs, which are not windows in Warpine, give
//! the menu bar's handle.
//!
//! State: the open pull-down stays where the mouse code keeps it
//! (`control_state[-1]`, 1-based); the keyboard state is in
//! `control_state[-2]` ([`MenuMode::encode`]), which the renderer draws.

use super::constants::*;
use super::menu_layout::{bar_layout, in_next_column, pulldown_layout};
use super::pm_owner::{OwnerCall, OwnerCallKind, OwnerSetup};
use super::pm_types::{MenuItem, OS2Message, WindowManager};
use super::{Loader, MutexExt};

/// The keys of a window's `control_state`, Warpine's private state of a
/// menu or title bar, go down from here.
pub const PRIVATE_KEY_BASE: i32 = -0x1000;

/// `control_state` key of the open pull-down (1-based item, 0 = none).
pub const OPEN_ITEM_KEY: i32 = PRIVATE_KEY_BASE - 1;
/// `control_state` key of the keyboard menu mode ([`MenuMode::encode`]).
pub const MENU_MODE_KEY: i32 = PRIVATE_KEY_BASE - 2;

/// `control_state` key of the open cascade ([`Cascade::encode`]): the
/// first level; deeper levels in [`CASCADE_KEYS`].
pub const CASCADE_KEY: i32 = PRIVATE_KEY_BASE - 3;
/// Cascade levels below a pull-down (TODO(unverified): PM's limit, if any;
/// Warpine's own).
pub const MAX_CASCADE_DEPTH: usize = 3;
/// `control_state` keys of the open cascades, level by level: level `k + 1`
/// opens from a row of level `k` (level 0 is the pull-down).
pub const CASCADE_KEYS: [i32; MAX_CASCADE_DEPTH] = [CASCADE_KEY, PRIVATE_KEY_BASE - 5, PRIVATE_KEY_BASE - 6];

/// The open cascades of a menu, from the pull-down down.
pub fn cascade_chain(state: &std::collections::HashMap<i32, u32>) -> Vec<Cascade> {
    CASCADE_KEYS.iter().map_while(|k| state.get(k).copied().and_then(Cascade::decode)).collect()
}

/// Store `chain` as a menu's open cascades.
pub fn set_cascade_chain(state: &mut std::collections::HashMap<i32, u32>, chain: &[Cascade]) {
    for (i, k) in CASCADE_KEYS.iter().enumerate() {
        match chain.get(i) {
            Some(c) => { state.insert(*k, c.encode()); }
            None => { state.remove(k); }
        }
    }
}

/// The menu at depth `depth` of `pulldown` along `chain` (0: the
/// pull-down itself; `k`: the cascade `chain[k - 1]` opens).
pub fn menu_at<'a>(pulldown: &'a MenuItem, chain: &[Cascade], depth: usize) -> Option<&'a MenuItem> {
    let mut m = pulldown;
    for c in chain.iter().take(depth) {
        m = m.children.get(c.row)?;
    }
    (depth <= chain.len()).then_some(m)
}

/// Where each open cascade of `chain` lies: its top-left corner, frame
/// pels from the top-left (y down), and its menu; the pull-down's corner
/// is `at` in a frame `frame` (width, height).
pub fn cascade_places<'a>(pulldown: &'a MenuItem, chain: &[Cascade], at: (i32, i32), frame: (i32, i32),
                          face: crate::gui::font::FontSpec) -> Vec<((i32, i32), &'a MenuItem)> {
    let mut out = Vec::new();
    let (mut parent, mut corner) = (pulldown, at);
    for c in chain {
        let Some(sub) = parent.children.get(c.row) else { break };
        let (dx, dy) = cascade_offset(corner, parent, c.row, frame, face);
        corner = (corner.0 + dx, corner.1 + dy);
        out.push((corner, sub));
        parent = sub;
    }
    out
}

/// The highlighted rows of the keyboard's open cascades, level by level
/// (at most [`MAX_CASCADE_DEPTH`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Path {
    rows: [u16; MAX_CASCADE_DEPTH],
    len: u8,
}

impl Path {
    pub const EMPTY: Path = Path { rows: [0; MAX_CASCADE_DEPTH], len: 0 };

    pub fn of(rows: &[usize]) -> Path {
        let mut p = Path::EMPTY;
        for &r in rows.iter().take(MAX_CASCADE_DEPTH) { p = p.pushed(r); }
        p
    }

    pub fn len(self) -> usize { self.len as usize }
    pub fn is_empty(self) -> bool { self.len == 0 }
    pub fn rows(&self) -> Vec<usize> { self.rows[..self.len()].iter().map(|&r| r as usize).collect() }
    pub fn last(self) -> Option<usize> { self.len().checked_sub(1).map(|i| self.rows[i] as usize) }

    /// With `row` added as the deepest level (unchanged when full).
    pub fn pushed(mut self, row: usize) -> Path {
        if self.len() < MAX_CASCADE_DEPTH { self.rows[self.len()] = row as u16; self.len += 1; }
        self
    }

    /// Without its deepest level.
    pub fn popped(mut self) -> Path {
        if self.len > 0 { self.len -= 1; self.rows[self.len()] = 0; }
        self
    }

    /// With its deepest level's row `row`.
    pub fn with_last(mut self, row: usize) -> Path {
        if self.len > 0 { self.rows[self.len() - 1] = row as u16; }
        self
    }
}
/// `control_state` key of the pull-down row the pointer highlights
/// (1-based; [`Loader::mouse_menu_hover`]).
pub const HOVER_ROW_KEY: i32 = PRIVATE_KEY_BASE - 4;
/// `control_state` key of the bar item (its identity and one) the owner
/// last drew as lit, for `MIS_OWNERDRAW` ones.
const LIT_ITEM_KEY: i32 = PRIVATE_KEY_BASE - 9;

/// How far a cascade overlaps the pull-down it opens from (pels).
pub const CASCADE_OVERLAP: i32 = 2;

/// Keyboard menu mode: the highlighted bar item; while its pull-down is
/// dropped, the highlighted row; while that row's cascade is open, the
/// highlighted row in it, and so on down the open cascades (`sub`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuMode {
    pub item: usize,
    pub row: Option<usize>,
    pub sub: Path,
}

impl MenuMode {
    /// The open cascades this mode shows: the first opens from `row`, each
    /// next one from the row highlighted in the one before.
    pub fn chain(self) -> Vec<Cascade> {
        let Some(row) = self.row else { return Vec::new() };
        let rows = self.sub.rows();
        rows.iter().enumerate().map(|(k, &h)| Cascade { row: if k == 0 { row } else { rows[k - 1] }, hilite: Some(h) })
            .collect()
    }

    /// The mode stored as `v` ([`MenuMode::encode`]) with the cascades
    /// `chain` holds.
    pub fn with_chain(self, chain: &[Cascade]) -> MenuMode {
        let n = self.sub.len().min(chain.len());
        let rows: Vec<usize> = chain[..n].iter().map_while(|c| c.hilite).collect();
        MenuMode { sub: Path::of(&rows), ..self }
    }
}

/// Bits of each 1-based field of [`MenuMode::encode`].
const ITEM_BITS: u32 = 13;
const ROW_BITS: u32 = 13;
// Every item of the largest menu, and the cascades above them.
const _: () = assert!(super::pm_menuitems::MAX_MENU_ITEMS < 1 << ITEM_BITS && MAX_CASCADE_DEPTH < 1 << (32 - ITEM_BITS - ROW_BITS));

impl MenuMode {
    /// As stored: the 1-based item in the low 13 bits, the 1-based row (0 =
    /// no pull-down) in the next 13, the number of open cascades above
    /// them; 0 = not in menu mode. The cascades' rows are in the cascade
    /// keys ([`MenuMode::chain`], [`MenuMode::with_chain`]).
    pub fn encode(self) -> u32 {
        let field = |v: Option<usize>, bits: u32| v.map_or(0, |v| (v as u32 + 1) & ((1 << bits) - 1));
        field(Some(self.item), ITEM_BITS) | field(self.row, ROW_BITS) << ITEM_BITS
            | (self.sub.len() as u32) << (ITEM_BITS + ROW_BITS)
    }

    /// The mode stored as `v`, its cascade rows still 0 ([`MenuMode::with_chain`]).
    pub fn decode(v: u32) -> Option<MenuMode> {
        let field = |shift: u32, bits: u32| ((v >> shift) & ((1 << bits) - 1)).checked_sub(1).map(|x| x as usize);
        let item = field(0, ITEM_BITS)?;
        let depth = ((v >> (ITEM_BITS + ROW_BITS)) as usize).min(MAX_CASCADE_DEPTH);
        Some(MenuMode { item, row: field(ITEM_BITS, ROW_BITS), sub: Path::of(&vec![0; depth]) })
    }
}

/// An open cascade: the pull-down row it opens from and its highlighted
/// row, if any (keyboard menu mode highlights one, a click none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cascade {
    pub row: usize,
    pub hilite: Option<usize>,
}

impl Cascade {
    /// As stored: the 1-based row in the low word, the 1-based highlighted
    /// row (0 = none) in the high word; 0 = no cascade.
    pub fn encode(self) -> u32 {
        (self.row as u32 + 1) & 0xFFFF | (self.hilite.map_or(0, |h| h as u32 + 1) & 0xFFFF) << 16
    }

    pub fn decode(v: u32) -> Option<Cascade> {
        let row = (v & 0xFFFF).checked_sub(1)? as usize;
        Some(Cascade { row, hilite: (v >> 16).checked_sub(1).map(|h| h as usize) })
    }
}

/// Where the cascade of `parent`'s row `row` goes, from the pull-down's
/// top-left corner `at` in its frame (pels, y down) in a frame `frame`
/// (width, height): `(dx, dy)` from that corner. It opens to the right of
/// the pull-down, overlapping it by [`CASCADE_OVERLAP`], or to its left
/// when the frame has no room on the right, level with its row, moved up
/// when it would leave the frame at the bottom (never above the
/// pull-down's top): the frame takes the clicks on it. The pull-downs are
/// as wide as their items in `face` (`pulldown_w`). TODO(unverified): where PM puts a cascade.
pub fn cascade_offset(at: (i32, i32), parent: &MenuItem, row: usize, frame: (i32, i32),
                      face: crate::gui::font::FontSpec) -> (i32, i32) {
    let Some(sub) = parent.children.get(row) else { return (0, 0) };
    let (from, sub) = (pulldown_layout(parent, face), pulldown_layout(sub, face));
    let item = from.items.get(row).copied().unwrap_or(crate::gui::damage::Rect::EMPTY);
    let sub_w = sub.w;
    // Beside the row's own column.
    let (right, left) = (item.x1 - CASCADE_OVERLAP, sub_w - CASCADE_OVERLAP - item.x0);
    let dx = if at.0 + right + sub_w <= frame.0 || at.0 < left { right } else { -left };
    let dy = at.1.saturating_add(item.y0).min(frame.1 - sub.h).max(at.1) - at.1;
    (dx, dy)
}

/// Flag of [`draw_state`]: the bar item is highlighted, its pull-down not
/// dropped.
const DRAW_BAR_ONLY: u32 = 0x8000_0000;

/// What the renderer draws of a menu bar, from its open pull-down `open`
/// (`control_state[-1]`) and its keyboard menu mode `mode` (`[-2]`): the
/// highlighted item (1-based) in the low word, the highlighted row
/// (1-based) above it, and [`DRAW_BAR_ONLY`] when no pull-down shows.
/// Without keyboard menu mode, the row the pointer highlights in the open
/// pull-down (`hover`, 1-based, 0 for none) is drawn highlighted.
pub fn draw_state(open: u32, mode: u32, hover: u32) -> u32 {
    match MenuMode::decode(mode) {
        Some(MenuMode { item, row: None, .. }) => (item as u32 + 1) & 0xFFFF | DRAW_BAR_ONLY,
        Some(MenuMode { row: Some(r), .. }) => open & 0xFFFF | ((r as u32 + 1) & 0x7FFF) << 16,
        None if open != 0 => open & 0xFFFF | (hover & 0x7FFF) << 16,
        None => 0,
    }
}

/// The highlighted bar item of a [`draw_state`] (0-based).
pub fn drawn_item(state: u32) -> Option<usize> {
    (state & 0xFFFF).checked_sub(1).map(|i| i as usize)
}

/// The bar item whose pull-down shows (0-based).
pub fn drawn_pulldown(state: u32) -> Option<usize> {
    drawn_item(state).filter(|_| state & DRAW_BAR_ONLY == 0)
}

/// The highlighted pull-down row (0-based).
pub fn drawn_row(state: u32) -> Option<usize> {
    ((state >> 16) & 0x7FFF).checked_sub(1).map(|r| r as usize)
}

/// What a key does in menu mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKey {
    /// Stay in menu mode, in this state.
    Stay(MenuMode),
    /// The same, in another column of the same menu: not past an end of
    /// the bar.
    Beside(MenuMode),
    /// Leave menu mode.
    Leave,
    /// Leave menu mode, choosing this item.
    Choose(MenuItemRef),
}

/// A chosen item: its id and style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuItemRef {
    pub id: u16,
    pub style: u16,
}

/// Whether choosing item `id` of `items` (or their pull-downs and
/// cascades) leaves its menu open: `MIA_NODISMISS` (PM Reference, menu
/// item attributes: the menu is not dismissed when the item is selected).
pub fn keeps_open(items: &[MenuItem], id: u16) -> bool {
    items.iter().any(|i| (i.id == id && !i.has_submenu() && i.attr & MIA_NODISMISS != 0)
                         || keeps_open(&i.children, id))
}

/// Whether the cursor stops at `item`: not at a menu's buttons
/// (`MIS_BUTTONSEPARATOR`), which the pointer and their own key choose.
fn cursor_stops(item: &MenuItem) -> bool {
    selectable(item) && item.style & MIS_BUTTONSEPARATOR == 0
}

pub(super) fn selectable(item: &MenuItem) -> bool {
    item.style & (MIS_SEPARATOR | MIS_STATIC) == 0 && item.attr & MIA_DISABLED == 0
}

/// The row highlighted first in the open submenu of `item`: the first that
/// can be chosen, or the top one when none can (yet: it may be filled as it
/// opens). `None` for a command.
fn first_row(item: &MenuItem) -> Option<usize> {
    item.has_submenu().then(|| first_selectable(&item.children).unwrap_or(0))
}

/// The selectable item after (`step` 1) or before (`step` -1) `from` in
/// `items`, wrapping round; `from` itself if no other is.
fn step_in(items: &[MenuItem], from: usize, step: isize) -> usize {
    let n = items.len() as isize;
    (1..=n).map(|k| (from as isize + step * k).rem_euclid(n) as usize)
        .find(|&i| cursor_stops(&items[i]))
        .unwrap_or(from)
}

fn first_selectable(items: &[MenuItem]) -> Option<usize> {
    items.iter().position(cursor_stops)
}

fn last_selectable(items: &[MenuItem]) -> Option<usize> {
    items.iter().rposition(cursor_stops)
}

fn mnemonic_of(items: &[MenuItem], ch: char) -> Option<usize> {
    items.iter().position(|i| selectable(i)
        && super::pm_dialog::mnemonic(&i.text).is_some_and(|m| m.eq_ignore_ascii_case(&ch)))
}

/// Enter on bar item `item`: drop its pull-down at its first row, or choose
/// it when it has none.
fn enter_item(items: &[MenuItem], item: usize) -> MenuKey {
    let it = &items[item];
    match first_row(it) {
        None => MenuKey::Choose(MenuItemRef { id: it.id, style: it.style }),
        row => MenuKey::Stay(MenuMode { item, row, sub: Path::EMPTY }),
    }
}

/// The mode a menu bar of `items` is entered in by the arrow keys: at its
/// last item when they came from the end (`last`), else at its first, with
/// its pull-down open when `dropped`.
pub(super) fn ended_mode(items: &[MenuItem], last: bool, dropped: bool) -> Option<MenuMode> {
    let item = if last { last_selectable(items) } else { first_selectable(items) }?;
    Some(MenuMode { item, row: first_row(&items[item]).filter(|_| dropped), sub: Path::EMPTY })
}

/// The effect of virtual key `vk` (0 for a character) or character `ch`
/// pressed in menu mode `mode` on the menu bar `items`.
pub fn menu_key(items: &[MenuItem], mode: MenuMode, vk: u32, ch: Option<char>) -> MenuKey {
    let Some(bar) = items.get(mode.item) else { return MenuKey::Leave };
    // Moving along the bar keeps a dropped pull-down dropped.
    let along = |step| {
        let item = step_in(items, mode.item, step);
        match mode.row {
            Some(_) => MenuKey::Stay(MenuMode { item, row: first_row(&items[item]), sub: Path::EMPTY }),
            None => MenuKey::Stay(MenuMode { item, row: None, sub: Path::EMPTY }),
        }
    };
    if let (Some(row), false) = (mode.row, mode.sub.is_empty()) {
        return cascade_key(bar, mode, row, vk, ch, along);
    }
    // A row with a cascade opens it (Right, Enter, its mnemonic).
    let open = |row: usize| MenuKey::Stay(MenuMode {
        row: Some(row), sub: first_row(&bar.children[row]).map_or(Path::EMPTY, |f| Path::of(&[f])), ..mode
    });
    let has_cascade = |row: usize| bar.children.get(row).is_some_and(|c| c.has_submenu() && selectable(c));
    match (mode.row, vk) {
        (_, VK_F10) => MenuKey::Leave,
        (Some(row), VK_RIGHT) if has_cascade(row) => open(row),
        // Right and Left go from column to column first.
        (Some(row), VK_LEFT | VK_RIGHT) if let Some(row) = in_next_column(&bar.children, row, vk == VK_LEFT, cursor_stops) =>
            MenuKey::Beside(MenuMode { row: Some(row), ..mode }),
        (_, VK_LEFT) => along(-1),
        (_, VK_RIGHT) => along(1),
        (None, VK_ESC) => MenuKey::Leave,
        (None, VK_DOWN | VK_ENTER | VK_NEWLINE) => enter_item(items, mode.item),
        (Some(_), VK_ESC) => MenuKey::Stay(MenuMode { row: None, ..mode }),
        (Some(row), VK_DOWN | VK_UP) => {
            let row = step_in(&bar.children, row, if vk == VK_DOWN { 1 } else { -1 });
            MenuKey::Stay(MenuMode { row: Some(row), ..mode })
        }
        (Some(_), VK_HOME) => MenuKey::Stay(MenuMode { row: first_selectable(&bar.children), ..mode }),
        (Some(_), VK_END) => MenuKey::Stay(MenuMode {
            row: last_selectable(&bar.children).or(mode.row), ..mode
        }),
        (Some(row), VK_ENTER | VK_NEWLINE) if has_cascade(row) => open(row),
        (Some(row), VK_ENTER | VK_NEWLINE) => match bar.children.get(row) {
            Some(c) if selectable(c) => MenuKey::Choose(MenuItemRef { id: c.id, style: c.style }),
            _ => MenuKey::Stay(mode),
        },
        _ => {
            let Some(ch) = ch else { return MenuKey::Stay(mode) };
            match mode.row {
                None => mnemonic_of(items, ch).map_or(MenuKey::Stay(mode), |i| enter_item(items, i)),
                Some(_) => mnemonic_of(&bar.children, ch).map_or(MenuKey::Stay(mode), |r| {
                    let c = &bar.children[r];
                    if has_cascade(r) { open(r) } else { MenuKey::Choose(MenuItemRef { id: c.id, style: c.style }) }
                }),
            }
        }
    }
}

/// A key in the deepest open cascade of pull-down row `row` (`mode.sub`
/// its highlighted rows): Up / Down / Home / End move in it; Right or Enter
/// on a row with a submenu opens it one level deeper (up to
/// [`MAX_CASCADE_DEPTH`]); Enter or a mnemonic chooses; Left or Esc closes
/// it; Right elsewhere moves on along the bar (`along`).
fn cascade_key(bar: &MenuItem, mode: MenuMode, row: usize, vk: u32, ch: Option<char>,
               along: impl Fn(isize) -> MenuKey) -> MenuKey {
    let close = MenuKey::Stay(MenuMode { sub: mode.sub.popped(), ..mode });
    let (Some(sub), Some(pulldown_row)) = (mode.sub.last(), bar.children.get(row)) else { return close };
    let rows = mode.sub.rows();
    // The cascade the deepest highlight lies in.
    let mut menu = pulldown_row;
    for &r in &rows[..rows.len() - 1] {
        match menu.children.get(r) { Some(m) => menu = m, None => return close }
    }
    let items = &menu.children;
    let stay = |s: usize| MenuKey::Stay(MenuMode { sub: mode.sub.with_last(s), ..mode });
    let can_open = |i: usize| mode.sub.len() < MAX_CASCADE_DEPTH
        && items.get(i).is_some_and(|c| c.has_submenu() && selectable(c));
    let open = |i: usize| MenuKey::Stay(MenuMode {
        sub: match first_row(&items[i]) {
            Some(f) => mode.sub.with_last(i).pushed(f),
            None => mode.sub.with_last(i),
        }, ..mode
    });
    let choose = |i: usize| match items.get(i) {
        _ if can_open(i) => open(i),
        Some(c) if selectable(c) && !c.has_submenu() => MenuKey::Choose(MenuItemRef { id: c.id, style: c.style }),
        _ => stay(sub),
    };
    match vk {
        VK_F10 => MenuKey::Leave,
        VK_RIGHT if can_open(sub) => open(sub),
        VK_LEFT | VK_RIGHT if let Some(s) = in_next_column(items, sub, vk == VK_LEFT, cursor_stops) =>
            MenuKey::Beside(MenuMode { sub: mode.sub.with_last(s), ..mode }),
        VK_LEFT | VK_ESC => close,
        VK_RIGHT => along(1),
        VK_DOWN | VK_UP => stay(step_in(items, sub, if vk == VK_DOWN { 1 } else { -1 })),
        VK_HOME => stay(first_selectable(items).unwrap_or(sub)),
        VK_END => stay(last_selectable(items).unwrap_or(sub)),
        VK_ENTER | VK_NEWLINE => choose(sub),
        _ => match ch.and_then(|ch| mnemonic_of(items, ch)) {
            Some(i) => choose(i),
            None => stay(sub),
        },
    }
}

/// Enter or a mnemonic on a pull-down row whose conditional cascade has a
/// default (`choice`): that item is chosen instead of the cascade opening;
/// Right still opens it. `None`: [`menu_key`] decides.
pub fn conditional_key(items: &[MenuItem], mode: MenuMode, vk: u32, ch: Option<char>,
                       choice: impl Fn(&MenuItem) -> Option<MenuItemRef>) -> Option<MenuKey> {
    let (Some(row), true) = (mode.row, mode.sub.is_empty()) else { return None };
    let bar = items.get(mode.item)?;
    let target = match (vk, ch) {
        (VK_ENTER | VK_NEWLINE, _) => row,
        (_, Some(ch)) => mnemonic_of(&bar.children, ch)?,
        _ => return None,
    };
    bar.children.get(target).and_then(choice).map(MenuKey::Choose)
}

/// The message a chosen menu item posts to the client: `(msg, mp1, mp2)`.
pub fn chosen_message(item: MenuItemRef) -> (u32, u32, u32) {
    let msg = if item.style & MIS_SYSCOMMAND != 0 {
        WM_SYSCOMMAND
    } else if item.style & MIS_HELP != 0 {
        WM_HELP
    } else {
        WM_COMMAND
    };
    (msg, item.id as u32, super::pm_dialog::command_mp2(CMDSRC_MENU, false))
}

/// The item the keyboard highlights in `mode`: the row of the dropped
/// pull-down, else the bar item.
fn highlighted(items: &[MenuItem], mode: MenuMode) -> Option<&MenuItem> {
    let bar = items.get(mode.item)?;
    let Some(r) = mode.row else { return Some(bar) };
    let mut item = bar.children.get(r)?;
    for s in mode.sub.rows() {
        item = item.children.get(s)?;
    }
    Some(item)
}

/// The owner calls the pull-down of `parent` makes when it drops: its
/// `MIS_OWNERDRAW` items are measured (`WM_MEASUREITEM`) the first time,
/// then drawn (`WM_DRAWITEM`).
pub fn pulldown_owner_calls(parent: &MenuItem) -> Vec<OwnerCallKind> {
    list_owner_calls(&parent.children)
}

/// [`pulldown_owner_calls`] of the `items` of a menu: a bar's or a pop-up
/// menu's own.
pub fn list_owner_calls(items: &[MenuItem]) -> Vec<OwnerCallKind> {
    let drawn = || items.iter().filter(|c| c.style & MIS_OWNERDRAW != 0);
    drawn().filter(|c| c.measured.is_none()).map(|c| OwnerCallKind::MeasureMenuItem { id: c.id })
        .chain(drawn().map(|c| OwnerCallKind::DrawMenuItem { id: c.id, hilite: None }))
        .collect()
}

/// The owner calls a change of menu mode from `old` to `new` makes on menu
/// `menu_id`'s `items` (see the module documentation).
pub fn transition_calls(items: &[MenuItem], menu_id: u16, old: Option<MenuMode>, new: Option<MenuMode>)
        -> Vec<OwnerCallKind> {
    let mut calls = Vec::new();
    if old.is_none() && new.is_some() {
        calls.push(OwnerCallKind::MenuInit { id: menu_id });
    }
    if let Some(n) = new && n.row.is_some() && old.is_none_or(|o| o.row.is_none() || o.item != n.item)
        && let Some(bar) = items.get(n.item) {
        calls.push(OwnerCallKind::MenuInit { id: bar.id });
        calls.extend(pulldown_owner_calls(bar));
    }
    // Each cascade opening: WM_INITMENU for its row's item, then its
    // owner-drawn items.
    if let Some(n) = new && let Some(pulldown) = items.get(n.item) {
        let (new_chain, old_chain) = (n.chain(), old.filter(|o| o.item == n.item).map(|o| o.chain()).unwrap_or_default());
        for (k, c) in new_chain.iter().enumerate() {
            if old_chain.get(k).is_some_and(|o| o.row == c.row) && old_chain[..k].iter().zip(&new_chain[..k]).all(|(a, b)| a.row == b.row) {
                continue;
            }
            if let Some(sub) = menu_at(pulldown, &new_chain, k).and_then(|m| m.children.get(c.row)) {
                calls.push(OwnerCallKind::MenuInit { id: sub.id });
                calls.extend(pulldown_owner_calls(sub));
            }
        }
    }
    let before = old.and_then(|m| highlighted(items, m));
    let after = new.and_then(|m| highlighted(items, m));
    if before.map(|i| i.id) != after.map(|i| i.id) || old.map(|m| (m.item, m.row, m.sub)) != new.map(|m| (m.item, m.row, m.sub)) {
        let owner_drawn = |i: &&MenuItem| i.style & MIS_OWNERDRAW != 0;
        if let Some(i) = before.filter(owner_drawn).filter(|_| old.is_some_and(|m| m.row.is_some())) {
            calls.push(OwnerCallKind::DrawMenuItem { id: i.id, hilite: Some(false) });
        }
        if let Some(i) = after {
            if new.is_some_and(|m| m.row.is_some()) && owner_drawn(&i) {
                calls.push(OwnerCallKind::DrawMenuItem { id: i.id, hilite: Some(true) });
            }
            calls.push(OwnerCallKind::MenuSelect { id: i.id, post: None });
        }
    }
    if old.is_some() && new.is_none() {
        calls.push(OwnerCallKind::MenuEnd { id: menu_id });
    }
    calls
}

impl Loader {
    /// The client a menu's notifications go to: the client of its frame
    /// (or its owner), and its window procedure.
    fn menu_owner(&self, menu: u32) -> (u32, u32) {
        let wm = self.shared.window_mgr.lock_or_recover();
        let owner = wm.notify_target(menu);
        let owner = wm.frame_to_client.get(&owner).copied().unwrap_or(owner);
        (owner, wm.get_window(owner).map_or(0, |o| o.pfn_wp))
    }

    /// `WM_INITMENU` / `WM_MENUSELECT` / `WM_MENUEND` for menu `call.control`.
    /// Without a guest procedure to ask, a chosen item's command is posted
    /// at once (as `WinDefWindowProc`'s TRUE would have it).
    pub(super) fn menu_notify_setup(&self, call: &OwnerCall) -> OwnerSetup {
        let menu = call.control;
        let (owner, wnd_proc) = self.menu_owner(menu);
        if wnd_proc == 0 || owner == 0 {
            if let OwnerCallKind::MenuSelect { id, post: Some((msg, mp1, mp2)) } = call.kind {
                self.shared.window_mgr.lock_or_recover().single_choice(menu, id);
                self.post_menu_command(menu, msg, mp1, mp2);
            }
            return OwnerSetup::Skip;
        }
        let (msg, mp1) = match call.kind {
            OwnerCallKind::MenuInit { id } => (WM_INITMENU, id as u32),
            OwnerCallKind::MenuSelect { id, post } => (WM_MENUSELECT, id as u32 | (post.is_some() as u32) << 16),
            OwnerCallKind::MenuEnd { id } => (WM_MENUEND, id as u32),
            _ => return OwnerSetup::Skip,
        };
        OwnerSetup::Call { wnd_proc, owner, msg, mp1, mp2: menu, block: Vec::new(), hps: 0 }
    }

    /// Post a chosen item's command to the client of menu `menu`.
    pub(super) fn post_menu_command(&self, menu: u32, msg: u32, mp1: u32, mp2: u32) {
        let (owner, _) = self.menu_owner(menu);
        if owner != 0 {
            self.post_to_window(owner, msg, mp1, mp2);
        }
    }

    /// A click dropped the pull-down of bar item `id` (`was_open`: another
    /// was open): `WM_INITMENU` for the bar first if it was not.
    pub(super) fn mouse_menu_opened(&self, menu: u32, was_open: bool, id: u16) {
        let menu_id = self.shared.window_mgr.lock_or_recover().get_window(menu).map_or(0, |w| w.id as u16);
        let mut calls = Vec::new();
        if !was_open { calls.push(OwnerCallKind::MenuInit { id: menu_id }); }
        calls.push(OwnerCallKind::MenuInit { id });
        self.queue_menu_calls(menu, calls);
    }

    /// A click closed the pull-down without choosing.
    pub(super) fn mouse_menu_closed(&self, menu: u32) {
        let menu_id = self.shared.window_mgr.lock_or_recover().get_window(menu).map_or(0, |w| w.id as u16);
        self.queue_menu_calls(menu, vec![OwnerCallKind::MenuEnd { id: menu_id }]);
    }

    /// A click chose pull-down item `id` of `style`: the pull-down closes
    /// and menu mode ends, unless the item is `MIA_NODISMISS` (`keep_open`).
    pub(super) fn mouse_menu_chose(&self, menu: u32, id: u16, style: u16, keep_open: bool) {
        let (msg, mp1, _) = chosen_message(MenuItemRef { id, style });
        let post = (msg, mp1, super::pm_dialog::command_mp2(CMDSRC_MENU, true));
        let menu_id = self.shared.window_mgr.lock_or_recover().get_window(menu).map_or(0, |w| w.id as u16);
        let mut calls = vec![OwnerCallKind::MenuSelect { id, post: Some(post) }];
        if keep_open {
            self.queue_menu_calls(menu, calls);
            return;
        }
        calls.push(OwnerCallKind::MenuEnd { id: menu_id });
        self.close_pulldown(menu);
        self.dispatch_builtin_control(menu, WM_PAINT, 0, 0);
        self.queue_menu_calls(menu, calls);
    }

    /// Close `menu`'s pull-down and its cascade (the mouse's state).
    pub(super) fn close_pulldown(&self, menu: u32) {
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(menu) {
            w.control_state.remove(&OPEN_ITEM_KEY);
            set_cascade_chain(&mut w.control_state, &[]);
            w.control_state.remove(&HOVER_ROW_KEY);
        }
        self.tell_lit_bar_item(menu);
    }

    /// The bar item of `menu` that is lit has changed, perhaps: the owner
    /// draws what it drew again, in its new state.
    pub(super) fn tell_lit_bar_item(&self, menu: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window_mut(menu) else { return };
        let state = |k| w.control_state.get(&k).copied().unwrap_or(0);
        let lit = drawn_item(draw_state(state(OPEN_ITEM_KEY), state(MENU_MODE_KEY), 0))
            .and_then(|i| w.menu_items.get(i)).map_or(0, |i| u32::from(i.id) + 1);
        let before = state(LIT_ITEM_KEY);
        if lit == before { return; }
        w.control_state.insert(LIT_ITEM_KEY, lit);
        let drawn = |lit: u32| {
            let id = lit.checked_sub(1)?;
            w.menu_items.iter().find(|i| u32::from(i.id) == id).filter(|i| i.style & MIS_OWNERDRAW != 0).map(|i| i.id)
        };
        for (id, on) in [(drawn(before), false), (drawn(lit), true)] {
            let Some(id) = id else { continue };
            wm.queue_owner_call(OwnerCall { control: menu, kind: OwnerCallKind::DrawMenuItem { id, hilite: Some(on) } });
        }
    }

    /// The pointer moved to `(px, py)` (frame coordinates, y up) over
    /// `menu`'s open pull-down or one of its open cascades: the selectable
    /// row under it is highlighted (the deepest menu there first). A row
    /// with a submenu opens it one level deeper once the pointer has
    /// rested on it for `SV_MENUROLLDOWNDELAY` (0, the default: at once;
    /// otherwise the GUI loop replays the move when the delay is up,
    /// [`WindowManager::post_due_menu_hover`]), and levels below a row left
    /// close once the pointer has been off it for `SV_MENUROLLUPDELAY`
    /// (both delays only while button 1 is down). As the keyboard highlight does, a move to another item
    /// redraws owner-drawn items (`WM_DRAWITEM` with `MIA_HILITED` going
    /// and coming) and sends `WM_MENUSELECT` for it; an opening cascade
    /// sends `WM_INITMENU` first. Elsewhere, or over a separator or a
    /// disabled item, nothing changes.
    pub(super) fn mouse_menu_hover(&self, menu: u32, px: i32, py: i32) {
        let (items, open, hover, chain, (x, y, cy), face) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(menu) else { return };
            let ul = |k| w.control_state.get(&k).copied().unwrap_or(0);
            let (ax, ay, _, acy) = wm.get_abs_rect_in_frame(menu);
            (w.menu_items.clone(), ul(OPEN_ITEM_KEY), ul(HOVER_ROW_KEY), cascade_chain(&w.control_state), (ax, ay, acy),
             wm.menu_face(menu))
        };
        let stop_waiting = || { self.shared.window_mgr.lock_or_recover().menu_hover_wait = None; };
        let Some(parent) = (open as usize).checked_sub(1).and_then(|i| items.get(i)) else { return stop_waiting() };
        let drop = self.pulldown_corner(&items, open as usize - 1, (x, y, cy), face);
        let Some((depth, Some(row))) = self.menu_row_at(menu, parent, &chain, drop, (px, py)) else { return stop_waiting() };
        let Some(level_menu) = menu_at(parent, &chain, depth) else { return stop_waiting() };
        // The delays count only while button 1 is down (the PM Reference:
        // "when the button is already down as the pointer moves").
        let (delay, rollup, wait) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let held = wm.key_state.key_state(VK_BUTTON1) & KEY_STATE_DOWN != 0;
            let ms = |sv| if held { wm.sys_value(sv).max(0) as u32 } else { 0 };
            (ms(SV_MENUROLLDOWNDELAY), ms(SV_MENUROLLUPDELAY), wm.menu_hover_wait)
        };
        let target = (menu, depth, row);
        let now = std::time::Instant::now();
        let mp1 = ((px - x) as u16 as u32) | ((py - y) as u16 as u32) << 16;
        // Roll-up: a cascade open from another row of this level stays, and
        // nothing changes, until the pointer has been off its row for
        // SV_MENUROLLUPDELAY (the move replayed then, post_due_menu_hover).
        if rollup_waits(chain.get(depth).map(|c| c.row), rollup, wait.as_ref(), target, now) {
            let keep = wait.filter(|w| w.target() == target).unwrap_or(HoverWait {
                menu, depth, row, mp1, due: now + std::time::Duration::from_millis(rollup as u64), posted: false,
            });
            self.shared.window_mgr.lock_or_recover().menu_hover_wait = Some(keep);
            return;
        }
        let mut next_wait = None;
        // The new chain: levels down to this one, this level's highlight
        // (for a cascade), the next level kept if it opens from this row,
        // else opened if this row has a submenu.
        let mut new_chain: Vec<Cascade> = chain[..depth].to_vec();
        if depth > 0 { new_chain[depth - 1].hilite = Some(row); }
        let mut opening = None;
        match chain.get(depth) {
            Some(c) if c.row == row => new_chain.extend_from_slice(&chain[depth..]),
            _ if depth < MAX_CASCADE_DEPTH && level_menu.children.get(row).is_some_and(MenuItem::has_submenu) => {
                if hover_opens_now(delay, wait.as_ref(), target, now) {
                    new_chain.push(Cascade { row, hilite: None });
                    opening = level_menu.children.get(row);
                } else {
                    // Keep waiting for this row, or start to.
                    next_wait = Some(wait.filter(|w| w.target() == target).unwrap_or(HoverWait {
                        menu, depth, row, mp1,
                        due: now + std::time::Duration::from_millis(delay as u64), posted: false,
                    }));
                }
            }
            _ => {}
        }
        self.shared.window_mgr.lock_or_recover().menu_hover_wait = next_wait;
        let new_hover = if depth == 0 { Some(row) } else { (hover as usize).checked_sub(1) };
        // The highlighted item before and after: the deepest highlight.
        let lit = |chain: &[Cascade], hover: Option<usize>| -> Option<&MenuItem> {
            match chain.iter().rposition(|c| c.hilite.is_some()) {
                Some(k) => menu_at(parent, chain, k + 1)?.children.get(chain[k].hilite?),
                None => parent.children.get(hover?),
            }
        };
        let (before, after) = (lit(&chain, (hover as usize).checked_sub(1)), lit(&new_chain, new_hover));
        if before.map(|i| i.id) == after.map(|i| i.id) && chain == new_chain {
            return;
        }
        let owner_drawn = |i: &&MenuItem| i.style & MIS_OWNERDRAW != 0;
        let mut calls = Vec::new();
        if before.map(|i| i.id) != after.map(|i| i.id) {
            if let Some(i) = before.filter(owner_drawn) {
                calls.push(OwnerCallKind::DrawMenuItem { id: i.id, hilite: Some(false) });
            }
            if let Some(i) = after {
                if owner_drawn(&i) {
                    calls.push(OwnerCallKind::DrawMenuItem { id: i.id, hilite: Some(true) });
                }
                calls.push(OwnerCallKind::MenuSelect { id: i.id, post: None });
            }
        }
        if let Some(sub) = opening {
            calls.push(OwnerCallKind::MenuInit { id: sub.id });
            calls.extend(pulldown_owner_calls(sub));
        }
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window_mut(menu) else { return };
            if let Some(r) = new_hover { w.control_state.insert(HOVER_ROW_KEY, r as u32 + 1); }
            set_cascade_chain(&mut w.control_state, &new_chain);
            let frame = wm.find_frame_for_hwnd(menu);
            wm.mark_dirty(frame);
        }
        self.queue_menu_calls(menu, calls);
    }

    /// The top-left corner (frame coordinates, y up) of bar item `index`'s
    /// pull-down, below the whole bar, whose bottom-left corner is at
    /// `(x, y)`, `cy` high, its items in `face`.
    pub(super) fn pulldown_corner(&self, items: &[MenuItem], index: usize, (x, y, _): (i32, i32, i32),
                                  face: crate::gui::font::FontSpec) -> (i32, i32) {
        (x + bar_layout(items, face).items.get(index).map_or(0, |r| r.x0), y)
    }

    /// What lies under `(px, py)` (frame coordinates, y up) of `menu`'s
    /// pull-down of `parent` (top-left `drop`) and its open cascades
    /// `chain`, the deepest first: the menu's depth (0 = the pull-down) and
    /// the selectable row there (`None` over a separator or a disabled
    /// row). `None` off them all.
    pub(super) fn menu_row_at(&self, menu: u32, parent: &MenuItem, chain: &[Cascade], drop: (i32, i32),
                              (px, py): (i32, i32)) -> Option<(usize, Option<usize>)> {
        let face = self.shared.window_mgr.lock_or_recover().menu_face(menu);
        let row_at = |p: &MenuItem, left: i32, top: i32| -> Option<Option<usize>> {
            let l = pulldown_layout(p, face);
            let (x, y) = (px - left, top - 1 - py);
            if x < 0 || y < 0 || x >= l.w || y >= l.h { return None; }
            Some(l.at(x, y).filter(|&r| p.children.get(r).is_some_and(selectable)))
        };
        let places = self.open_cascades(menu, parent, chain, drop);
        for (k, &(left, top, m)) in places.iter().enumerate().rev() {
            if let Some(hit) = row_at(m, left, top) { return Some((k + 1, hit)); }
        }
        row_at(parent, drop.0, drop.1).map(|hit| (0, hit))
    }

    /// A click on row `row` of the menu at depth `depth` (0 = the
    /// pull-down of `parent`), an item with a submenu: open it there
    /// (`WM_INITMENU`, then its owner-drawn items; deeper levels close), or
    /// close it and the levels below if it is the one open.
    pub(super) fn mouse_cascade(&self, menu: u32, parent: &MenuItem, depth: usize, row: usize) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window_mut(menu) else { return };
        let mut chain = cascade_chain(&w.control_state);
        let Some(sub) = menu_at(parent, &chain, depth).and_then(|m| m.children.get(row)) else { return };
        let was_open = chain.get(depth).is_some_and(|c| c.row == row);
        chain.truncate(depth);
        if depth > 0 { chain[depth - 1].hilite = Some(row); }
        if !was_open && depth < MAX_CASCADE_DEPTH {
            chain.push(Cascade { row, hilite: None });
        }
        set_cascade_chain(&mut w.control_state, &chain);
        if !was_open {
            for kind in std::iter::once(OwnerCallKind::MenuInit { id: sub.id }).chain(pulldown_owner_calls(sub)) {
                wm.queue_owner_call(OwnerCall { control: menu, kind });
            }
        }
    }

    /// Where `menu`'s open cascades `chain` lie, whose pull-down of
    /// `parent` has its top-left corner at `drop` (frame coordinates, y
    /// up): each one's left edge, top (y up) and menu, level by level.
    pub(super) fn open_cascades<'a>(&self, menu: u32, parent: &'a MenuItem, chain: &[Cascade], drop: (i32, i32))
            -> Vec<(i32, i32, &'a MenuItem)> {
        let frame = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(wm.find_frame_for_hwnd(menu)) { Some(f) => (f.cx, f.cy), None => return Vec::new() }
        };
        let face = self.shared.window_mgr.lock_or_recover().menu_face(menu);
        cascade_places(parent, chain, (drop.0, frame.1 - drop.1), frame, face).into_iter()
            .map(|((x, y), m)| (x, frame.1 - y, m)).collect()
    }

    /// Queue the owner calls of `kinds` for menu `menu`.
    fn queue_menu_calls(&self, menu: u32, kinds: Vec<OwnerCallKind>) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        for kind in kinds {
            wm.queue_owner_call(OwnerCall { control: menu, kind });
        }
    }

    /// The menu bar (`FID_MENU`) of `frame`, if it has one with items.
    pub(super) fn frame_menu_bar(&self, frame: u32) -> Option<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.find_child_by_id(frame, FID_MENU)
            .filter(|&m| wm.get_window(m).is_some_and(|w| w.class_name == "#Menu" && !w.menu_items.is_empty()))
    }

    /// Whether `menu` is in keyboard menu mode.
    pub(super) fn menu_mode(&self, menu: u32) -> Option<MenuMode> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(menu)?;
        let mode = w.control_state.get(&MENU_MODE_KEY).copied().and_then(MenuMode::decode)?;
        Some(mode.with_chain(&cascade_chain(&w.control_state)))
    }

    /// Put `menu` into `mode` (`None`: out of menu mode), with the
    /// pull-down `mode` drops, and redraw it.
    pub(super) fn set_menu_mode(&self, menu: u32, mode: Option<MenuMode>) {
        let old = self.menu_mode(menu);
        let calls = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(menu).map(|w| transition_calls(&w.menu_items, w.id as u16, old, mode)).unwrap_or_default()
        };
        self.queue_menu_calls(menu, calls);
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window_mut(menu) else { return };
            match mode {
                Some(m) => {
                    w.control_state.insert(MENU_MODE_KEY, m.encode());
                    set_cascade_chain(&mut w.control_state, &m.chain());
                    match m.row {
                        Some(_) => { w.control_state.insert(OPEN_ITEM_KEY, m.item as u32 + 1); }
                        None => { w.control_state.remove(&OPEN_ITEM_KEY); }
                    }
                }
                None => {
                    w.control_state.remove(&MENU_MODE_KEY);
                    w.control_state.remove(&OPEN_ITEM_KEY);
                    set_cascade_chain(&mut w.control_state, &[]);
                    w.control_state.remove(&HOVER_ROW_KEY);
                }
            }
            let frame = wm.find_frame_for_hwnd(menu);
            wm.mark_dirty(frame);
        }
        self.tell_lit_bar_item(menu);
    }

    /// `MM_STARTMENUMODE` to menu `menu` (or `SC_APPMENU` to its frame):
    /// highlight the first item; `show` drops its pull-down too.
    pub(super) fn start_menu_mode(&self, menu: u32, show: bool) -> bool {
        let items = {
            let wm = self.shared.window_mgr.lock_or_recover();
            match wm.get_window(menu) { Some(w) => w.menu_items.clone(), None => return false }
        };
        let Some(item) = first_selectable(&items) else { return false };
        let row = if show { first_row(&items[item]) } else { None };
        self.set_menu_mode(menu, Some(MenuMode { item, row, sub: Path::EMPTY }));
        true
    }

    /// `WM_SYSCOMMAND(SC_APPMENU)` for frame client or frame `hwnd`: menu
    /// mode on the frame's menu bar.
    pub(super) fn app_menu(&self, hwnd: u32) {
        let frame = self.shared.window_mgr.lock_or_recover().client_to_frame(hwnd);
        if let Some(menu) = self.frame_menu_bar(frame) {
            self.start_menu_mode(menu, false);
        }
    }

    /// The user's work with `menu` ends (`MM_ENDMENUMODE`): with the
    /// keyboard, with the pointer, or in a pop-up menu. Without `dismiss`
    /// an open pull-down stays, for the pointer or
    /// `MM_STARTMENUMODE(…, TRUE)` to go on in.
    pub(super) fn end_menu_mode(&self, menu: u32, dismiss: bool) {
        let mode = self.menu_mode(menu);
        if !dismiss && mode.is_none_or(|m| m.row.is_some()) {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window_mut(menu) else { return };
            w.control_state.remove(&MENU_MODE_KEY);
            if let Some(row) = mode.and_then(|m| m.row) { w.control_state.insert(HOVER_ROW_KEY, row as u32 + 1); }
            let frame = wm.find_frame_for_hwnd(menu);
            wm.mark_dirty(frame);
            return;
        }
        if mode.is_some() {
            self.set_menu_mode(menu, None);
        } else if self.mouse_mode(menu).is_some() {
            self.mouse_menu_closed(menu);
            self.close_pulldown(menu);
            self.dispatch_builtin_control(menu, WM_PAINT, 0, 0);
        } else {
            self.popup_select(menu, None);
        }
    }

    /// The pull-down the pointer opened on `menu`, as the keyboard's mode
    /// would hold it, and whether one of its rows is highlighted.
    fn mouse_mode(&self, menu: u32) -> Option<(MenuMode, bool)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(menu)?;
        if w.control_state.contains_key(&MENU_MODE_KEY) || wm.menu_is_popup(menu) { return None; }
        let path = wm.menu_selection(menu)?;
        let item = *path.first()?;
        let row = path.get(1).copied();
        Some((MenuMode { item, row: row.or_else(|| first_row(w.menu_items.get(item)?)), sub: Path::of(path.get(2..).unwrap_or(&[])) }, row.is_some()))
    }

    /// The keyboard goes on in the pull-down the pointer opened on `menu`,
    /// if one is open: the mode it is in now, and whether a row was
    /// highlighted before.
    fn keyboard_takes_over(&self, menu: u32) -> Option<(MenuMode, bool)> {
        let (mode, lit) = self.mouse_mode(menu)?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window_mut(menu)?;
        w.control_state.insert(MENU_MODE_KEY, mode.encode());
        set_cascade_chain(&mut w.control_state, &mode.chain());
        Some((mode, lit))
    }

    /// `MM_STARTMENUMODE` with `usresumemenu`: the keyboard goes on in the
    /// pull-down left open. FALSE when none is.
    pub(super) fn resume_menu_mode(&self, menu: u32) -> bool {
        self.keyboard_takes_over(menu).is_some() || self.menu_mode(menu).is_some_and(|m| m.row.is_some())
    }

    /// Alt with the mnemonic letter of an item of `frame`'s menu bar: its
    /// pull-down opens, or its command is posted (the frame's
    /// `WM_TRANSLATEMNEMONIC`, which goes to `FID_MENU`). Whether there is
    /// such an item.
    pub(super) fn menu_mnemonic(&self, frame: u32, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        if fs & (KC_CHAR | KC_ALT | KC_CTRL | KC_KEYUP) != KC_CHAR | KC_ALT { return false; }
        let (Some(ch), Some(menu)) = (char::from_u32(mp2 & 0xFF), self.frame_menu_bar(frame)) else { return false };
        let items = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(menu).map(|w| w.menu_items.clone()).unwrap_or_default()
        };
        let Some(i) = mnemonic_of(&items, ch) else { return false };
        self.end_menu_mode(menu, true);
        match enter_item(&items, i) {
            MenuKey::Stay(m) | MenuKey::Beside(m) => self.set_menu_mode(menu, Some(m)),
            MenuKey::Choose(item) => self.choose_from_bar(menu, item, false),
            MenuKey::Leave => {}
        }
        true
    }

    /// Command `item` of `menu`'s bar is chosen (it has no pull-down):
    /// `WM_INITMENU` for the bar, then `WM_MENUSELECT`, whose answer
    /// decides on the command, and `WM_MENUEND`.
    pub(super) fn choose_from_bar(&self, menu: u32, item: MenuItemRef, pointer: bool) {
        let menu_id = self.shared.window_mgr.lock_or_recover().get_window(menu).map_or(0, |w| w.id as u16);
        let (msg, mp1, _) = chosen_message(item);
        self.queue_menu_calls(menu, vec![
            OwnerCallKind::MenuInit { id: menu_id },
            OwnerCallKind::MenuSelect { id: item.id, post: Some((msg, mp1, super::pm_dialog::command_mp2(CMDSRC_MENU, pointer))) },
            OwnerCallKind::MenuEnd { id: menu_id },
        ]);
    }

    /// Highlight `item` of `menu` where it is shown as a pop-up menu, or
    /// take that down.
    pub(super) fn popup_select(&self, menu: u32, item: Option<u32>) {
        let wm = self.shared.window_mgr.lock_or_recover();
        if let Some(tx) = wm.gui_tx.as_ref() {
            let _ = tx.send(crate::gui::GUIMessage::PopupSelect { menu, item });
        }
    }

    /// A message read from the queue, before accelerators: in menu mode a
    /// key for the menu's frame drives the menu, and a click elsewhere
    /// leaves it; a lone Alt press and release asks for menu mode. Returns
    /// whether `msg` was replaced (by `WM_NULL`, or the chosen item's
    /// message to the client).
    pub(crate) fn menu_mode_message(&self, msg: &mut OS2Message) -> bool {
        let is_down = (WM_BUTTON1DOWN..=WM_BUTTON3DBLCLK).contains(&msg.msg);
        if msg.msg != WM_CHAR && !is_down {
            return false;
        }
        if !is_down && self.container_key_ends_placing(msg.mp1, msg.mp2) { return swallow(msg); }
        let (frame, client) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(msg.hwnd);
            (frame, wm.frame_to_client.get(&frame).copied().unwrap_or(frame))
        };
        let Some(menu) = self.frame_menu_bar(frame) else { return false };
        let mut mode = self.menu_mode(menu);
        if is_down {
            if mode.is_some() && msg.hwnd != menu {
                self.set_menu_mode(menu, None);
            }
            return false;
        }
        let fs = msg.mp1 & 0xFFFF;
        let vk = if fs & KC_VIRTUALKEY != 0 { msg.mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let up = fs & KC_KEYUP != 0;
        // Alt pressed and released alone.
        if vk == VK_ALT {
            let lone = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if up { std::mem::take(&mut wm.alt_alone) } else { wm.alt_alone = true; false }
            };
            if !lone {
                // The menu takes Alt in menu mode; otherwise it goes on.
                return mode.is_some() && swallow(msg);
            }
            if mode.is_some() || self.mouse_mode(menu).is_some() {
                self.end_menu_mode(menu, true);
                return swallow(msg);
            }
            // As F10: WM_SYSCOMMAND(SC_APPMENU) to the client.
            *msg = OS2Message { hwnd: client, msg: WM_SYSCOMMAND, mp1: SC_APPMENU,
                                mp2: CMDSRC_ACCELERATOR, time: msg.time, x: 0, y: 0, wide: None };
            return true;
        }
        if !up {
            self.shared.window_mgr.lock_or_recover().alt_alone = false;
        }
        // A pull-down the pointer opened takes the keys as well; the first
        // that moves in it or chooses only shows where.
        if mode.is_none() && !up && let Some((m, lit)) = self.keyboard_takes_over(menu) {
            if !lit && matches!(vk, VK_UP | VK_DOWN | VK_ENTER | VK_NEWLINE) {
                self.set_menu_mode(menu, Some(m));
                return swallow(msg);
            }
            mode = Some(m);
        }
        let Some(mode) = mode else { return false };
        if up {
            return swallow(msg);
        }
        let ch = if fs & KC_CHAR != 0 { char::from_u32(msg.mp2 & 0xFF) } else { None };
        let (items, style, default) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(menu).map(|w| (w.menu_items.clone(), wm.menu_cascade_style(menu), w.control_state.get(&super::pm_menuitems::DEFAULT_ITEM_KEY).copied()))
                .unwrap_or_default()
        };
        let key = conditional_key(&items, mode, vk, ch, |row| super::pm_menuitems::conditional_choice(style, default, row))
            .unwrap_or_else(|| menu_key(&items, mode, vk, ch));
        match key {
            MenuKey::Stay(m) => match super::pm_nextmenu::past_an_end(mode, m, vk) {
                Some(previous) => self.ask_next_menu(menu, previous),
                None => self.set_menu_mode(menu, Some(m)),
            },
            MenuKey::Beside(m) => self.set_menu_mode(menu, Some(m)),
            MenuKey::Leave => self.set_menu_mode(menu, None),
            MenuKey::Choose(item) => {
                // WM_MENUSELECT(TRUE) first; its reply decides the post.
                self.queue_menu_calls(menu, vec![OwnerCallKind::MenuSelect { id: item.id, post: Some(chosen_message(item)) }]);
                // An MIA_NODISMISS item leaves the menu where it is.
                if !keeps_open(&items, item.id) {
                    self.set_menu_mode(menu, None);
                }
            }
        }
        swallow(msg)
    }
}

/// A cascade waiting to open under the resting pointer
/// (`SV_MENUROLLDOWNDELAY`): `menu`'s row `row` at depth `depth`, reached
/// by a move with `mp1`, due at `due`; `posted` once the GUI loop has
/// replayed the move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverWait {
    pub menu: u32,
    pub depth: usize,
    pub row: usize,
    pub mp1: u32,
    pub due: std::time::Instant,
    pub posted: bool,
}

impl HoverWait {
    fn target(&self) -> (u32, usize, usize) { (self.menu, self.depth, self.row) }
}

/// Whether the cascade of `target` (menu, depth, row) opens on this move:
/// at once without a delay, else once the wait for that row is due.
/// Whether a cascade open from row `open_row` of the pointer's level stays
/// open now that the pointer rests on another row of it (`target`): until
/// it has been there for `rollup_ms` (`SV_MENUROLLUPDELAY`; 0: it closes
/// at once).
fn rollup_waits(open_row: Option<usize>, rollup_ms: u32, wait: Option<&HoverWait>, target: (u32, usize, usize),
                now: std::time::Instant) -> bool {
    open_row.is_some_and(|r| r != target.2) && !hover_opens_now(rollup_ms, wait, target, now)
}

fn hover_opens_now(delay_ms: u32, wait: Option<&HoverWait>, target: (u32, usize, usize),
                   now: std::time::Instant) -> bool {
    delay_ms == 0 || wait.is_some_and(|w| w.target() == target && now >= w.due)
}

impl WindowManager {
    /// The GUI loop's tick: a cascade wait that is due replays its pointer
    /// move to the menu (once), so the cascade opens without the pointer
    /// moving again.
    pub fn post_due_menu_hover(&mut self, now: std::time::Instant) {
        let Some(w) = self.menu_hover_wait.as_mut().filter(|w| !w.posted && now >= w.due) else { return };
        w.posted = true;
        let (hwnd, mp1) = (w.menu, w.mp1);
        self.post_input(super::pm_input::InputEvent::Window { hwnd, msg: WM_MOUSEMOVE, mp1, mp2: 0 });
    }
}

/// Replace `msg` by `WM_NULL`: the menu took it.
fn swallow(msg: &mut OS2Message) -> bool {
    msg.msg = WM_NULL;
    (msg.mp1, msg.mp2) = (0, 0);
    true
}

#[cfg(test)]
mod tests {
    use super::super::ApiResult;
    use super::super::pm_win::tests::TEST_CODEPAGE;
    use super::*;

    fn item(id: u16, text: &str, children: Vec<MenuItem>) -> MenuItem {
        MenuItem { id, style: MIS_TEXT | if children.is_empty() { 0 } else { MIS_SUBMENU }, attr: 0,
                   text: text.into(), children, ..Default::default() }
    }

    fn bar() -> Vec<MenuItem> {
        let sep = MenuItem { style: MIS_SEPARATOR, ..item(0, "", vec![]) };
        let mut disabled = item(13, "~Disabled", vec![]);
        disabled.attr = MIA_DISABLED;
        vec![
            item(1, "~File", vec![item(11, "~Open", vec![]), sep, disabled, item(14, "E~xit", vec![])]),
            item(2, "~Edit", vec![item(21, "~Copy", vec![])]),
            item(3, "~Help", vec![]),
        ]
    }

    fn at(item: usize, row: Option<usize>) -> MenuMode { MenuMode { item, row, sub: Path::EMPTY } }

    #[test]
    fn the_drawn_state_shows_the_highlight_and_the_pull_down() {
        let s = draw_state(2, 0, 0);
        assert_eq!((drawn_item(s), drawn_pulldown(s), drawn_row(s)), (Some(1), Some(1), None), "a click");
        let s = draw_state(0, at(1, None).encode(), 0);
        assert_eq!((drawn_item(s), drawn_pulldown(s), drawn_row(s)), (Some(1), None, None), "bar only");
        let s = draw_state(1, at(0, Some(3)).encode(), 0);
        assert_eq!((drawn_item(s), drawn_pulldown(s), drawn_row(s)), (Some(0), Some(0), Some(3)));
        assert_eq!(drawn_item(draw_state(0, 0, 0)), None);
    }

    /// A bar whose View pull-down has a row (Zoom) with a cascade.
    fn cascading() -> Vec<MenuItem> {
        vec![item(1, "~File", vec![item(11, "~Open", vec![])]),
             item(4, "~View", vec![item(41, "~Plain", vec![]),
                                   item(42, "~Zoom", vec![item(43, "Zoom ~in", vec![]), item(44, "Zoom ~out", vec![])])])]
    }

    fn sub(item: usize, row: usize, sub: usize) -> MenuMode { MenuMode { item, row: Some(row), sub: Path::of(&[sub]) } }

    /// Right and Left go through a menu's columns before they leave it, and
    /// no key but its own goes to a button.
    #[test]
    fn the_keys_go_through_the_columns() {
        let mut b = cascading();
        for (at, style) in [(0, MIS_BREAK), (1, MIS_BUTTONSEPARATOR)] {
            let mut more = item(50 + at as u16, if at == 0 { "~Column" } else { "~Button" }, vec![]);
            more.style |= style;
            b[0].children.push(more);
        }
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_RIGHT, None), MenuKey::Beside(at(0, Some(1))));
        assert_eq!(menu_key(&b, at(0, Some(1)), VK_RIGHT, None), MenuKey::Stay(at(1, Some(0))), "past the last column");
        assert_eq!(menu_key(&b, at(0, Some(1)), VK_LEFT, None), MenuKey::Beside(at(0, Some(0))));
        assert_eq!(menu_key(&b, at(0, Some(1)), VK_DOWN, None), MenuKey::Stay(at(0, Some(0))), "not to the button");
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_END, None), MenuKey::Stay(at(0, Some(1))));
        assert_eq!(menu_key(&b, at(0, Some(0)), 0, Some('b')), MenuKey::Choose(MenuItemRef { id: 51, style: MIS_TEXT | MIS_BUTTONSEPARATOR }));
        // In a cascade.
        b[1].children[1].children[1].style |= MIS_BREAK;
        assert_eq!(menu_key(&b, sub(1, 1, 0), VK_RIGHT, None), MenuKey::Beside(sub(1, 1, 1)));
        assert_eq!(menu_key(&b, sub(1, 1, 1), VK_LEFT, None), MenuKey::Beside(sub(1, 1, 0)));
        assert_eq!(menu_key(&b, sub(1, 1, 0), VK_LEFT, None), MenuKey::Stay(at(1, Some(1))), "closes it");
    }

    #[test]
    fn cascades_open_move_choose_and_close() {
        let b = cascading();
        let chose = |id| MenuKey::Choose(MenuItemRef { id, style: MIS_TEXT });
        assert_eq!(menu_key(&b, at(1, Some(0)), VK_RIGHT, None), MenuKey::Stay(at(0, Some(0))),
                   "Right on a row without a cascade moves along the bar");
        assert_eq!(menu_key(&b, at(1, Some(1)), VK_RIGHT, None), MenuKey::Stay(sub(1, 1, 0)), "Right opens it");
        assert_eq!(menu_key(&b, at(1, Some(1)), VK_ENTER, None), MenuKey::Stay(sub(1, 1, 0)), "so does Enter");
        assert_eq!(menu_key(&b, at(1, Some(0)), 0, Some('z')), MenuKey::Stay(sub(1, 1, 0)), "and its mnemonic");
        assert_eq!(menu_key(&b, sub(1, 1, 0), VK_DOWN, None), MenuKey::Stay(sub(1, 1, 1)));
        assert_eq!(menu_key(&b, sub(1, 1, 1), VK_DOWN, None), MenuKey::Stay(sub(1, 1, 0)), "wraps");
        assert_eq!(menu_key(&b, sub(1, 1, 0), VK_END, None), MenuKey::Stay(sub(1, 1, 1)));
        assert_eq!(menu_key(&b, sub(1, 1, 1), VK_ENTER, None), chose(44));
        assert_eq!(menu_key(&b, sub(1, 1, 1), 0, Some('i')), chose(43));
        assert_eq!(menu_key(&b, sub(1, 1, 1), VK_LEFT, None), MenuKey::Stay(at(1, Some(1))), "Left closes it");
        assert_eq!(menu_key(&b, sub(1, 1, 1), VK_ESC, None), MenuKey::Stay(at(1, Some(1))), "so does Esc");
        assert_eq!(menu_key(&b, sub(1, 1, 0), VK_RIGHT, None), MenuKey::Stay(at(0, Some(0))),
                   "Right in it moves on along the bar");
    }

    /// A bar whose View / Zoom cascade has a row (Steps) with its own.
    fn deeper() -> Vec<MenuItem> {
        let mut b = cascading();
        b[1].children[1].children.push(item(45, "~Steps", vec![item(46, "~Ten", vec![]), item(47, "~Fifty", vec![])]));
        b
    }

    #[test]
    fn cascades_open_level_by_level() {
        let b = deeper();
        let deep = |rows: &[usize]| MenuMode { item: 1, row: Some(1), sub: Path::of(rows) };
        assert_eq!(menu_key(&b, deep(&[2]), VK_RIGHT, None), MenuKey::Stay(deep(&[2, 0])), "Right opens the next level");
        assert_eq!(menu_key(&b, deep(&[2]), VK_ENTER, None), MenuKey::Stay(deep(&[2, 0])), "so does Enter");
        assert_eq!(menu_key(&b, deep(&[0]), 0, Some('s')), MenuKey::Stay(deep(&[2, 0])), "and its mnemonic");
        assert_eq!(menu_key(&b, deep(&[2, 0]), VK_DOWN, None), MenuKey::Stay(deep(&[2, 1])));
        assert_eq!(menu_key(&b, deep(&[2, 1]), VK_ENTER, None), MenuKey::Choose(MenuItemRef { id: 47, style: MIS_TEXT }));
        assert_eq!(menu_key(&b, deep(&[2, 1]), VK_LEFT, None), MenuKey::Stay(deep(&[2])), "Left closes one level");
        assert_eq!(menu_key(&b, deep(&[2, 1]), VK_ESC, None), MenuKey::Stay(deep(&[2])));
        let calls = transition_calls(&b, 9, Some(deep(&[2])), Some(deep(&[2, 0])));
        assert_eq!(calls, vec![OwnerCallKind::MenuInit { id: 45 }, OwnerCallKind::MenuSelect { id: 46, post: None }],
                   "the second level asks its owner first");
        assert_eq!(highlighted(&b, deep(&[2, 1])).map(|i| i.id), Some(47));
        let view = &b[1];
        let row = crate::loader::pm_types::pulldown_row_h(crate::gui::font::FontSpec::system());
        let places = cascade_places(view, &deep(&[2, 1]).chain(), (50, 40), (640, 480), crate::gui::font::FontSpec::system());
        let w = MENU_DROPDOWN_W - CASCADE_OVERLAP;
        assert_eq!(places.iter().map(|(at, m)| (*at, m.id)).collect::<Vec<_>>(),
                   vec![((50 + w, 40 + row), 42), ((50 + 2 * w, 40 + row + 2 * row), 45)]);
        assert_eq!(menu_at(view, &deep(&[2, 1]).chain(), 2).map(|m| m.id), Some(45));
    }

    #[test]
    fn a_cascade_opening_asks_its_owner_first() {
        let b = cascading();
        let calls = transition_calls(&b, 9, Some(at(1, Some(1))), Some(sub(1, 1, 0)));
        assert_eq!(calls, vec![OwnerCallKind::MenuInit { id: 42 }, OwnerCallKind::MenuSelect { id: 43, post: None }]);
        let calls = transition_calls(&b, 9, Some(sub(1, 1, 0)), Some(sub(1, 1, 1)));
        assert_eq!(calls, vec![OwnerCallKind::MenuSelect { id: 44, post: None }], "moving in it does not");
    }

    #[test]
    fn a_cascade_opens_beside_its_row_inside_the_frame() {
        let b = cascading();
        let view = &b[1];
        let row = crate::loader::pm_types::pulldown_row_h(crate::gui::font::FontSpec::system());
        let (w, rh) = (MENU_DROPDOWN_W - CASCADE_OVERLAP, row);
        assert_eq!(cascade_offset((50, 40), view, 1, (640, 480), crate::gui::font::FontSpec::system()), (w, rh), "right, level with its row");
        assert_eq!(cascade_offset((500, 40), view, 1, (640, 480), crate::gui::font::FontSpec::system()), (-w, rh), "left without room on the right");
        // Its height: two rows, the pad below them and the bottom edge.
        let h = 2 * row + MENU_BOTTOM_PAD + 1;
        assert_eq!(cascade_offset((50, 40), view, 1, (640, 40 + rh + h - 5), crate::gui::font::FontSpec::system()), (w, rh - 5),
                   "moved up to stay inside the frame");
        assert_eq!(cascade_offset((50, 40), view, 1, (640, 41), crate::gui::font::FontSpec::system()), (w, 0), "but never above the pull-down");
    }

    #[test]
    fn a_cascade_waits_for_the_roll_down_delay() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let wait = HoverWait { menu: 9, depth: 0, row: 1, mp1: 0, due: now + Duration::from_millis(200), posted: false };
        assert!(hover_opens_now(0, None, (9, 0, 1), now), "no delay: at once");
        assert!(!hover_opens_now(200, None, (9, 0, 1), now), "a delay: not before it is waited for");
        assert!(!hover_opens_now(200, Some(&wait), (9, 0, 1), now), "nor before it is due");
        assert!(hover_opens_now(200, Some(&wait), (9, 0, 1), wait.due), "then it opens");
        assert!(!hover_opens_now(200, Some(&wait), (9, 0, 2), wait.due), "another row waits anew");
    }

    #[test]
    fn an_open_cascade_waits_for_the_roll_up_delay() {
        use std::time::Duration;
        let now = std::time::Instant::now();
        let wait = HoverWait { menu: 9, depth: 0, row: 2, mp1: 0, due: now + Duration::from_millis(300), posted: false };
        assert!(!rollup_waits(Some(1), 0, None, (9, 0, 2), now), "no delay: it closes at once");
        assert!(rollup_waits(Some(1), 300, None, (9, 0, 2), now), "a delay: it stays");
        assert!(rollup_waits(Some(1), 300, Some(&wait), (9, 0, 2), now), "until the wait is due");
        assert!(!rollup_waits(Some(1), 300, Some(&wait), (9, 0, 2), wait.due), "then it closes");
        assert!(!rollup_waits(Some(2), 300, None, (9, 0, 2), now), "its own row keeps it anyway");
        assert!(!rollup_waits(None, 300, None, (9, 0, 2), now), "nothing open");
    }

    #[test]
    fn a_due_wait_replays_its_move_once() {
        use std::time::{Duration, Instant};
        let mut wm = WindowManager::new();
        let now = Instant::now();
        wm.menu_hover_wait = Some(HoverWait { menu: 9, depth: 0, row: 1, mp1: 0x0020_0010,
                                              due: now + Duration::from_millis(200), posted: false });
        wm.post_due_menu_hover(now);
        assert_eq!(wm.input.len(), 0, "not yet due");
        wm.post_due_menu_hover(now + Duration::from_millis(200));
        wm.post_due_menu_hover(now + Duration::from_millis(300));
        assert_eq!(wm.input.len(), 1, "posted once");
        assert!(matches!(wm.input.front().map(|q| &q.ev),
                         Some(super::super::pm_input::InputEvent::Window { hwnd: 9, msg: WM_MOUSEMOVE, mp1: 0x0020_0010, .. })));
    }

    #[test]
    fn the_cascade_state_round_trips() {
        for c in [Cascade { row: 0, hilite: None }, Cascade { row: 3, hilite: Some(1) }] {
            assert_eq!(Cascade::decode(c.encode()), Some(c));
        }
        assert_eq!(Cascade::decode(0), None);
        let m = MenuMode { item: 5, row: Some(7), sub: Path::of(&[2, 4]) };
        let back = MenuMode::decode(m.encode()).map(|d| d.with_chain(&m.chain()));
        assert_eq!(back, Some(m), "the rows come back from the cascade chain");
        assert_eq!(m.chain(), vec![Cascade { row: 7, hilite: Some(2) }, Cascade { row: 2, hilite: Some(4) }]);
        let mut ul = std::collections::HashMap::new();
        set_cascade_chain(&mut ul, &m.chain());
        assert_eq!(cascade_chain(&ul), m.chain());
        set_cascade_chain(&mut ul, &[]);
        assert!(ul.is_empty());
    }

    #[test]
    fn the_state_round_trips() {
        for m in [at(0, None), at(2, Some(0)), at(5, Some(7)), at(1023, Some(2047)), at(4095, Some(4095))] {
            assert_eq!(MenuMode::decode(m.encode()), Some(m));
        }
        assert_eq!(MenuMode::decode(0), None);
    }

    #[test]
    fn arrows_move_along_the_bar_and_in_the_pull_down() {
        let b = bar();
        assert_eq!(menu_key(&b, at(0, None), VK_RIGHT, None), MenuKey::Stay(at(1, None)));
        assert_eq!(menu_key(&b, at(0, None), VK_LEFT, None), MenuKey::Stay(at(2, None)), "wraps");
        assert_eq!(menu_key(&b, at(0, None), VK_DOWN, None), MenuKey::Stay(at(0, Some(0))));
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_DOWN, None), MenuKey::Stay(at(0, Some(3))),
                   "the separator and the disabled item are skipped");
        assert_eq!(menu_key(&b, at(0, Some(3)), VK_DOWN, None), MenuKey::Stay(at(0, Some(0))), "wraps");
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_UP, None), MenuKey::Stay(at(0, Some(3))));
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_END, None), MenuKey::Stay(at(0, Some(3))));
        assert_eq!(menu_key(&b, at(0, Some(3)), VK_HOME, None), MenuKey::Stay(at(0, Some(0))));
        assert_eq!(menu_key(&b, at(0, Some(3)), VK_RIGHT, None), MenuKey::Stay(at(1, Some(0))),
                   "the next pull-down drops");
    }

    #[test]
    fn enter_mnemonics_and_escape() {
        let b = bar();
        let chose = |id, style| MenuKey::Choose(MenuItemRef { id, style });
        assert_eq!(menu_key(&b, at(0, Some(3)), VK_ENTER, None), chose(14, MIS_TEXT));
        assert_eq!(menu_key(&b, at(2, None), VK_ENTER, None), chose(3, MIS_TEXT), "an item without a pull-down");
        assert_eq!(menu_key(&b, at(0, None), 0, Some('e')), MenuKey::Stay(at(1, Some(0))));
        assert_eq!(menu_key(&b, at(0, Some(0)), 0, Some('X')), chose(14, MIS_TEXT));
        assert_eq!(menu_key(&b, at(0, Some(0)), 0, Some('d')), MenuKey::Stay(at(0, Some(0))),
                   "a disabled item's mnemonic does nothing");
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_ESC, None), MenuKey::Stay(at(0, None)));
        assert_eq!(menu_key(&b, at(0, None), VK_ESC, None), MenuKey::Leave);
        assert_eq!(menu_key(&b, at(0, Some(0)), VK_F10, None), MenuKey::Leave);
    }

    /// Only a chosen item with `MIA_NODISMISS` keeps its menu open, at any
    /// depth; a pull-down's own item never does.
    #[test]
    fn nodismiss_items_keep_the_menu_open() {
        let mut items = cascading();
        assert!(!keeps_open(&items, 43));
        items[1].children[1].children[0].attr |= MIA_NODISMISS;
        assert!(keeps_open(&items, 43), "in a cascade");
        assert!(!keeps_open(&items, 44), "only that item");
        items[1].attr |= MIA_NODISMISS;
        assert!(!keeps_open(&items, items[1].id), "an item with a pull-down is not chosen");
    }

    #[test]
    fn chosen_items_post_their_message() {
        let mp2 = super::super::pm_dialog::command_mp2(CMDSRC_MENU, false);
        assert_eq!(chosen_message(MenuItemRef { id: 5, style: MIS_TEXT }), (WM_COMMAND, 5, mp2));
        assert_eq!(chosen_message(MenuItemRef { id: 5, style: MIS_SYSCOMMAND }).0, WM_SYSCOMMAND);
        assert_eq!(chosen_message(MenuItemRef { id: 5, style: MIS_HELP }).0, WM_HELP);
    }

    // ── On a live window manager ────────────────────────────────────────

    struct Fx { l: Loader, client: u32, menu: u32 }

    fn fx() -> Fx {
        let l = Loader::new_mock();
        let (client, menu) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let menu = wm.create_window("#Menu".into(), frame, 0);
            let m = wm.get_window_mut(menu).unwrap();
            m.id = FID_MENU;
            m.menu_items = bar();
            wm.get_window_mut(frame).unwrap().menu_hwnd = menu;
            (client, menu)
        };
        Fx { l, client, menu }
    }

    impl Fx {
        /// A key for the client as it leaves the queue: (msg, mp1) delivered.
        fn key(&self, vk: u32, up: bool) -> (u32, u32, u32) {
            let fs = KC_VIRTUALKEY | if up { KC_KEYUP } else { 0 };
            let mut m = OS2Message { hwnd: self.client, msg: WM_CHAR, mp1: fs, mp2: vk << WM_CHAR_VKEY_SHIFT,
                                     time: 0, x: 0, y: 0, wide: None };
            self.l.translate_queued_accelerator(&mut m);
            (m.hwnd, m.msg, m.mp1)
        }
        fn mode(&self) -> Option<MenuMode> { self.l.menu_mode(self.menu) }
    }

    #[test]
    fn f10_starts_menu_mode_and_enter_chooses() {
        let f = fx();
        assert_eq!(f.key(VK_F10, false), (f.client, WM_SYSCOMMAND, SC_APPMENU));
        f.l.def_window_proc(1, f.client, WM_SYSCOMMAND, SC_APPMENU, CMDSRC_ACCELERATOR);
        assert_eq!(f.mode(), Some(at(0, None)), "the first item highlighted");
        assert_eq!(f.key(VK_F10, true).1, WM_NULL, "the menu takes the release");
        assert_eq!(f.key(VK_DOWN, false).1, WM_NULL);
        assert_eq!(f.mode(), Some(at(0, Some(0))));
        let open = f.l.shared.window_mgr.lock_or_recover().get_window(f.menu)
            .and_then(|w| w.control_state.get(&OPEN_ITEM_KEY).copied());
        assert_eq!(open, Some(1), "the pull-down is dropped");
        f.key(VK_DOWN, false);
        assert_eq!(f.key(VK_ENTER, false).1, WM_NULL, "the menu takes Enter");
        assert_eq!(f.mode(), None);
        // No window procedure to ask: WM_MENUSELECT's TRUE is assumed and
        // Exit's command posted.
        f.l.drain_owner_calls(|_| 1);
        let posted: Vec<_> = {
            let wm = f.l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.find_hmq_for_hwnd(f.client).unwrap()).unwrap();
            let mq = mq.lock_or_recover();
            mq.messages.iter().map(|m| (m.hwnd, m.msg, m.mp1)).collect()
        };
        assert!(posted.contains(&(f.client, WM_COMMAND, 14)), "Exit chosen: {posted:?}");
        let open = f.l.shared.window_mgr.lock_or_recover().get_window(f.menu)
            .and_then(|w| w.control_state.get(&OPEN_ITEM_KEY).copied());
        assert_eq!(open, None, "and the pull-down closed");
        assert_eq!(f.key(VK_DOWN, false).1, WM_CHAR, "keys go to the client again");
    }

    #[test]
    fn the_client_hears_init_select_and_end_and_its_reply_decides_the_post() {
        let f = fx();
        f.l.shared.window_mgr.lock_or_recover().get_window_mut(f.client).unwrap().pfn_wp = 0x5000;
        f.l.start_menu_mode(f.menu, false);
        f.key(VK_DOWN, false);
        f.key(VK_ENTER, false);
        let fid = FID_MENU & 0xFFFF;
        let made = f.l.drain_owner_calls(|msg| (msg != WM_MENUSELECT) as u32);
        let msgs: Vec<_> = made.iter().map(|&(o, m, mp1, mp2)| { assert_eq!((o, mp2), (f.client, f.menu)); (m, mp1) }).collect();
        assert_eq!(msgs, vec![
            (WM_INITMENU, fid), (WM_MENUSELECT, 1),           // menu mode: File highlighted
            (WM_INITMENU, 1), (WM_MENUSELECT, 11),             // File's pull-down: Open
            (WM_MENUSELECT, 11 | 1 << 16), (WM_MENUEND, fid),  // chosen
        ]);
        let posted = {
            let wm = f.l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.find_hmq_for_hwnd(f.client).unwrap()).unwrap();
            let mq = mq.lock_or_recover();
            mq.messages.iter().any(|m| m.msg == WM_COMMAND)
        };
        assert!(!posted, "the client returned FALSE: nothing posted");
    }

    #[test]
    fn owner_drawn_rows_are_drawn_again_when_the_highlight_moves() {
        let mut b = bar();
        b[0].children[0].style |= MIS_OWNERDRAW;
        let calls = transition_calls(&b, 0x8005, Some(at(0, None)), Some(at(0, Some(0))));
        assert!(calls.contains(&OwnerCallKind::DrawMenuItem { id: 11, hilite: Some(true) }), "{calls:?}");
        let calls = transition_calls(&b, 0x8005, Some(at(0, Some(0))), Some(at(0, Some(3))));
        assert!(calls.contains(&OwnerCallKind::DrawMenuItem { id: 11, hilite: Some(false) }), "{calls:?}");
        assert!(calls.contains(&OwnerCallKind::MenuSelect { id: 14, post: None }));
    }

    /// A bar item without a submenu is a command, for the mouse as for the
    /// keyboard; a disabled one does nothing, and does not open either.
    #[test]
    fn a_bar_item_without_a_submenu_is_a_command() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (_frame, menu, client, hmq) = menu_fixture(&loader, MIS_TEXT, 0);
        let set = |style: u16, attr: u16| {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(menu).unwrap();
            (w.menu_items[0].style, w.menu_items[0].attr) = (style, attr);
        };
        let click = || {
            loader.dispatch_builtin_control(menu, WM_BUTTON1DOWN, 6 | 5 << 16, 0);
            loader.drain_owner_calls(|_| 1);
            let wm = loader.shared.window_mgr.lock_or_recover();
            let commands: Vec<(u32, u32, u32)> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.drain(..)
                .filter(|m| m.msg == WM_COMMAND).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
            (wm.get_window(menu).unwrap().control_state.get(&OPEN_ITEM_KEY).copied().unwrap_or(0), commands)
        };
        set(MIS_TEXT | MIS_SUBMENU, MIA_DISABLED);
        assert_eq!(click(), (0, vec![]), "disabled: its pull-down stays closed");
        loader.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().menu_items[0].children.clear();
        set(MIS_TEXT | MIS_SUBMENU, 0);
        assert_eq!(click(), (1, vec![]), "an empty submenu opens");
        assert_eq!(click(), (0, vec![]));
        set(MIS_TEXT, 0);
        assert_eq!(click(), (0, vec![(client, 200, CMDSRC_MENU | 1 << 16)]));
        set(MIS_TEXT, MIA_DISABLED);
        assert_eq!(click(), (0, vec![]));
        set(MIS_TEXT | MIS_STATIC, 0);
        assert_eq!(click(), (0, vec![]), "for information only");
    }

    /// Alt with a bar item's letter opens its pull-down, a pull-down the
    /// pointer opened takes the keys, and usresumemenu goes on in one that
    /// was left open.
    #[test]
    fn the_keyboard_opens_and_takes_over_pull_downs() {
        let f = fx();
        let (letter, alt) = (|c: char| c as u32, KC_CHAR | KC_ALT);
        let key = |fs: u32, mp2: u32| {
            let mut m = OS2Message { hwnd: f.client, msg: WM_CHAR, mp1: fs, mp2, time: 0, x: 0, y: 0, wide: None };
            f.l.translate_queued_accelerator(&mut m);
            m.msg
        };
        assert_eq!(key(alt, letter('?')), WM_CHAR, "nobody's letter");
        assert_eq!(key(alt | KC_CTRL, letter('e')), WM_CHAR);
        assert_eq!(key(alt, letter('e')), WM_NULL);
        let open = f.mode().expect("the pull-down");
        assert_eq!(open.item, 1);
        assert!(open.row.is_some());
        // Left open, and gone on in.
        let send = |msg: u32, mp1: u32| f.l.dispatch_builtin_control(f.menu, msg, mp1, 0);
        send(MM_ENDMENUMODE, 0);
        assert_eq!(f.mode(), None);
        send(MM_STARTMENUMODE, 1 << 16);
        assert_eq!(f.mode(), Some(open), "resumed there");
        send(MM_ENDMENUMODE, 1);
        // The pointer's pull-down: the first Down shows the first row.
        f.l.shared.window_mgr.lock_or_recover().get_window_mut(f.menu).unwrap().control_state.insert(OPEN_ITEM_KEY, 2);
        assert_eq!(key(KC_VIRTUALKEY, VK_DOWN << 16), WM_NULL);
        assert_eq!(f.mode(), Some(open));
        assert_eq!(key(KC_VIRTUALKEY, VK_ESC << 16), WM_NULL);
        assert_eq!(f.mode().map(|m| m.row), Some(None), "Esc closes the pull-down");
    }

    #[test]
    fn a_lone_alt_toggles_menu_mode_but_alt_with_a_key_does_not() {
        let f = fx();
        assert_eq!(f.key(VK_ALT, false).1, WM_CHAR);
        assert_eq!(f.key(VK_ALT, true), (f.client, WM_SYSCOMMAND, SC_APPMENU));
        f.l.def_window_proc(1, f.client, WM_SYSCOMMAND, SC_APPMENU, CMDSRC_ACCELERATOR);
        assert!(f.mode().is_some());
        f.key(VK_ALT, false);
        assert_eq!(f.key(VK_ALT, true).1, WM_NULL);
        assert_eq!(f.mode(), None, "Alt again leaves");
        f.key(VK_ALT, false);
        f.key(VK_F4, false);
        assert_eq!(f.key(VK_ALT, true).1, WM_CHAR, "Alt+F4 is no lone Alt");
        // MM_STARTMENUMODE with fShowSubmenu, then a click elsewhere leaves.
        f.l.dispatch_builtin_control(f.menu, MM_STARTMENUMODE, 1, 0);
        assert_eq!(f.mode(), Some(at(0, Some(0))));
        let mut click = OS2Message { hwnd: f.client, msg: WM_BUTTON1DOWN, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None };
        f.l.translate_queued_accelerator(&mut click);
        assert_eq!((click.msg, f.mode()), (WM_BUTTON1DOWN, None));
    }

    /// dispatch_builtin_control #Menu WM_BUTTON1DOWN must toggle the open-item
    /// state when clicking a top-level SUBMENU item, and must post WM_COMMAND
    /// to the client window when a child item is clicked.
    #[test]
    fn test_menu_bar_click_opens_submenu_and_posts_command() {
        menu_click_posts_command(0);
    }

    /// An `MIA_NODISMISS` item posts its command and leaves its pull-down
    /// open (PM Reference, menu item attributes).
    #[test]
    fn a_nodismiss_item_posts_its_command_and_stays_open() {
        menu_click_posts_command(super::super::constants::MIA_NODISMISS);
    }

    /// A click on the bar ends the keyboard's menu mode: the item that was
    /// lit is drawn plain by its owner, found by its identity though an
    /// item came before it.
    #[test]
    fn a_click_on_the_bar_unlights_the_keyboards_item() {
        use super::super::constants::{MIS_OWNERDRAW, MIS_TEXT, WM_BUTTON1DOWN};
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let (_frame, menu, _client, _hmq) = menu_fixture(&loader, MIS_TEXT, 0);
        let id = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let first = &mut wm.get_window_mut(menu).unwrap().menu_items[0];
            first.style |= MIS_OWNERDRAW;
            first.id
        };
        let drawn = || {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            std::mem::take(&mut wm.owner_calls).into_iter().filter(|c| matches!(c.kind, OwnerCallKind::DrawMenuItem { hilite: Some(_), .. })).map(|c| c.kind).collect::<Vec<_>>()
        };
        loader.start_menu_mode(menu, false);
        assert_eq!(drawn(), [OwnerCallKind::DrawMenuItem { id, hilite: Some(true) }]);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let items = &mut wm.get_window_mut(menu).unwrap().menu_items;
            items.insert(0, MenuItem { id: 999, style: MIS_TEXT, text: "New".into(), ..MenuItem::default() });
        }
        loader.dispatch_builtin_control(menu, WM_BUTTON1DOWN, 395 | 5 << 16, 0);
        assert_eq!(drawn(), [OwnerCallKind::DrawMenuItem { id, hilite: Some(false) }]);
    }

    /// The pointer over an open pull-down highlights the row under it:
    /// an owner-drawn row is redrawn highlighted, the one it leaves
    /// redrawn plain, and WM_MENUSELECT names the new item; a move within
    /// the same row, or onto nothing, changes nothing (pm_menubar.rs).
    #[test]
    fn the_pointer_highlights_pull_down_rows() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{WM_BUTTON1DOWN, WM_MOUSEMOVE, MIS_TEXT, MIS_OWNERDRAW};
        use super::super::pm_owner::OwnerCallKind;
        use super::super::pm_menubar::HOVER_ROW_KEY;
        let at = |x: i16, y: i16| u32::from(x as u16) | u32::from(y as u16) << 16;
        let loader = Loader::new_mock();
        let (_frame, menu, _client, _hmq) = menu_fixture(&loader, MIS_TEXT | MIS_OWNERDRAW, 0);
        loader.dispatch_builtin_control(menu, WM_BUTTON1DOWN, 6 | (5 << 16), 0);
        let take = || {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            std::mem::take(&mut wm.owner_calls).into_iter().map(|c| c.kind).collect::<Vec<_>>()
        };
        let hover = || loader.shared.window_mgr.lock_or_recover().get_window(menu).unwrap()
            .control_state.get(&HOVER_ROW_KEY).copied().unwrap_or(0);
        take();
        // Rows of 16 pels below the bar's bottom at 440: About [424, 440), Exit [408, 424).
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, at(6, -10), 0);
        assert_eq!(hover(), 1, "About highlighted");
        assert_eq!(take(), vec![OwnerCallKind::MenuSelect { id: 201, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, at(8, -12), 0);
        assert!(take().is_empty(), "the same row: nothing");
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, at(6, -25), 0);
        assert_eq!(hover(), 2, "Exit highlighted");
        assert_eq!(take(), vec![OwnerCallKind::DrawMenuItem { id: 202, hilite: Some(true) },
                                OwnerCallKind::MenuSelect { id: 202, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, at(6, -10), 0);
        assert_eq!(take(), vec![OwnerCallKind::DrawMenuItem { id: 202, hilite: Some(false) },
                                OwnerCallKind::MenuSelect { id: 201, post: None }]);
        loader.dispatch_builtin_control(menu, WM_MOUSEMOVE, at(600, -240), 0);
        assert!(take().is_empty() && hover() == 1, "off the pull-down the highlight stays");
        loader.close_pulldown(menu);
        assert_eq!(hover(), 0, "a closed pull-down has none");
    }

    /// A frame (cy 480) with a client and a menu bar (y 440, cy 20) whose
    /// "File" (200) holds "About" (201) and "Exit" (202, `exit_style`,
    /// `exit_attr`): (frame, menu, client, queue).
    fn menu_fixture(loader: &Loader, exit_style: u16, exit_attr: u16) -> (u32, u32, u32, u32) {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{MIS_SUBMENU, MIS_TEXT, menu_bar_height, chrome_title_height};
        use super::super::pm_types::MenuItem;
        // Build: frame (cy=480) → menu window (y=440, cy=20) with one SUBMENU "File"
        //        containing two children: "About" (id=201) and "Exit" (id=202).
        //        Menu sits just below the title bar: y = frame_cy - chrome_title_height() - menu_bar_height().
        //        Also create a client window so frame_to_client resolves.
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("TestClass".to_string(), 0, hmq);
            let client = wm.create_window("TestClass".to_string(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let menu = wm.create_window("#Menu".to_string(), frame, hmq);
            // Position frame and menu windows
            let frame_cy = 480i32;
            wm.get_window_mut(frame).unwrap().cy = frame_cy;
            wm.get_window_mut(menu).unwrap().y = frame_cy - chrome_title_height() - menu_bar_height() as i32;
            wm.get_window_mut(menu).unwrap().cy = menu_bar_height() as i32;
            wm.get_window_mut(menu).unwrap().cx = 640;
            wm.get_window_mut(frame).unwrap().menu_hwnd = menu;
            // Load items: "~File" SUBMENU with two children
            let file_item = MenuItem {
                id: 200, style: MIS_TEXT | MIS_SUBMENU, attr: 0,
                text: "~File".to_string(),
                children: vec![
                    MenuItem { id: 201, style: MIS_TEXT, attr: 0, text: "~About".to_string(), children: vec![], ..Default::default() },
                    MenuItem { id: 202, style: exit_style, attr: exit_attr, text: "Exit".to_string(), children: vec![], ..Default::default() },
                ],
                ..Default::default()
            };
            wm.get_window_mut(menu).unwrap().menu_items = vec![file_item];
            (frame, menu, client, hmq)
        }
    }

    /// Open "File" with a click, click "Exit" (attributes `exit_attr`):
    /// the command is posted; the pull-down closes unless `MIA_NODISMISS`.
    fn menu_click_posts_command(exit_attr: u16) {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{WM_BUTTON1DOWN, WM_COMMAND};

        let loader = Loader::new_mock();
        let (_frame_hwnd, menu_hwnd, client_hwnd, hmq) = menu_fixture(&loader, super::super::constants::MIS_TEXT, exit_attr);

        // (Points are the menu's own, whose bottom is at 440 in the frame.)
        // --- Step 1: click on "File" in the menu bar (x=6, y=5, in the frame 445) ---
        // item_x starts at x+4 = 0+4 = 4; "File" label_w = 4*8+8 = 40 (stripping ~)
        // click_x=6 is within [4, 44), click_y=445 >= y=440 (menu bar occupies [440,460))
        let mp1_bar: u32 = 6u32 | (5u32 << 16);
        let res = loader.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, mp1_bar, 0);
        assert!(matches!(res, ApiResult::Normal(0)));
        // open_item should now be 1 (1-based index 0)
        let open_item = loader.shared.window_mgr.lock_or_recover()
            .get_window(menu_hwnd).unwrap()
            .control_state.get(&super::super::pm_menubar::OPEN_ITEM_KEY).copied().unwrap_or(0);
        assert_eq!(open_item, 1, "open_item should be 1 after clicking File");

        // --- Step 2: click on "Exit" (child index 1) in the dropdown ---
        // Dropdown y range: [y - 2*16, y] = [440 - 32, 440] = [408, 440]
        // Exit is child index 1: item_y range [440 - 32, 440 - 16] = [408, 424]
        // Click at (x=6, y=415) → child_idx = (440-1-415)/16 = 24/16 = 1 → Exit (id=202)
        let mp1_drop: u32 = 6u32 | (-25i16 as u16 as u32) << 16;
        let res = loader.dispatch_builtin_control(menu_hwnd, WM_BUTTON1DOWN, mp1_drop, 0);
        assert!(matches!(res, ApiResult::Normal(0)));
        // Dropdown should be closed
        let open_item = loader.shared.window_mgr.lock_or_recover()
            .get_window(menu_hwnd).unwrap()
            .control_state.get(&super::super::pm_menubar::OPEN_ITEM_KEY).copied().unwrap_or(0);
        let keeps = exit_attr & super::super::constants::MIA_NODISMISS != 0;
        assert_eq!(open_item, u32::from(keeps), "the pull-down closes after Exit unless MIA_NODISMISS");
        // WM_MENUSELECT(TRUE) decides; without a window procedure the
        // command is posted (pm_menubar.rs).
        loader.drain_owner_calls(|_| 1);
        // WM_COMMAND with id=202 should be in the client's message queue
        let mq_arc = loader.shared.window_mgr.lock_or_recover()
            .get_mq(hmq).expect("mq should exist");
        let mq = mq_arc.lock_or_recover();
        let cmd_msg = mq.messages.iter().find(|m| m.msg == WM_COMMAND);
        assert!(cmd_msg.is_some(), "WM_COMMAND should be posted");
        let cmd = cmd_msg.unwrap();
        assert_eq!(cmd.hwnd, client_hwnd);
        // CMDMSG: mp1 = command id, mp2 = MPFROM2SHORT(source, fPointer).
        assert_eq!(cmd.mp1, 202); // Exit
        assert_eq!(cmd.mp2, super::super::constants::CMDSRC_MENU | (1 << 16), "menu, by the pointer");
    }
}
