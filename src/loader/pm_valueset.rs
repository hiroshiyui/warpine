// SPDX-License-Identifier: GPL-3.0-or-later

//! The value set control (`WC_VALUESET`, `<pmstddlg.h>`): a grid of
//! `VSCDATA.usRowCount` × `usColumnCount` items — bit maps, icons, texts,
//! RGB colours or colour indices — of which one is selected (PM Reference
//! "Value Set Control Window Processing", PM Guide "Value Set Controls").
//!
//! Items are addressed `MPFROM2SHORT(row, column)`, both from 1; rows run
//! from the top, columns from the left (from the right with
//! `VS_RIGHTTOLEFT`). An item's type is its `VIA_*` type attribute — one of
//! `VIA_BITMAP` (the default), `VIA_ICON`, `VIA_TEXT`, `VIA_RGB`,
//! `VIA_COLORINDEX` —, taken at creation from the `VS_*` type style, plus the
//! flags `VIA_OWNERDRAW`, `VIA_DISABLED` (unavailable-state emphasis, cannot
//! be selected though the cursor reaches it), `VIA_DRAGGABLE`,
//! `VIA_DROPONABLE` (whether it takes part in drags, `pm_drag.rs`).
//! Each item fills a cell of the window divided by rows and columns until
//! `VM_SETMETRICS(VMA_ITEMSIZE)` fixes its size; the spacing between items
//! is 0 until `VMA_ITEMSPACING` sets it. Around each item the control keeps
//! room for its emphasis: the selected item has a black box, the selection
//! cursor of a focused value set is a dotted outline.
//!
//! Messages: `VM_SETITEM` / `VM_QUERYITEM` (a text item takes a string and
//! answers through a `VSTEXT`), `VM_SETITEMATTR` / `VM_QUERYITEMATTR`,
//! `VM_SELECTITEM` / `VM_QUERYSELECTEDITEM`, `VM_SETMETRICS` /
//! `VM_QUERYMETRICS`. Notifications (`WM_CONTROL`): `VN_SELECT` and
//! `VN_ENTER` with `MPFROM2SHORT(row, column)` of the selection cursor,
//! `VN_SETFOCUS` / `VN_KILLFOCUS` with the value set (PM Reference,
//! "WM_CONTROL (in Value Set Controls)").
//!
//! Input: a click selects the item under the pointer, a double click (or
//! Enter) sends `VN_ENTER`; the arrow keys move the cursor and select the
//! item reached ("automatic selection"), Home / End go to the first / last
//! item of the row, Ctrl+Home / Ctrl+End to the top-left / bottom-right
//! item, PageUp / PageDown to the top / bottom row; left and right are
//! mirrored with `VS_RIGHTTOLEFT` (PM Guide), and so are Home and End
//! ("Home is the rightmost column"). A text item's mnemonic selects it with
//! `VS_TEXT`. A new size of the window brings the default sizes and spacing
//! back.
//!
//! Owner drawing (`pm_owner.rs`; the PM Reference's value set
//! `WM_DRAWITEM`): the owner gets `WM_DRAWITEM` with an `OWNERITEM` whose
//! `fsState` holds the value set's style flags, `fsAttribute` the item's
//! attributes, `rclItem` the part in window coordinates and `idItem` the
//! part. A `VS_OWNERDRAW` value set asks for the area its grid leaves over
//! on the top and right sides (`VDA_SURROUNDING`, one call per strip), its
//! background between the items (`VDA_BACKGROUND`, the grid) and each
//! item's background (`VDA_ITEMBACKGROUND`, the item's cell, `hItem` =
//! `MPFROM2SHORT(row, column)`); a `VIA_OWNERDRAW` item is drawn by the
//! owner (`VDA_ITEM`, the item). TRUE keeps the owner's drawing; FALSE has
//! the control draw it. The grid lies at the bottom left inside the border.
//!
//! Unverified (the documents are silent): the surrounding as two strips (the
//! top across the whole width, the right one the grid's height), the order
//! of the calls (surrounding, background, then each item's background and
//! the item), an item's background being its cell with the emphasis room,
//! the emphasis sizes and colours,
//! the border width, the 1 × 1 grid without `VSCDATA`, `VN_SELECT` also
//! for `VM_SELECTITEM` and for every click on an enabled item, Enter going
//! on to the owner after `VN_ENTER`, no wrapping of the arrow keys at the
//! edges, the cursor drawn only while the value set has the focus.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_types::{default_color, WindowManager};
use super::{ApiResult, Loader, MutexExt, Painter, CONTROL_BORDER_COLOR, CONTROL_LINE_H, CONTROL_TEXT_COLOR};
use crate::gui::font;
use crate::gui::pointer::PointerShape;
use crate::gui::surface::{DrawOp, Mix, Pattern};

pub(super) const CLASS_VALUESET: &str = "WC_VALUESET";

// The bound on hostile `VSCDATA` and its decoder are pure, in pm_records
// (fuzzed, round five, P5).
pub use super::pm_records::controls::parse_vscdata;
#[cfg(test)]
use super::pm_records::controls::MAX_VALUESET_ITEMS;
/// Largest item size or spacing `VM_SETMETRICS` takes (Warpine's bound).
const MAX_METRIC: u32 = 1024;
/// Smallest item size: "cannot be less than 2" (`VM_SETMETRICS`).
const MIN_ITEM_SIZE: u32 = 2;
/// Room around an item for the selection box and the cursor (unverified).
pub(super) const EMPHASIS: i32 = 4;
/// Width of the selection box, just outside the item (unverified).
const SELECT_BOX_W: i32 = 2;
/// Inset of the `VS_BORDER` border (unverified).
const BORDER_W: i32 = 2;
/// Line mask of the dotted cursor outline.
const DOTTED: u16 = 0xAAAA;
/// The parts of the area surrounding the grid ([`Layout::surrounding`]).
pub(super) const SURROUNDING_TOP: u8 = 0;
pub(super) const SURROUNDING_RIGHT: u8 = 1;
/// The type attributes; exactly one is set on an item.
const TYPE_ATTRS: u16 = VIA_BITMAP | VIA_ICON | VIA_TEXT | VIA_RGB | VIA_COLORINDEX;
/// Every attribute there is.
const ATTRS: u16 = TYPE_ATTRS | VIA_OWNERDRAW | VIA_DISABLED | VIA_DRAGGABLE | VIA_DROPONABLE;
/// The largest RGB value: an item of a larger one is blank.
const MAX_RGB: u32 = 0x00FF_FFFF;

/// One item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VsItem {
    /// `VIA_*` attributes.
    pub attr: u16,
    /// Bit map / pointer handle, RGB colour or colour index.
    pub value: u32,
    /// The text of a text item.
    pub text: String,
}

impl VsItem {
    pub fn kind(&self) -> u16 {
        self.attr & TYPE_ATTRS
    }
}

/// A value set's items, selection and metrics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValueSetState {
    pub rows: u16,
    pub cols: u16,
    /// Row by row from the top.
    pub items: Vec<VsItem>,
    /// Selected item and selection cursor, `(row, column)` from 1.
    pub selected: (u16, u16),
    pub cursor: (u16, u16),
    /// `VMA_ITEMSIZE`; `None` = the window divided by rows and columns.
    pub item_size: Option<(i32, i32)>,
    /// `VMA_ITEMSPACING` (horizontal, vertical).
    pub spacing: (i32, i32),
}

/// The type attribute of items in a value set of `style`.
pub fn default_kind(style: u32) -> u16 {
    if style & VS_TEXT != 0 {
        VIA_TEXT
    } else if style & VS_RGB != 0 {
        VIA_RGB
    } else if style & VS_COLORINDEX != 0 {
        VIA_COLORINDEX
    } else if style & VS_ICON != 0 {
        VIA_ICON
    } else {
        VIA_BITMAP
    }
}

impl ValueSetState {
    pub fn new((rows, cols): (u16, u16), style: u32) -> ValueSetState {
        ValueSetState {
            rows, cols,
            items: vec![VsItem { attr: default_kind(style), ..Default::default() }; rows as usize * cols as usize],
            selected: (1, 1),
            cursor: (1, 1),
            ..Default::default()
        }
    }

    /// The index of item `(row, col)`, if there is one.
    pub fn index(&self, (row, col): (u16, u16)) -> Option<usize> {
        ((1..=self.rows).contains(&row) && (1..=self.cols).contains(&col))
            .then(|| (row - 1) as usize * self.cols as usize + (col - 1) as usize)
    }

    pub fn item(&self, at: (u16, u16)) -> Option<&VsItem> {
        self.items.get(self.index(at)?)
    }

    pub fn item_mut(&mut self, at: (u16, u16)) -> Option<&mut VsItem> {
        let i = self.index(at)?;
        self.items.get_mut(i)
    }

    /// Whether item `at` exists and can be selected.
    pub fn selectable(&self, at: (u16, u16)) -> bool {
        self.item(at).is_some_and(|i| i.attr & VIA_DISABLED == 0)
    }

    /// `VM_SETITEMATTR`: set (`on`) or clear `attr` on item `at`. A type
    /// attribute replaces the item's type (only one may be given); clearing
    /// the type leaves the default, `VIA_BITMAP`. FALSE for a missing item,
    /// an unknown attribute or several types at once.
    pub fn set_attr(&mut self, at: (u16, u16), attr: u16, on: bool) -> bool {
        let kind = attr & TYPE_ATTRS;
        if kind.count_ones() > 1 || attr & !ATTRS != 0 {
            return false;
        }
        let Some(item) = self.item_mut(at) else { return false };
        if on {
            if kind != 0 {
                item.attr &= !TYPE_ATTRS;
            }
            item.attr |= attr;
        } else {
            item.attr &= !attr;
            if item.kind() == 0 {
                item.attr |= VIA_BITMAP;
            }
        }
        true
    }

    /// The next text item after the cursor whose mnemonic is `ch`, one that
    /// can be selected.
    fn mnemonic_item(&self, ch: char) -> Option<(u16, u16)> {
        let n = self.items.len();
        let at = self.index(self.cursor).map_or(0, |i| i + 1);
        (0..n).map(|i| (at + i) % n).find(|&i| {
            let item = &self.items[i];
            item.kind() == VIA_TEXT && item.attr & VIA_DISABLED == 0
                && super::pm_dialog::mnemonic(&item.text).is_some_and(|m| m.to_lowercase().eq(ch.to_lowercase()))
        }).map(|i| ((i / self.cols as usize) as u16 + 1, (i % self.cols as usize) as u16 + 1))
    }
}

/// A key's move of the selection cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    /// Towards the visual left / right.
    Left,
    Right,
    RowStart,
    RowEnd,
    First,
    Last,
    TopRow,
    BottomRow,
}

/// Where `m` takes the cursor at `(row, col)` in a `rows` × `cols` grid;
/// columns are numbered from the right when `rtl`. Moves stop at the edges.
pub fn moved((row, col): (u16, u16), rows: u16, cols: u16, rtl: bool, m: Move) -> (u16, u16) {
    // Column steps in numbering terms: the visual left is the next column
    // number right to left.
    let (left, right): (i32, i32) = if rtl { (1, -1) } else { (-1, 1) };
    let col_by = |d: i32| (col as i32 + d).clamp(1, cols as i32) as u16;
    // Home is the first column, the rightmost one right to left.
    let (first_col, last_col) = (1, cols);
    match m {
        Move::Up => (row.saturating_sub(1).max(1), col),
        Move::Down => ((row + 1).min(rows), col),
        Move::Left => (row, col_by(left)),
        Move::Right => (row, col_by(right)),
        Move::RowStart => (row, first_col),
        Move::RowEnd => (row, last_col),
        Move::First => (1, first_col),
        Move::Last => (rows, last_col),
        Move::TopRow => (1, col),
        Move::BottomRow => (rows, col),
    }
}

/// Where the items of a value set lie (slider coordinates of the control,
/// origin bottom-left).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub cx: i32,
    pub cy: i32,
    pub border: i32,
    pub rows: u16,
    pub cols: u16,
    pub rtl: bool,
    pub item_w: i32,
    pub item_h: i32,
    pub sx: i32,
    pub sy: i32,
}

impl Layout {
    pub fn new(s: &ValueSetState, style: u32, cx: i32, cy: i32) -> Layout {
        let border = if style & VS_BORDER != 0 { BORDER_W } else { 0 };
        let (sx, sy) = s.spacing;
        let (cols, rows) = (s.cols.max(1) as i32, s.rows.max(1) as i32);
        let (item_w, item_h) = s.item_size.unwrap_or_else(|| {
            let cell = |len: i32, n: i32, sp: i32| (len - 2 * border - (n - 1) * sp) / n;
            ((cell(cx, cols, sx) - 2 * EMPHASIS).max(MIN_ITEM_SIZE as i32),
             (cell(cy, rows, sy) - 2 * EMPHASIS).max(MIN_ITEM_SIZE as i32))
        });
        Layout { cx, cy, border, rows: s.rows, cols: s.cols, rtl: style & VS_RIGHTTOLEFT != 0,
                 item_w, item_h, sx, sy }
    }

    fn cell_w(&self) -> i32 { self.item_w + 2 * EMPHASIS }
    fn cell_h(&self) -> i32 { self.item_h + 2 * EMPHASIS }

    /// Width and height of the grid: every cell and the spacing between.
    fn grid_size(&self) -> (i32, i32) {
        let (cols, rows) = (self.cols.max(1) as i32, self.rows.max(1) as i32);
        (cols * self.cell_w() + (cols - 1) * self.sx, rows * self.cell_h() + (rows - 1) * self.sy)
    }

    /// The top of the grid. It sits at the bottom left inside the border:
    /// what its size leaves over lies "on the top and right sides" (the PM
    /// Reference's value set `WM_DRAWITEM`); a grid taller than the window
    /// keeps its top rows in it.
    fn grid_top(&self) -> i32 {
        (self.border + self.grid_size().1).min(self.cy - self.border)
    }

    /// The grid as `(left, bottom, right, top)`, right and top exclusive:
    /// the value set's background, the area between the items.
    pub fn grid(&self) -> (i32, i32, i32, i32) {
        let (w, h) = self.grid_size();
        let top = self.grid_top();
        (self.border, top - h, self.border + w, top)
    }

    /// Part `part` of the area surrounding the grid (`VDA_SURROUNDING`),
    /// `(left, bottom, right, top)`, right and top exclusive: the strip
    /// above the grid ([`SURROUNDING_TOP`], the whole width inside the
    /// border) or right of it ([`SURROUNDING_RIGHT`], the grid's height).
    /// `None` when the grid leaves none there.
    pub fn surrounding(&self, part: u8) -> Option<(i32, i32, i32, i32)> {
        let (_, b, r, t) = self.grid();
        let (right, top) = (self.cx - self.border, self.cy - self.border);
        let rect = match part {
            SURROUNDING_TOP => (self.border, t, right, top),
            SURROUNDING_RIGHT => (r, b.max(self.border), right, t),
            _ => return None,
        };
        (rect.0 < rect.2 && rect.1 < rect.3).then_some(rect)
    }

    /// The item `(row, col)` as `(x, y, w, h)` in the control.
    pub fn item_rect(&self, (row, col): (u16, u16)) -> (i32, i32, i32, i32) {
        let vis = if self.rtl { self.cols as i32 - col as i32 } else { col as i32 - 1 };
        let x = self.border + vis * (self.cell_w() + self.sx) + EMPHASIS;
        let top = self.grid_top() - (row as i32 - 1) * (self.cell_h() + self.sy) - EMPHASIS;
        (x, top - self.item_h, self.item_w, self.item_h)
    }

    /// The cell of item `(row, col)` (the item and its emphasis room) as
    /// `(left, bottom, right, top)`, right and top exclusive: its
    /// background (`VDA_ITEMBACKGROUND`).
    pub fn cell_rect(&self, at: (u16, u16)) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.item_rect(at);
        (x - EMPHASIS, y - EMPHASIS, x + w + EMPHASIS, y + h + EMPHASIS)
    }

    /// The item whose cell (item and emphasis room) holds `(x, y)`.
    pub fn item_at(&self, (x, y): (i32, i32)) -> Option<(u16, u16)> {
        let (dx, dy) = (x - self.border, self.grid_top() - 1 - y);
        if dx < 0 || dy < 0 {
            return None;
        }
        let (pw, ph) = (self.cell_w() + self.sx, self.cell_h() + self.sy);
        if dx % pw >= self.cell_w() || dy % ph >= self.cell_h() {
            return None;
        }
        let (vis, row) = (dx / pw, dy / ph + 1);
        if vis >= self.cols as i32 || row > self.rows as i32 {
            return None;
        }
        let col = if self.rtl { self.cols as i32 - vis } else { vis + 1 };
        Some((row as u16, col as u16))
    }
}

/// `MPFROM2SHORT(row, col)`.
fn rc(at: (u16, u16)) -> u32 {
    at.0 as u32 | ((at.1 as u32) << 16)
}

/// `(row, col)` of `MPFROM2SHORT(row, col)`.
fn at_of(mp: u32) -> (u16, u16) {
    (mp as u16, (mp >> 16) as u16)
}

/// Signed position of a mouse message's mp1.
fn mouse_pos(mp1: u32) -> (i32, i32) {
    ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32)
}

impl WindowManager {
    fn valueset_mut(&mut self, hwnd: u32) -> Option<&mut ValueSetState> {
        self.get_window_mut(hwnd)?.valueset.as_deref_mut()
    }

    /// Give a new value set `hwnd` its grid from `VSCDATA` bytes `ctl`.
    pub fn build_valueset(&mut self, hwnd: u32, ctl: &[u8]) {
        let Some(w) = self.get_window_mut(hwnd) else { return };
        if w.class_name != CLASS_VALUESET || w.valueset.is_some() {
            return;
        }
        w.valueset = Some(Box::new(ValueSetState::new(parse_vscdata(ctl), w.style)));
    }

    /// Give a new slider or value set its state from control data `ctl`.
    pub fn build_slider_or_valueset(&mut self, hwnd: u32, ctl: &[u8]) {
        self.build_slider(hwnd, ctl);
        self.build_valueset(hwnd, ctl);
    }
}

impl Loader {
    /// `WinCreateWindow` made `hwnd`: a slider or value set reads its
    /// control data (`SLDCDATA` / `VSCDATA`) at guest address `pctl`, as
    /// many bytes as its `cbSize` gives (at most `MAX_DLG_CTL_DATA`).
    pub(super) fn init_slider_or_valueset(&self, hwnd: u32, pctl: GuestPtr) {
        let is_ours = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .is_some_and(|w| w.class_name == CLASS_VALUESET || w.class_name == super::pm_slider::CLASS_SLIDER);
        if !is_ours {
            return;
        }
        let ctl = if pctl.is_null() {
            Vec::new()
        } else {
            let cb = self.read_at::<u32>(pctl).unwrap_or(0) as usize;
            self.read_bytes_at(pctl, cb.min(super::pm_dialog::MAX_DLG_CTL_DATA)).unwrap_or_default()
        };
        self.shared.window_mgr.lock_or_recover().build_slider_or_valueset(hwnd, &ctl);
    }

    /// Style, size and a copy of the state of value set `hwnd`.
    fn valueset_info(&self, hwnd: u32) -> Option<(u32, i32, i32, ValueSetState)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        Some((w.style, w.cx, w.cy, w.valueset.as_deref()?.clone()))
    }

    fn update_valueset<R>(&self, hwnd: u32, f: impl FnOnce(&mut ValueSetState) -> R) -> Option<R> {
        self.shared.window_mgr.lock_or_recover().valueset_mut(hwnd).map(f)
    }

    /// Move the cursor of `hwnd` to `at` and select the item there if it can
    /// be; the owner is told `VN_SELECT` when it was selected.
    fn valueset_select(&self, hwnd: u32, at: (u16, u16)) -> bool {
        let selected = self.update_valueset(hwnd, |s| {
            s.index(at)?;
            s.cursor = at;
            let ok = s.selectable(at);
            if ok {
                s.selected = at;
            }
            Some(ok)
        }).flatten();
        let Some(selected) = selected else { return false };
        self.repaint_control(hwnd);
        if selected {
            self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, VN_SELECT, rc(at));
        }
        selected
    }

    /// The `VM_*` messages and the value set's input. `None` for messages
    /// left to the generic handling.
    pub(super) fn valueset_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        // The pointer passing over: nothing to look at the items for.
        if msg == WM_MOUSEMOVE { return None; }
        let (style, cx, cy, s) = self.valueset_info(hwnd)?;
        let lay = Layout::new(&s, style, cx, cy);
        let ok = |b: bool| ApiResult::Normal(b as u32);
        // A refused message: its answer, with the error for WinGetLastError.
        let fail = |code: u32, answer: i32| { self.message_error(code); ApiResult::Normal(answer as u32) };
        const BAD: u32 = PMERR_INVALID_PARAMETERS;
        const RANGE: u32 = PMERR_PARAMETER_OUT_OF_RANGE;
        const ERR: i32 = VSERR_INVALID_PARAMETERS;
        let at = at_of(mp1);
        Some(match msg {
            WM_BUTTON1DOWN => {
                if style & WS_DISABLED != 0 {
                    return Some(ok(false));
                }
                self.set_focus_window(hwnd);
                match lay.item_at(mouse_pos(mp1)) {
                    Some(item) => ok(self.valueset_select(hwnd, item)),
                    None => ok(true),
                }
            }
            WM_BUTTON1DBLCLK => {
                if style & WS_DISABLED == 0
                    && let Some(item) = lay.item_at(mouse_pos(mp1))
                    && s.selectable(item)
                {
                    self.valueset_select(hwnd, item);
                    self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, VN_ENTER, rc(item));
                }
                ok(true)
            }
            WM_CHAR => ok(self.valueset_char(hwnd, style, &s, mp1, mp2)),
            // Help (F1, WM_HELP): the owner hears VN_HELP with the
            // selection cursor's row and column.
            WM_HELP => {
                self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, VN_HELP, rc(s.cursor));
                ok(true)
            }
            WM_SIZE => {
                self.update_valueset(hwnd, |s| (s.item_size, s.spacing) = (None, (0, 0)));
                self.repaint_control(hwnd);
                ok(false)
            }
            super::pm_drag::WM_BEGINDRAG if style & WS_DISABLED == 0 => ok(self.valueset_init_drag(hwnd, &lay, &s, mp1)),
            // mp2 = the item: a handle, colour or index, or a text item's PSZ.
            VM_SETITEM => {
                let Some(item) = s.item(at) else { return Some(fail(RANGE, 0)) };
                let text = if item.kind() == VIA_TEXT {
                    let Some(t) = self.part_text(hwnd, super::we_exec::message_pointer(2, mp2)) else { return Some(fail(BAD, 0)) };
                    t
                } else {
                    String::new()
                };
                self.update_valueset(hwnd, |s| if let Some(i) = s.item_mut(at) {
                    i.value = mp2;
                    i.text = text;
                });
                self.repaint_control(hwnd);
                ok(true)
            }
            // A text item answers through the VSTEXT at mp2.
            VM_QUERYITEM => {
                let Some(item) = s.item(at) else { return Some(fail(RANGE, ERR)) };
                if item.kind() != VIA_TEXT {
                    return Some(ApiResult::Normal(item.value));
                }
                let cp = self.window_codepage(hwnd);
                let bytes = super::codepage::cp_encode(&item.text, cp);
                if mp2 == 0 {
                    return Some(ApiResult::Normal(bytes.len() as u32));
                }
                // The VSTEXT at the program's width.
                let Some(n) = self.text_query_out((&bytes, cp), 2, mp2) else { return Some(fail(BAD, ERR)) };
                ApiResult::Normal(n)
            }
            // mp2 = MPFROM2SHORT(attributes, fSet).
            VM_SETITEMATTR => {
                if s.item(at).is_none() { return Some(fail(RANGE, 0)); }
                let set = self.update_valueset(hwnd, |s| s.set_attr(at, mp2 as u16, mp2 >> 16 != 0)).unwrap_or(false);
                if !set { return Some(fail(BAD, 0)); }
                self.repaint_control(hwnd);
                ok(true)
            }
            VM_QUERYITEMATTR => match s.item(at) {
                Some(i) => ApiResult::Normal(i.attr as u32),
                None => fail(RANGE, ERR),
            },
            VM_SELECTITEM => {
                if s.item(at).is_none() { return Some(fail(RANGE, 0)); }
                if !s.selectable(at) { return Some(fail(BAD, 0)); }
                ok(self.valueset_select(hwnd, at))
            }
            VM_QUERYSELECTEDITEM => ApiResult::Normal(rc(s.selected)),
            // mp1 = VMA_*, mp2 = MPFROM2SHORT(width / horizontal, height / vertical).
            VM_SETMETRICS => {
                let (a, b) = (mp2 & 0xFFFF, mp2 >> 16);
                if !matches!(mp1 & 0xFFFF, VMA_ITEMSIZE | VMA_ITEMSPACING) { return Some(fail(BAD, 0)); }
                let set = match mp1 & 0xFFFF {
                    VMA_ITEMSIZE if (MIN_ITEM_SIZE..=MAX_METRIC).contains(&a)
                        && (MIN_ITEM_SIZE..=MAX_METRIC).contains(&b) =>
                        self.update_valueset(hwnd, |s| s.item_size = Some((a as i32, b as i32))).is_some(),
                    VMA_ITEMSPACING if a <= MAX_METRIC && b <= MAX_METRIC =>
                        self.update_valueset(hwnd, |s| s.spacing = (a as i32, b as i32)).is_some(),
                    _ => false,
                };
                if !set { return Some(fail(RANGE, 0)); }
                self.repaint_control(hwnd);
                ok(true)
            }
            VM_QUERYMETRICS => match mp1 & 0xFFFF {
                VMA_ITEMSIZE => ApiResult::Normal(rc((lay.item_w as u16, lay.item_h as u16))),
                VMA_ITEMSPACING => ApiResult::Normal(rc((lay.sx as u16, lay.sy as u16))),
                _ => fail(BAD, ERR),
            },
            _ => return None,
        })
    }

    /// `VN_INITDRAG` for a drag starting at value-set point `mp1` on a
    /// `VIA_DRAGGABLE` item: a `VSDRAGINIT` with the pointer in desktop
    /// coordinates and its offset to the item's origin (as `CNRDRAGINIT`'s;
    /// unverified). FALSE elsewhere.
    fn valueset_init_drag(&self, hwnd: u32, lay: &Layout, s: &ValueSetState, mp1: u32) -> bool {
        let pos = mouse_pos(mp1);
        let Some(at) = lay.item_at(pos).filter(|&at| s.item(at).is_some_and(|i| i.attr & VIA_DRAGGABLE != 0))
        else { return false };
        let (ix, iy, _, _) = lay.item_rect(at);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (ox, oy) = wm.window_origin(hwnd).unwrap_or((0, 0));
        let block = [hwnd, (ox + pos.0) as u32, (oy + pos.1) as u32, (ix - pos.0) as u32, (iy - pos.1) as u32, rc(at)];
        wm.queue_owner_call(super::pm_owner::OwnerCall {
            control: hwnd, kind: super::pm_owner::OwnerCallKind::InitDrag { code: VN_INITDRAG, block },
        });
        true
    }

    /// The `MPFROM2SHORT(row, column)` of the `VIA_DROPONABLE` item of value
    /// set `hwnd` at point `local` for a `VSDRAGINFO`; 0 for none (a drag
    /// over other places is still told to the owner; unverified).
    pub(super) fn valueset_drop_item(&self, hwnd: u32, local: (i32, i32)) -> u32 {
        let Some((style, cx, cy, s)) = self.valueset_info(hwnd) else { return 0 };
        Layout::new(&s, style, cx, cy).item_at(local)
            .filter(|&at| s.item(at).is_some_and(|i| i.attr & VIA_DROPONABLE != 0))
            .map_or(0, rc)
    }

    /// A key for the value set: the cursor keys move the selection, Enter
    /// sends `VN_ENTER` (and goes on to the owner, as other keys do).
    fn valueset_char(&self, hwnd: u32, style: u32, s: &ValueSetState, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        let vk = if fs & KC_VIRTUALKEY != 0 { mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let ctrl = fs & KC_CTRL != 0;
        let m = if fs & KC_ALT != 0 { None } else {
            match (vk, ctrl) {
                (VK_UP, false) => Some(Move::Up),
                (VK_DOWN, false) => Some(Move::Down),
                (VK_LEFT, false) => Some(Move::Left),
                (VK_RIGHT, false) => Some(Move::Right),
                (VK_HOME, false) => Some(Move::RowStart),
                (VK_END, false) => Some(Move::RowEnd),
                (VK_HOME, true) => Some(Move::First),
                (VK_END, true) => Some(Move::Last),
                (VK_PAGEUP, false) => Some(Move::TopRow),
                (VK_PAGEDOWN, false) => Some(Move::BottomRow),
                _ => None,
            }
        };
        let usable = style & WS_DISABLED == 0;
        if let Some(m) = m.filter(|_| usable) {
            if fs & KC_KEYUP == 0 {
                let to = moved(s.cursor, s.rows, s.cols, style & VS_RIGHTTOLEFT != 0, m);
                if to != s.cursor || s.selected != to {
                    self.valueset_select(hwnd, to);
                }
            }
            return true;
        }
        if usable && style & VS_TEXT != 0
            && let Some((super::pm_edit::EditKey::Char(ch), up)) =
                super::pm_edit::key_from_wm_char(mp1, mp2, self.window_codepage(hwnd))
            && let Some(item) = s.mnemonic_item(ch) {
            if !up { self.valueset_select(hwnd, item); }
            return true;
        }
        let enter = matches!(vk, VK_NEWLINE | VK_ENTER) && fs & (KC_CTRL | KC_ALT | KC_KEYUP) == 0;
        if enter && usable {
            self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, VN_ENTER, rc(s.cursor));
        }
        let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
        if owner != 0 && owner != hwnd {
            self.post_control_message(owner, WM_CHAR, mp1, mp2);
        }
        false
    }

    /// The attributes of item `at` of `hwnd`.
    pub(super) fn valueset_item_attr(&self, hwnd: u32, at: (u16, u16)) -> Option<u16> {
        let (_, _, _, s) = self.valueset_info(hwnd)?;
        Some(s.item(at)?.attr)
    }

    /// WC_VALUESET: background, border and every item with its emphasis;
    /// owner-drawn parts are queued for the owner: with `VS_OWNERDRAW` the
    /// area surrounding the grid, the grid's background and each item's
    /// background, then every `VIA_OWNERDRAW` item.
    pub(super) fn paint_valueset(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32)) {
        let Some((style, wcx, wcy, s)) = self.valueset_info(hwnd) else { return };
        self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), self.control_background(hwnd), false);
        let border = self.valueset_colors(hwnd).0;
        if style & VS_BORDER != 0 {
            p.op(DrawOp::Box { x1: x, y1: y, x2: x + cx - 1, y2: y + cy - 1, color: border,
                               fill: false, mix: Mix::Overpaint });
        }
        // Every part is drawn anew: what waited to be drawn does not.
        self.shared.window_mgr.lock_or_recover()
            .queue_owner_draws(hwnd, |k| matches!(k, super::pm_owner::OwnerCallKind::ValueSet { .. }), []);
        if style & VS_OWNERDRAW != 0 {
            let lay = Layout::new(&s, style, wcx, wcy);
            let mut parts: Vec<VsPart> = [SURROUNDING_TOP, SURROUNDING_RIGHT].into_iter()
                .filter(|&part| lay.surrounding(part).is_some()).map(VsPart::Surrounding).collect();
            parts.push(VsPart::Background);
            self.queue_valueset_parts(hwnd, parts);
        }
        for row in 1..=s.rows {
            for col in 1..=s.cols {
                self.paint_valueset_item(p, hwnd, (x, y), &s, style, (row, col), ItemPaint::Queue);
            }
        }
    }

    /// Queue owner calls for `parts` of value set `hwnd`, which is being
    /// painted whole: none of them waits already.
    fn queue_valueset_parts(&self, hwnd: u32, parts: impl IntoIterator<Item = VsPart>) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        for part in parts {
            wm.push_owner_call(super::pm_owner::OwnerCall {
                control: hwnd, kind: super::pm_owner::OwnerCallKind::ValueSet { part },
            });
        }
    }

    /// Item `at` of `s` (at `(x, y)` in the surface), as `how` says: its
    /// cell cleared (not for [`ItemPaint::Foreground`]), its contents, its
    /// border, disabled halftone, selection box and cursor; with
    /// [`ItemPaint::Queue`] the owner's calls for it are queued too.
    #[allow(clippy::too_many_arguments)]
    fn paint_valueset_item(&self, p: &Painter, hwnd: u32, (x, y): (i32, i32), s: &ValueSetState, style: u32,
                           at: (u16, u16), how: ItemPaint) {
        let Some(item) = s.item(at) else { return };
        let (cx, cy) = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or((0, 0), |w| (w.cx, w.cy));
        let lay = Layout::new(s, style, cx, cy);
        let (ix, iy, iw, ih) = lay.item_rect(at);
        // Items outside the window (it clips them) are not drawn at all: a
        // hostile grid of large items costs nothing beyond what shows.
        if ix + iw + EMPHASIS <= 0 || ix - EMPHASIS >= cx || iy + ih + EMPHASIS <= 0 || iy - EMPHASIS >= cy {
            return;
        }
        let (ix, iy) = (x + ix, y + iy);
        let bg = self.control_background(hwnd);
        let (border, selection) = self.valueset_colors(hwnd);
        if how != ItemPaint::Foreground {
            self.fill_background(p, hwnd, (ix - EMPHASIS, iy - EMPHASIS, ix + iw + EMPHASIS - 1, iy + ih + EMPHASIS - 1), bg, false);
        }
        if how == ItemPaint::Queue {
            let mut parts = Vec::new();
            if style & VS_OWNERDRAW != 0 {
                parts.push(VsPart::ItemBackground(at));
            }
            if item.attr & VIA_OWNERDRAW != 0 {
                parts.push(VsPart::Item(at));
            }
            self.queue_valueset_parts(hwnd, parts);
        }
        let disabled = item.attr & VIA_DISABLED != 0;
        self.paint_valueset_contents(p, item, style, (ix, iy, iw, ih));
        let outline = |inset: i32, color: u32, style: u16| {
            let (x1, y1, x2, y2) = (ix - inset, iy - inset, ix + iw - 1 + inset, iy + ih - 1 + inset);
            for (a, b, c, d) in [(x1, y1, x2, y1), (x2, y1, x2, y2), (x2, y2, x1, y2), (x1, y2, x1, y1)] {
                p.op(DrawOp::Line { x1: a, y1: b, x2: c, y2: d, color, mix: Mix::Overpaint, style });
            }
        };
        if style & VS_ITEMBORDER != 0 {
            outline(1, border, crate::gui::surface::SOLID_LINE);
        }
        if disabled && item.kind() != VIA_TEXT {
            // Unavailable-state emphasis: every other pel in the background,
            // only where it lies on a surface (code review 2026-12-04).
            if let (Some((c0, c1)), Some((r0, r1))) = (on_surface(ix, iw), on_surface(iy, ih)) {
                let src = (r0..r1).flat_map(|r| (c0..c1).map(move |c| ((r + c) % 2 == 0).then_some(bg))).collect();
                p.op(DrawOp::Blit { hi_src: None, x: ix + c0, y: iy + r0, w: (c1 - c0) as u32, h: (r1 - r0) as u32, src: Some(src),
                                    rop: ROP_SRCCOPY as u8, pattern: Pattern::solid(0) });
            }
        }
        if s.selected == at {
            for i in 1..=SELECT_BOX_W {
                outline(i + 1, selection, crate::gui::surface::SOLID_LINE);
            }
        }
        if s.cursor == at && self.shared.window_mgr.lock_or_recover().focus_hwnd() == hwnd {
            outline(EMPHASIS, CONTROL_TEXT_COLOR, DOTTED);
        }
    }

    /// Value set `hwnd`'s border colour (`PP_BORDERCOLOR`: the control's
    /// and its items' borders) and selection box (`PP_HILITEBACKGROUNDCOLOR`,
    /// the PM Guide's "default border"), inherited, over Warpine's defaults.
    fn valueset_colors(&self, hwnd: u32) -> (u32, u32) {
        use super::pm_presparam::{PP_BORDERCOLOR, PP_HILITEBACKGROUNDCOLOR};
        let wm = self.shared.window_mgr.lock_or_recover();
        (wm.pres_color_or(hwnd, PP_BORDERCOLOR, CONTROL_BORDER_COLOR),
         wm.pres_color_or(hwnd, PP_HILITEBACKGROUNDCOLOR, CONTROL_TEXT_COLOR))
    }

    /// The contents of `item` in the rectangle `(x, y, w, h)` of the surface.
    fn paint_valueset_contents(&self, p: &Painter, item: &VsItem, style: u32, (x, y, w, h): (i32, i32, i32, i32)) {
        if w <= 0 || h <= 0 {
            return;
        }
        let rect = (x, y, x + w - 1, y + h - 1);
        match item.kind() {
            // "A value greater than 0x00FFFFFF: the item is blank."
            VIA_RGB => if item.value <= MAX_RGB { p.fill(rect, item.value) },
            VIA_COLORINDEX => p.fill(rect, default_color(item.value)),
            VIA_TEXT => {
                let (shown, _) = super::pm_dialog::mnemonic_label(&item.text);
                let label = font::fit_text(&shown, w, p.font());
                let tw = font::text_width(label, p.font());
                let (tx, ty) = (x + (w - tw) / 2, y + (h - CONTROL_LINE_H) / 2);
                if item.attr & VIA_DISABLED != 0 {
                    p.op(DrawOp::Text { x: tx, y: ty, text: label.to_string(), color: CONTROL_BORDER_COLOR, cjk: p.cjk });
                } else {
                    super::control_label(p, tx, ty, &item.text, w);
                }
            }
            VIA_BITMAP => { self.paint_bitmap_handle(p, (x, y, w, h), item.value, style & VS_SCALEBITMAPS != 0); }
            VIA_ICON => { self.paint_icon_handle(p, (x, y, w, h), item.value, false); }
            _ => {}
        }
    }

    /// Draw bitmap `hbm` centred in the rectangle `(x, y, w, h)`, stretched
    /// to it with `scale`, else clipped. FALSE when it is no bitmap.
    pub(super) fn paint_bitmap_handle(&self, p: &Painter, rect: (i32, i32, i32, i32), hbm: u32, scale: bool) -> bool {
        let surface = self.shared.window_mgr.lock_or_recover().bitmaps.get(&hbm).map(|b| b.surface.clone());
        let Some(surface) = surface else { return false };
        // The pels copied out under the bitmap's lock, drawn after it is
        // released: drawing takes the window manager, which must come
        // before a surface (code review 2026-12-03: a deadlock with
        // GpiQueryBitmapParameters).
        let op = {
            let s = surface.lock_or_recover();
            let (bw, bh) = (s.width as i32, s.height as i32);
            scaled_blit(rect, (bw, bh), scale, |sx, sy| s.pel(sx, sy).map_or(0, |c| 0xFF00_0000 | c))
        };
        if let Some(op) = op { p.op(op); }
        true
    }

    /// Draw icon (pointer) `hptr` centred in the rectangle `(x, y, w, h)`:
    /// stretched to it with `fit`, else shrunk only when larger. System
    /// icons are Warpine's pictograms (`pm_msgbox::icon_pels`). FALSE when
    /// there is no picture.
    pub(super) fn paint_icon_handle(&self, p: &Painter, (x, y, w, h): (i32, i32, i32, i32), hptr: u32, fit: bool) -> bool {
        let (shape, mini) = {
            let mgr = self.shared.pointers.lock_or_recover();
            (mgr.shape(hptr), mgr.mini(hptr))
        };
        match shape {
            Some(PointerShape::Image(full)) => {
                // A small place takes the mini icon when there is one, as
                // the system icons do (ADR-0147 addendum), its own pels at
                // every scale (a program's may be drawn otherwise than its
                // picture).
                let small = w <= crate::gui::assets::MINI_ICON_SIZE as i32 && h <= crate::gui::assets::MINI_ICON_SIZE as i32;
                let (img, hi) = match mini {
                    Some(m) if small => (m, None),
                    _ => (full.clone(), full.hi.clone()),
                };
                let (iw, ih) = (img.width as i32, img.height as i32);
                // RGBA rows from the top, as ARGB (alpha kept: soft edges).
                let pel = |sx: i32, sy: i32| {
                    let i = ((ih - 1 - sy) * iw + sx) as usize * 4;
                    img.rgba.get(i..i + 4).map_or(0, |c| (c[3] as u32) << 24 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32)
                };
                blit_scaled(p, (x, y, w, h), (iw, ih), fit || iw > w || ih > h, pel, hi);
                true
            }
            Some(PointerShape::System(_)) => {
                // The message box pictograms stand for the system icons.
                let sptr = hptr.wrapping_sub(super::pm_pointer::PointerManager::system_handle(0));
                // A small place takes the 16 × 16 form (ADR-0147 addendum).
                let mini = w <= crate::gui::assets::MINI_ICON_SIZE as i32 && h <= crate::gui::assets::MINI_ICON_SIZE as i32;
                let found = if mini { crate::gui::assets::mini_icon_argb(sptr).map(|p| (p, crate::gui::assets::MINI_ICON_SIZE as i32)) } else { None };
                let Some((pels, n)) = found.or_else(|| crate::gui::assets::icon_argb(sptr).map(|p| (p, super::pm_msgbox::MSGBOX_ICON_SIZE))) else { return false };
                let pel = |sx: i32, sy: i32| pels.get(((n - 1 - sy) * n + sx) as usize).copied().unwrap_or(0);
                // The larger render, for a display scale (HiDPI step 5): the
                // mini form is the same picture, drawn from a colour source
                // too (ADR-0147 addendum), so it takes the same one.
                let hi = crate::gui::assets::icon_host_image(sptr);
                blit_scaled(p, (x, y, w, h), (n, n), fit || n > w || n > h, pel, hi);
                true
            }
            None => false,
        }
    }

    /// The rectangle of part `part` of value set `hwnd` (control
    /// coordinates, right and top exclusive), `None` when it has none.
    pub(super) fn valueset_part_rect(&self, hwnd: u32, part: VsPart) -> Option<(i32, i32, i32, i32)> {
        let (style, cx, cy, s) = self.valueset_info(hwnd)?;
        let lay = Layout::new(&s, style, cx, cy);
        match part {
            VsPart::Surrounding(n) => lay.surrounding(n),
            VsPart::Background => Some(lay.grid()),
            VsPart::ItemBackground(at) => s.index(at).map(|_| lay.cell_rect(at)),
            VsPart::Item(at) => {
                s.index(at)?;
                let (x, y, w, h) = lay.item_rect(at);
                Some((x, y, x + w, y + h))
            }
        }
    }

    /// The owner drew (`drawn`) or left part `part` of value set `hwnd`.
    /// After a background the owner drew, the items are drawn over it
    /// again; an item background it left is cleared by the control and
    /// one it drew keeps its drawing under the item; an item it left is
    /// drawn by the control (its contents were drawn already, so only the
    /// item is drawn again, keeping its background). A part of the
    /// surrounding it left keeps the control's background.
    pub(super) fn valueset_owner_done(&self, hwnd: u32, part: VsPart, drawn: bool) {
        let Some((style, _, _, s)) = self.valueset_info(hwnd) else { return };
        let (frame, rect) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.find_frame_for_hwnd(hwnd), wm.get_abs_rect_in_frame(hwnd))
        };
        let (x, y, _, _) = rect;
        let p = Painter::new(self, frame, hwnd).clipped_to(rect);
        let item = |at, how| self.paint_valueset_item(&p, hwnd, (x, y), &s, style, at, how);
        match part {
            VsPart::Background if drawn => {
                for row in 1..=s.rows {
                    for col in 1..=s.cols {
                        item((row, col), ItemPaint::Foreground);
                    }
                }
            }
            VsPart::ItemBackground(at) => item(at, if drawn { ItemPaint::Foreground } else { ItemPaint::Whole }),
            VsPart::Item(at) if !drawn => item(at, ItemPaint::Foreground),
            _ => {}
        }
    }
}

/// A part of a value set its owner may draw (`WM_DRAWITEM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VsPart {
    /// `VDA_SURROUNDING`: a part ([`SURROUNDING_TOP`] / [`SURROUNDING_RIGHT`])
    /// of the area the grid leaves over.
    Surrounding(u8),
    /// `VDA_BACKGROUND`: the grid, the area between the items.
    Background,
    /// `VDA_ITEMBACKGROUND`: the cell of an item.
    ItemBackground((u16, u16)),
    /// `VDA_ITEM`: a `VIA_OWNERDRAW` item.
    Item((u16, u16)),
}

impl VsPart {
    /// `OWNERITEM.idItem` and `hItem` (`MPFROM2SHORT(row, column)` for an
    /// item or its background, else reserved: 0).
    pub fn ids(self) -> (u32, u32) {
        match self {
            VsPart::Surrounding(_) => (VDA_SURROUNDING, 0),
            VsPart::Background => (VDA_BACKGROUND, 0),
            VsPart::ItemBackground(at) => (VDA_ITEMBACKGROUND, rc(at)),
            VsPart::Item(at) => (VDA_ITEM, rc(at)),
        }
    }
}

/// How [`Loader::paint_valueset_item`] draws an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemPaint {
    /// Whole, queueing the owner's calls for it.
    Queue,
    /// Whole, without owner calls.
    Whole,
    /// The item over its cell as it is.
    Foreground,
}

/// Draw a `sw` × `sh` picture whose pel at `(sx, sy)` (bottom-left origin)
/// is `pel(sx, sy)` (ARGB) into `(x, y, w, h)`: stretched to it (nearest
/// pel) when `scale`, else centred and clipped, blended by its alpha.
/// `hi`: the picture's larger render, carried by the blit when it holds
/// the whole picture (HiDPI step 5).
fn blit_scaled(p: &Painter, rect: (i32, i32, i32, i32), size: (i32, i32), scale: bool,
               pel: impl Fn(i32, i32) -> u32, hi: Option<std::sync::Arc<crate::gui::surface::HostImage>>) {
    let Some(mut op) = scaled_blit(rect, size, scale, pel) else { return };
    let (w, h) = (rect.2, rect.3);
    let (dw, dh) = if scale { (w, h) } else { (size.0.min(w), size.1.min(h)) };
    let whole = scale || (size.0 <= w && size.1 <= h);
    if let DrawOp::BlitAlpha { w: bw, h: bh, hi: slot, .. } = &mut op
        && whole && (*bw as i32, *bh as i32) == (dw, dh) {
        *slot = hi;
    }
    p.op(op);
}

/// The blit [`blit_scaled`] draws, made without drawing (so that the
/// source's lock can be released first); `None` for nothing to draw.
fn scaled_blit((x, y, w, h): (i32, i32, i32, i32), (sw, sh): (i32, i32), scale: bool,
               pel: impl Fn(i32, i32) -> u32) -> Option<DrawOp> {
    if sw <= 0 || sh <= 0 || w <= 0 || h <= 0 {
        return None;
    }
    let (dw, dh) = if scale { (w, h) } else { (sw.min(w), sh.min(h)) };
    let (ox, oy) = if scale { (0, 0) } else { ((sw - dw) / 2, (sh - dh) / 2) };
    let (bx, by) = (x.saturating_add((w - dw) / 2), y.saturating_add((h - dh) / 2));
    // Only the part on a surface is made (code review 2026-12-04: an item
    // 10^6 pels square asked for 10^12 pels): columns c0..c1, rows r0..r1.
    let (c0, c1) = on_surface(bx, dw)?;
    let (r0, r1) = on_surface(by, dh)?;
    let argb: Vec<u32> = (r0..r1).flat_map(|r| (c0..c1).map(move |c| (r, c))).map(|(r, c)| {
        if scale {
            pel((c as i64 * sw as i64 / dw as i64) as i32, (r as i64 * sh as i64 / dh as i64) as i32)
        } else {
            pel(ox + c, oy + r)
        }
    }).collect();
    Some(DrawOp::BlitAlpha { x: bx + c0, y: by + r0, w: (c1 - c0) as u32, h: (r1 - r0) as u32, argb, hi: None })
}

/// The offsets `lo..hi` (within `0..len`) of a run of `len` pels starting
/// at frame-surface coordinate `at` that lie on a surface (`0` to
/// `MAX_SURFACE_DIM`); `None` when none do.
pub(super) fn on_surface(at: i32, len: i32) -> Option<(i32, i32)> {
    let max = crate::gui::surface::MAX_SURFACE_DIM as i64;
    let (at, len) = (i64::from(at), i64::from(len));
    let lo = (-at).clamp(0, len.max(0));
    let hi = (max - at).clamp(0, len.max(0));
    (lo < hi).then_some((lo as i32, hi as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Code review 2026-12-04: a huge item's picture is made only where it
    /// lies on a surface, never one pel per pel of the item.
    #[test]
    fn scaled_pictures_are_made_only_on_the_surface() {
        let max = crate::gui::surface::MAX_SURFACE_DIM;
        let Some(DrawOp::BlitAlpha { x, y, w, h, argb, .. }) =
            scaled_blit((0, 0, 1_000_000, 1_000_000), (2, 2), true, |sx, sy| (sx + 2 * sy) as u32) else { panic!("a blit") };
        assert_eq!((x, y, w, h), (0, 0, max, max));
        assert_eq!(argb.len(), (max * max) as usize);
        let Some(DrawOp::BlitAlpha { x, w, argb, .. }) =
            scaled_blit((-100, 0, 200, 4), (200, 4), true, |sx, _| sx as u32) else { panic!("a blit") };
        assert_eq!((x, w), (0, 100), "the part left of 0 is not made");
        assert_eq!(argb[0], 100, "scaled from the picture's column 100");
        assert!(scaled_blit((-500, 0, 100, 4), (2, 2), true, |_, _| 0).is_none(), "wholly off");
        assert_eq!(on_surface(i32::MAX - 1, 10), None);
        assert_eq!(on_surface(-5, 10), Some((5, 10)));
    }
    use crate::loader::pm_types::OS2Message;

    fn vscdata(rows: u16, cols: u16) -> Vec<u8> {
        let mut v = (VSCDATA_SIZE as u32).to_le_bytes().to_vec();
        v.extend_from_slice(&rows.to_le_bytes());
        v.extend_from_slice(&cols.to_le_bytes());
        v
    }

    #[test]
    fn vscdata_is_parsed_and_bounded() {
        assert_eq!(parse_vscdata(&vscdata(2, 5)), (2, 5));
        assert_eq!(parse_vscdata(&[]), (1, 1));
        assert_eq!(parse_vscdata(&vscdata(0, 0)), (1, 1));
        let (r, c) = parse_vscdata(&vscdata(0xFFFF, 0xFFFF));
        assert!(r as usize * c as usize <= MAX_VALUESET_ITEMS);
        let (r, c) = parse_vscdata(&vscdata(100, 100));
        assert_eq!((r, c), (100, 40));
    }

    #[test]
    fn items_take_the_style_type_and_attributes_replace_it() {
        let mut s = ValueSetState::new((2, 3), VS_RGB | VS_BORDER);
        assert_eq!(s.items.len(), 6);
        assert!(s.items.iter().all(|i| i.attr == VIA_RGB));
        assert_eq!(ValueSetState::new((1, 1), 0).items[0].attr, VIA_BITMAP);
        assert_eq!(s.index((2, 3)), Some(5));
        assert_eq!(s.index((3, 1)), None);
        assert_eq!(s.index((0, 1)), None);
        assert!(s.set_attr((1, 2), VIA_TEXT, true));
        assert_eq!(s.item((1, 2)).unwrap().attr, VIA_TEXT);
        assert!(s.set_attr((1, 2), VIA_DISABLED | VIA_OWNERDRAW, true));
        assert!(!s.selectable((1, 2)));
        assert!(s.set_attr((1, 2), VIA_TEXT, false));
        assert_eq!(s.item((1, 2)).unwrap().attr, VIA_BITMAP | VIA_DISABLED | VIA_OWNERDRAW,
                   "the default type comes back");
        assert!(!s.set_attr((1, 2), VIA_TEXT | VIA_RGB, true), "two types at once");
        assert!(!s.set_attr((9, 9), VIA_DISABLED, true));
    }

    #[test]
    fn cursor_moves_stop_at_the_edges_and_mirror_right_to_left() {
        assert_eq!(moved((1, 1), 2, 4, false, Move::Left), (1, 1));
        assert_eq!(moved((1, 1), 2, 4, false, Move::Right), (1, 2));
        assert_eq!(moved((1, 1), 2, 4, true, Move::Right), (1, 1), "column 1 is rightmost");
        assert_eq!(moved((1, 2), 2, 4, true, Move::Right), (1, 1));
        assert_eq!(moved((1, 1), 2, 4, false, Move::Up), (1, 1));
        assert_eq!(moved((1, 3), 2, 4, false, Move::Down), (2, 3));
        assert_eq!(moved((2, 3), 2, 4, false, Move::Down), (2, 3));
        assert_eq!(moved((2, 3), 2, 4, false, Move::RowStart), (2, 1));
        assert_eq!(moved((2, 3), 2, 4, true, Move::RowStart), (2, 1), "Home is the rightmost column");
        assert_eq!(moved((2, 3), 2, 4, true, Move::RowEnd), (2, 4));
        assert_eq!(moved((1, 3), 2, 4, false, Move::Last), (2, 4));
        assert_eq!(moved((2, 3), 2, 4, false, Move::First), (1, 1));
        assert_eq!(moved((2, 3), 2, 4, false, Move::TopRow), (1, 3));
        assert_eq!(moved((1, 3), 2, 4, false, Move::BottomRow), (2, 3));
    }

    #[test]
    fn layout_divides_the_window_and_hits_items() {
        let s = ValueSetState::new((2, 4), VS_RGB);
        let lay = Layout::new(&s, 0, 200, 100);
        assert_eq!((lay.item_w, lay.item_h), (50 - 2 * EMPHASIS, 50 - 2 * EMPHASIS));
        assert_eq!(lay.item_rect((1, 1)), (EMPHASIS, 100 - 50 + EMPHASIS, 42, 42));
        assert_eq!(lay.item_rect((2, 4)), (150 + EMPHASIS, EMPHASIS, 42, 42));
        assert_eq!(lay.item_at((1, 99)), Some((1, 1)));
        assert_eq!(lay.item_at((199, 0)), Some((2, 4)));
        assert_eq!(lay.item_at((60, 70)), Some((1, 2)));
        assert_eq!(lay.item_at((200, 50)), None, "right of the grid");
        assert_eq!(lay.item_at((-1, 50)), None);
        let rtl = Layout::new(&s, VS_RIGHTTOLEFT, 200, 100);
        assert_eq!(rtl.item_rect((1, 1)).0, 150 + EMPHASIS, "column 1 on the right");
        assert_eq!(rtl.item_at((5, 99)), Some((1, 4)));
        // Fixed size and spacing; the gaps hit nothing.
        let mut fixed = s.clone();
        fixed.item_size = Some((20, 10));
        fixed.spacing = (6, 2);
        let lay = Layout::new(&fixed, VS_BORDER, 200, 100);
        // The grid (4 × 28 + 3 × 6 by 2 × 18 + 2) lies at the bottom left.
        let top = BORDER_W + 38;
        assert_eq!(lay.item_rect((1, 2)), (BORDER_W + 28 + 6 + EMPHASIS, top - EMPHASIS - 10, 20, 10));
        assert_eq!(lay.item_at((BORDER_W + 28 + 2, 30)), None, "in the spacing");
        assert_eq!(lay.item_at((BORDER_W + 28 + 6, 30)), Some((1, 2)));
        assert_eq!(lay.item_at((BORDER_W + 28 + 6, 90)), None, "above the grid");
        assert_eq!(lay.item_at((BORDER_W + 1000, 30)), None);
        assert_eq!(lay.grid(), (BORDER_W, BORDER_W, BORDER_W + 130, top));
        assert_eq!(lay.surrounding(SURROUNDING_TOP), Some((BORDER_W, top, 200 - BORDER_W, 100 - BORDER_W)));
        assert_eq!(lay.surrounding(SURROUNDING_RIGHT), Some((BORDER_W + 130, BORDER_W, 200 - BORDER_W, top)));
        // A tiny window keeps items of the smallest size.
        let tiny = Layout::new(&s, 0, 4, 4);
        assert_eq!((tiny.item_w, tiny.item_h), (MIN_ITEM_SIZE as i32, MIN_ITEM_SIZE as i32));
    }

    // ── Messages ────────────────────────────────────────────────────────────

    struct Fx {
        loader: Loader,
        hmq: u32,
        client: u32,
        vs: u32,
    }

    const ID: u32 = 60;
    const BUF: u32 = 0x3000;

    /// A 200 × 100 value set of 2 × 4 items of `style` at (10, 10).
    fn fixture(style: u32) -> Fx {
        let loader = Loader::new_mock();
        let (hmq, client, vs) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (400, 300, true);
            }
            let h = wm.create_window(CLASS_VALUESET.into(), client, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.id, w.owner, w.visible) =
                (10, 10, 200, 100, WS_VISIBLE | style, ID, client, true);
            wm.build_slider_or_valueset(h, &vscdata(2, 4));
            (hmq, client, h)
        };
        Fx { loader, hmq, client, vs }
    }

    impl Fx {
        fn send(&self, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(self.vs, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        fn notes(&self) -> Vec<(u32, u32)> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let msgs: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).collect();
            msgs.into_iter().filter(|m| m.msg == WM_CONTROL)
                .inspect(|m| assert_eq!((m.hwnd, m.mp1 & 0xFFFF), (self.client, ID)))
                .map(|m| (m.mp1 >> 16, m.mp2)).collect()
        }
        fn key(&self, vk: u32, extra: u32) -> u32 {
            self.send(WM_CHAR, KC_VIRTUALKEY | extra, vk << WM_CHAR_VKEY_SHIFT)
        }
        fn at(x: i32, y: i32) -> u32 {
            (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16)
        }
    }

    /// `VS_BITMAP` and `VS_ICON`: pictures in the middle of their items, a
    /// bit map stretched to its item with `VS_SCALEBITMAPS`.
    #[test]
    fn pictures_show_as_the_style_says() {
        use super::super::constants::SYS_HPOINTER_BASE;
        let place = |style: u32, value: fn(&Fx) -> u32| {
            let f = fixture(style);
            let v = value(&f);
            assert_eq!(f.send(VM_SETITEM, rc((1, 1)), v), 1);
            let kind = f.send(VM_QUERYITEMATTR, rc((1, 1)), 0) as u16;
            let mut at: Vec<_> = f.loader.painted(f.vs).into_iter().filter_map(|o| match o {
                DrawOp::Blit { x, y, w, h, .. } | DrawOp::BlitAlpha { x, y, w, h, .. } => Some((x, y, w, h)),
                _ => None,
            }).collect();
            assert_eq!(at.len(), 1);
            (kind, at.remove(0))
        };
        let bitmap = |f: &Fx| f.loader.shared.window_mgr.lock_or_recover().create_bitmap(crate::gui::surface::Surface::new(8, 6), 24, 1);
        let (kind, (x, y, w, h)) = place(VS_BITMAP, bitmap);
        assert_eq!((kind, w, h), (VIA_BITMAP, 8, 6), "as large as it is");
        let (kind, (sx, sy, sw, sh)) = place(VS_BITMAP | VS_SCALEBITMAPS, bitmap);
        assert_eq!((kind, sw, sh), (VIA_BITMAP, 42, 42), "as large as the item");
        assert_eq!((x - sx, y - sy), ((42 - 8) / 2, (42 - 6) / 2), "in the middle");
        let (kind, (_, _, w, h)) = place(VS_ICON, |_| SYS_HPOINTER_BASE + SPTR_FOLDER);
        assert_eq!((kind, w, h), (VIA_ICON, 32, 32));
    }

    #[test]
    fn items_are_set_and_queried() {
        let f = fixture(VS_RGB);
        assert_eq!(f.send(VM_SETITEM, rc((1, 2)), 0x00FF_0000), 1);
        assert_eq!(f.send(VM_QUERYITEM, rc((1, 2)), 0), 0x00FF_0000);
        assert_eq!(f.send(VM_SETITEM, rc((3, 1)), 1), 0, "no third row");
        assert_eq!(f.send(VM_QUERYITEM, rc((0, 1)), 0), VSERR_INVALID_PARAMETERS as u32);
        // A text item.
        assert_eq!(f.send(VM_SETITEMATTR, rc((2, 1)), (1 << 16) | VIA_TEXT as u32), 1);
        assert_eq!(f.send(VM_QUERYITEMATTR, rc((2, 1)), 0), VIA_TEXT as u32);
        f.loader.guest_write_bytes(BUF, b"~Hello\0").unwrap();
        assert_eq!(f.send(VM_SETITEM, rc((2, 1)), BUF), 1);
        // VSTEXT { pszItemText, ulBufLen }.
        f.loader.guest_write::<u32>(BUF + 0x40, BUF + 0x100).unwrap();
        f.loader.guest_write::<u32>(BUF + 0x44, 4).unwrap();
        assert_eq!(f.send(VM_QUERYITEM, rc((2, 1)), BUF + 0x40), 3);
        assert_eq!(f.loader.guest_read_bytes(BUF + 0x100, 4).unwrap(), b"~He\0");
        f.loader.guest_write::<u32>(BUF + 0x44, 0).unwrap();
        assert_eq!(f.send(VM_QUERYITEM, rc((2, 1)), BUF + 0x40), 6, "the length to allocate");
        // Attributes.
        assert_eq!(f.send(VM_SETITEMATTR, rc((1, 1)), (1 << 16) | VIA_DISABLED as u32), 1);
        assert_eq!(f.send(VM_QUERYITEMATTR, rc((1, 1)), 0), (VIA_RGB | VIA_DISABLED) as u32);
        assert_eq!(f.send(VM_QUERYITEMATTR, rc((5, 5)), 0), VSERR_INVALID_PARAMETERS as u32);
    }

    #[test]
    fn draggable_items_start_drags_and_droponable_ones_take_drops() {
        use super::super::pm_owner::OwnerCallKind;
        let f = fixture(VS_RGB);
        let (ix, iy, _, _) = {
            let (style, cx, cy, s) = f.loader.valueset_info(f.vs).unwrap();
            Layout::new(&s, style, cx, cy).item_rect((1, 2))
        };
        let inside = (ix + 3, iy + 4);
        let begin = |f: &Fx| f.send(super::super::pm_drag::WM_BEGINDRAG, Fx::at(inside.0, inside.1), 0);
        assert_eq!(begin(&f), 0, "not VIA_DRAGGABLE");
        f.send(VM_SETITEMATTR, rc((1, 2)), (1 << 16) | VIA_DRAGGABLE as u32);
        assert_eq!(begin(&f), 1);
        let (ox, oy) = f.loader.shared.window_mgr.lock_or_recover().window_origin(f.vs).unwrap();
        let calls: Vec<_> = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter_map(|c| match c.kind { OwnerCallKind::InitDrag { code, block } => Some((c.control, code, block)), _ => None })
            .collect();
        assert_eq!(calls, vec![(f.vs, VN_INITDRAG,
            [f.vs, (ox + inside.0) as u32, (oy + inside.1) as u32, (-3i32) as u32, (-4i32) as u32, rc((1, 2))])]);
        // Drops: only on VIA_DROPONABLE items.
        assert_eq!(f.loader.valueset_drop_item(f.vs, inside), 0);
        f.send(VM_SETITEMATTR, rc((1, 2)), (1 << 16) | VIA_DROPONABLE as u32);
        assert_eq!(f.loader.valueset_drop_item(f.vs, inside), rc((1, 2)));
        assert_eq!(f.loader.valueset_drop_item(f.vs, (1, 1)), 0, "the border");
    }

    #[test]
    fn selection_and_metrics() {
        let f = fixture(VS_COLORINDEX);
        assert_eq!(f.send(VM_QUERYSELECTEDITEM, 0, 0), rc((1, 1)), "row 1, column 1 at first");
        assert_eq!(f.send(VM_SELECTITEM, rc((2, 3)), 0), 1);
        assert_eq!(f.notes(), vec![(VN_SELECT, rc((2, 3)))]);
        assert_eq!(f.send(VM_QUERYSELECTEDITEM, 0, 0), rc((2, 3)));
        f.send(VM_SETITEMATTR, rc((1, 4)), (1 << 16) | VIA_DISABLED as u32);
        assert_eq!(f.send(VM_SELECTITEM, rc((1, 4)), 0), 0, "a disabled item");
        assert_eq!(f.send(VM_SELECTITEM, rc((9, 1)), 0), 0);
        assert_eq!(f.send(VM_QUERYSELECTEDITEM, 0, 0), rc((2, 3)));
        assert_eq!(f.send(VM_QUERYMETRICS, VMA_ITEMSIZE, 0), rc((42, 42)));
        assert_eq!(f.send(VM_QUERYMETRICS, VMA_ITEMSPACING, 0), 0);
        assert_eq!(f.send(VM_SETMETRICS, VMA_ITEMSIZE, rc((20, 12))), 1);
        assert_eq!(f.send(VM_SETMETRICS, VMA_ITEMSIZE, rc((1, 12))), 0, "below 2");
        assert_eq!(f.send(VM_SETMETRICS, VMA_ITEMSPACING, rc((3, 4))), 1);
        assert_eq!(f.send(VM_SETMETRICS, VMA_ITEMSPACING, rc((3, 5000))), 0);
        assert_eq!(f.send(VM_QUERYMETRICS, VMA_ITEMSIZE, 0), rc((20, 12)));
        assert_eq!(f.send(VM_QUERYMETRICS, VMA_ITEMSPACING, 0), rc((3, 4)));
        assert_eq!(f.send(VM_QUERYMETRICS, 7, 0), VSERR_INVALID_PARAMETERS as u32);
    }

    /// Each refused message leaves the error its page names.
    #[test]
    fn a_refused_message_leaves_its_error() {
        let f = fixture(VS_TEXT);
        f.send(VM_SETITEMATTR, rc((1, 4)), (1 << 16) | VIA_DISABLED as u32);
        let mut long = vec![b'x'; crate::loader::pm_slider::MAX_PART_TEXT + 1];
        long.push(0);
        f.loader.guest_write_bytes(BUF, &long).unwrap();
        let (none, first, bad) = (rc((3, 1)), rc((1, 1)), VSERR_INVALID_PARAMETERS);
        const RANGE: u32 = PMERR_PARAMETER_OUT_OF_RANGE;
        const BAD: u32 = PMERR_INVALID_PARAMETERS;
        for (what, msg, mp1, mp2, answer, code) in [
            ("no such item", VM_SETITEM, none, 0, 0, RANGE),
            ("a text too long", VM_SETITEM, first, BUF, 0, BAD),
            ("no text there", VM_SETITEM, first, 0xFFFF_0000, 0, BAD),
            ("no such item", VM_QUERYITEM, none, 0, bad, RANGE),
            ("no structure there", VM_QUERYITEM, first, 0xFFFF_0000, bad, BAD),
            ("no such item", VM_SETITEMATTR, none, 1 << 16 | VIA_RGB as u32, 0, RANGE),
            ("two types", VM_SETITEMATTR, first, 1 << 16 | (VIA_RGB | VIA_ICON) as u32, 0, BAD),
            ("no such attribute", VM_SETITEMATTR, first, 1 << 16 | 0x4000, 0, BAD),
            ("no such item", VM_QUERYITEMATTR, none, 0, bad, RANGE),
            ("no such item", VM_SELECTITEM, none, 0, 0, RANGE),
            ("a disabled item", VM_SELECTITEM, rc((1, 4)), 0, 0, BAD),
            ("no such metric", VM_SETMETRICS, 7, rc((9, 9)), 0, BAD),
            ("too small", VM_SETMETRICS, VMA_ITEMSIZE, rc((1, 9)), 0, RANGE),
            ("no such metric", VM_QUERYMETRICS, 7, 0, bad, BAD),
        ] {
            assert_eq!(f.loader.message_failure(|| f.send(msg, mp1, mp2)), (answer as u32, code), "{msg:#x}: {what}");
        }
        assert_eq!(f.send(VM_QUERYITEMATTR, first, 0), VIA_TEXT as u32, "left as it was");
    }

    #[test]
    fn a_new_size_brings_the_default_metrics_back() {
        let f = fixture(VS_RGB);
        f.send(VM_SETMETRICS, VMA_ITEMSIZE, rc((20, 12)));
        f.send(VM_SETMETRICS, VMA_ITEMSPACING, rc((3, 4)));
        f.send(WM_SIZE, rc((200, 100)), rc((200, 100)));
        assert_eq!((f.send(VM_QUERYMETRICS, VMA_ITEMSIZE, 0), f.send(VM_QUERYMETRICS, VMA_ITEMSPACING, 0)), (rc((42, 42)), 0));
    }

    #[test]
    fn a_text_items_mnemonic_selects_it() {
        let texts = |style: u32| {
            let f = fixture(style);
            for (at, text) in [((1, 2), &b"~Red\0"[..]), ((1, 3), b"O~range\0"), ((2, 4), b"~rose\0"), ((2, 1), b"~Blue\0")] {
                f.loader.guest_write_bytes(BUF, text).unwrap();
                f.send(VM_SETITEMATTR, rc(at), (1 << 16) | VIA_TEXT as u32);
                assert_eq!(f.send(VM_SETITEM, rc(at), BUF), 1);
            }
            f.send(VM_SETITEMATTR, rc((2, 1)), (1 << 16) | VIA_DISABLED as u32);
            f
        };
        let f = texts(VS_TEXT);
        let key = |ch: char| f.send(WM_CHAR, KC_CHAR, ch as u32);
        for want in [(1, 2), (1, 3), (2, 4), (1, 2)] {
            assert_eq!((key('R'), f.send(VM_QUERYSELECTEDITEM, 0, 0)), (1, rc(want)), "one after the other");
        }
        assert_eq!((key('b'), key('x')), (0, 0), "a disabled item's, and none");
        assert_eq!(texts(VS_RGB).send(WM_CHAR, KC_CHAR, 'r' as u32), 0, "with VS_TEXT only");
    }

    #[test]
    fn clicks_select_and_double_clicks_enter() {
        let f = fixture(VS_RGB);
        // Item (1, 2) spans x 54..96, y 54..96 of the 200 × 100 control.
        f.send(WM_BUTTON1DOWN, Fx::at(70, 70), 0);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().focus_hwnd(), f.vs);
        assert_eq!(f.notes(), vec![(VN_SETFOCUS, f.vs), (VN_SELECT, rc((1, 2)))]);
        f.send(WM_BUTTON1DBLCLK, Fx::at(70, 70), 0);
        assert_eq!(f.notes(), vec![(VN_SELECT, rc((1, 2))), (VN_ENTER, rc((1, 2)))]);
        // A disabled item takes the cursor, not the selection.
        f.send(VM_SETITEMATTR, rc((2, 1)), (1 << 16) | VIA_DISABLED as u32);
        f.send(WM_BUTTON1DOWN, Fx::at(10, 10), 0);
        assert_eq!(f.notes(), vec![]);
        assert_eq!(f.send(VM_QUERYSELECTEDITEM, 0, 0), rc((1, 2)));
        f.send(WM_BUTTON1DBLCLK, Fx::at(10, 10), 0);
        assert_eq!(f.notes(), vec![], "no VN_ENTER on a disabled item");
    }

    #[test]
    fn keys_move_the_selection() {
        let f = fixture(VS_RGB | VS_RIGHTTOLEFT);
        assert_eq!(f.key(VK_LEFT, 0), 1);
        assert_eq!(f.notes(), vec![(VN_SELECT, rc((1, 2)))], "right to left: left is the next column");
        f.key(VK_DOWN, 0);
        f.key(VK_END, KC_CTRL);
        f.key(VK_PAGEUP, 0);
        f.key(VK_HOME, 0);
        assert_eq!(f.notes(), vec![(VN_SELECT, rc((2, 2))), (VN_SELECT, rc((2, 4))),
                                   (VN_SELECT, rc((1, 4))), (VN_SELECT, rc((1, 1)))], "Home: the rightmost column");
        f.key(VK_UP, 0);
        assert_eq!(f.notes(), vec![], "at the top row");
        // Enter: VN_ENTER, and the key goes on to the owner.
        assert_eq!(f.key(VK_NEWLINE, 0), 0);
        assert_eq!(f.notes(), vec![(VN_ENTER, rc((1, 1)))]);
        f.send(WM_HELP, 0, 0);
        assert_eq!(f.notes(), vec![(VN_HELP, rc((1, 1)))], "help names the cursor's item");
        f.key(VK_NEWLINE, 0);
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(f.hmq).unwrap();
        assert!(mq.lock_or_recover().messages.iter().any(|m| m.msg == WM_CHAR && m.hwnd == f.client));
    }

    #[test]
    fn painting_draws_items_and_the_selection() {
        let f = fixture(VS_RGB | VS_ITEMBORDER);
        f.send(VM_SETITEM, rc((1, 1)), 0x0012_3456);
        f.send(VM_SETITEM, rc((1, 2)), 0x0112_3456);
        f.send(VM_SETITEM, rc((2, 4)), 0x00AB_CDEF);
        f.send(VM_SETITEMATTR, rc((2, 4)), (1 << 16) | VIA_DISABLED as u32);
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.vs);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let pel = |x: i32, y: i32| {
            let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
            let s = s.lock_or_recover();
            s.pel(x, y).unwrap()
        };
        // Item (1, 1) at control (4, 54) 42 × 42; the control at (10, 10).
        assert_eq!(pel(10 + 20, 10 + 70), 0x0012_3456);
        assert_ne!(pel(10 + 70, 10 + 70), 0x0012_3456, "above 0x00FFFFFF: blank");
        assert_eq!(pel(10 + EMPHASIS - 2, 10 + 70), CONTROL_TEXT_COLOR, "the selection box");
        assert_eq!(pel(10 + EMPHASIS - 1, 10 + 70), CONTROL_BORDER_COLOR, "the item border");
        // The disabled item is half background.
        let (a, b) = (pel(10 + 170, 10 + 20), pel(10 + 171, 10 + 20));
        assert!(a != b && (a == 0x00AB_CDEF || b == 0x00AB_CDEF));
    }

    /// PP_BORDERCOLOR draws the item borders and PP_HILITEBACKGROUNDCOLOR
    /// the selection box (the PM Guide's value set table).
    #[test]
    fn presentation_parameters_colour_the_borders_and_the_selection() {
        use super::super::pm_presparam::{PP_BORDERCOLOR, PP_HILITEBACKGROUNDCOLOR};
        let f = fixture(VS_RGB | VS_ITEMBORDER);
        f.send(VM_SETITEM, rc((1, 1)), 0x0012_3456);
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(f.vs).unwrap();
            w.pres_params.set(PP_BORDERCOLOR, &0x00FF_0000u32.to_le_bytes());
            w.pres_params.set(PP_HILITEBACKGROUNDCOLOR, &0x0000_C000u32.to_le_bytes());
        }
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.vs);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let pel = |x: i32, y: i32| {
            let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
            let s = s.lock_or_recover();
            s.pel(x, y).unwrap()
        };
        assert_eq!(pel(10 + EMPHASIS - 2, 10 + 70), 0x0000_C000, "the selection box");
        assert_eq!(pel(10 + EMPHASIS - 1, 10 + 70), 0x00FF_0000, "the item border");
    }

    #[test]
    fn items_larger_than_the_window_are_clipped_to_it() {
        let f = fixture(VS_RGB);
        for row in 1..=2u16 {
            for col in 1..=4u16 {
                f.send(VM_SETITEM, rc((row, col)), 0x0011_2233);
            }
        }
        assert_eq!(f.send(VM_SETMETRICS, VMA_ITEMSIZE, rc((MAX_METRIC as u16, MAX_METRIC as u16))), 1);
        let frame = f.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(f.vs);
        f.loader.shared.window_mgr.lock_or_recover().resize_surface(frame, 400, 300);
        f.send(WM_PAINT, 0, 0);
        let pel = |x: i32, y: i32| {
            let s = f.loader.shared.window_mgr.lock_or_recover().surfaces.get(&frame).unwrap().clone();
            let s = s.lock_or_recover();
            s.pel(x, y).unwrap()
        };
        // The control is (10, 10) 200 × 100: inside it the colour, outside
        // nothing was drawn.
        assert_eq!(pel(10 + 100, 10 + 50), 0x0011_2233);
        assert_ne!(pel(10 + 250, 10 + 50), 0x0011_2233, "right of the control");
        assert_ne!(pel(10 + 50, 10 + 150), 0x0011_2233, "above the control");
    }

    #[test]
    fn owner_drawn_parts_are_queued_in_order_with_their_rectangles() {
        use crate::loader::pm_owner::{OwnerCallKind, OwnerSetup};
        let f = fixture(VS_RGB | VS_OWNERDRAW);
        // The owner has a window procedure, so owner calls are made.
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(f.client).unwrap().pfn_wp = 0x1_0000;
        f.send(VM_SETITEMATTR, rc((1, 3)), (1 << 16) | VIA_OWNERDRAW as u32);
        // 30 × 20 items: cells of 38 × 28, a grid of 152 × 56 at the bottom
        // left, leaving 44 pels above it and 48 right of it.
        f.send(VM_SETMETRICS, VMA_ITEMSIZE, 30 | (20 << 16));
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        f.send(WM_PAINT, 0, 0);
        let parts: Vec<VsPart> = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter(|c| c.control == f.vs)
            .map(|c| match c.kind { OwnerCallKind::ValueSet { part } => part, other => panic!("{other:?}") })
            .collect();
        let mut want = vec![VsPart::Surrounding(SURROUNDING_TOP), VsPart::Surrounding(SURROUNDING_RIGHT),
                            VsPart::Background];
        for row in 1..=2 {
            for col in 1..=4 {
                want.push(VsPart::ItemBackground((row, col)));
                if (row, col) == (1, 3) {
                    want.push(VsPart::Item((1, 3)));
                }
            }
        }
        assert_eq!(parts, want);
        let rect = |part| f.loader.valueset_part_rect(f.vs, part);
        assert_eq!(rect(VsPart::Surrounding(SURROUNDING_TOP)), Some((0, 56, 200, 100)));
        assert_eq!(rect(VsPart::Surrounding(SURROUNDING_RIGHT)), Some((152, 0, 200, 56)));
        assert_eq!(rect(VsPart::Background), Some((0, 0, 152, 56)));
        assert_eq!(rect(VsPart::ItemBackground((1, 3))), Some((76, 28, 114, 56)));
        assert_eq!(rect(VsPart::Item((1, 3))), Some((80, 32, 110, 52)));
        assert_eq!(rect(VsPart::Item((3, 1))), None);
        // The OWNERITEM: fsState the style flags, fsAttribute the item's,
        // the old ones reserved, rclItem, idItem and hItem.
        let setup = f.loader.owner_call_setup(&crate::loader::pm_owner::OwnerCall {
            control: f.vs, kind: OwnerCallKind::ValueSet { part: VsPart::ItemBackground((1, 3)) },
        });
        let OwnerSetup::Call { msg, mp1, block, .. } = setup else { panic!("no call") };
        assert_eq!((msg, mp1), (WM_DRAWITEM, ID));
        assert_eq!(block[2..], [(VS_RGB | VS_OWNERDRAW) & 0xFFFF, (VIA_RGB | VIA_OWNERDRAW) as u32, 0, 0,
                                76, 28, 114, 56, VDA_ITEMBACKGROUND, rc((1, 3))]);
        let setup = f.loader.owner_call_setup(&crate::loader::pm_owner::OwnerCall {
            control: f.vs, kind: OwnerCallKind::ValueSet { part: VsPart::Surrounding(SURROUNDING_RIGHT) },
        });
        let OwnerSetup::Call { block, .. } = setup else { panic!("no call") };
        assert_eq!(block[3..], [0, 0, 0, 152, 0, 200, 56, VDA_SURROUNDING, 0]);
        // Without VS_OWNERDRAW only the owner-drawn item is asked for.
        let g = fixture(VS_RGB);
        g.send(VM_SETITEMATTR, rc((2, 2)), (1 << 16) | VIA_OWNERDRAW as u32);
        g.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        g.send(WM_PAINT, 0, 0);
        let kinds: Vec<OwnerCallKind> = g.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter(|c| c.control == g.vs).map(|c| c.kind).collect();
        assert_eq!(kinds, vec![OwnerCallKind::ValueSet { part: VsPart::Item((2, 2)) }]);
        // A grid filling the window leaves no surrounding.
        let (style, cx, cy, s) = g.loader.valueset_info(g.vs).unwrap();
        let lay = Layout::new(&s, style, cx, cy);
        assert_eq!((lay.surrounding(SURROUNDING_TOP), lay.surrounding(SURROUNDING_RIGHT)), (None, None));
    }

    #[test]
    fn create_window_reads_vscdata_from_the_guest() {
        let f = fixture(0);
        let vs2 = {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            wm.create_window(CLASS_VALUESET.into(), f.client, f.hmq)
        };
        f.loader.guest_write_bytes(BUF, &vscdata(3, 7)).unwrap();
        f.loader.init_slider_or_valueset(vs2, GuestPtr::narrow(BUF));
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let s = wm.get_window(vs2).unwrap().valueset.as_ref().unwrap();
        assert_eq!((s.rows, s.cols, s.items.len()), (3, 7, 21));
    }
}
